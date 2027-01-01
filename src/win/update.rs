//! Looks for a new release on GitHub and installs it when the user asks for it.
use super::{install, util::*};
use crate::net::err;
use crate::release::{self, Release, MAX_SIZE};
use std::ffi::c_void;
use std::io;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "https://api.github.com/repos/MRS028/EdgeHop-MWB/releases/latest";
const DOWNLOADS: &str = "https://github.com/MRS028/EdgeHop-MWB/releases/download/";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Idle,
    Loading(u8),
    Installing,
}
#[derive(Clone)]
pub struct State {
    /// Newer than this program.
    pub release: Option<Release>,
    /// None until the first check is finished.
    pub online: Option<bool>,
    /// GitHub was reached but gave no usable answer.
    pub unsure: bool,
    pub step: Step,
}
static STATE: Mutex<State> = Mutex::new(State { release: None, online: None, unsure: false, step: Step::Idle });

pub fn state() -> State {
    STATE.lock().unwrap().clone()
}
fn change(f: impl FnOnce(&mut State)) {
    f(&mut STATE.lock().unwrap());
}

/// (address of the release information, where the programs must come from)
fn source() -> (String, String) {
    if cfg!(feature = "testhooks") {
        if let Ok(u) = std::env::var("EDGEHOP_UPDATE_URL") {
            return (format!("{u}latest"), u);
        }
    }
    (LATEST.into(), DOWNLOADS.into())
}

// ---- checking ----

/// Does Windows know that there is no network at all? None when it cannot tell.
fn disconnected() -> Option<bool> {
    if cfg!(feature = "testhooks") {
        if let Some(f) = std::env::var_os("EDGEHOP_OFFLINE_FILE") {
            return Some(std::path::Path::new(&f).exists());
        }
    }
    #[repr(C)]
    struct Hint {
        level: i32,
        cost: i32,
        flags: [u8; 4],
    }
    unsafe {
        let lib = LoadLibraryExW(wide("iphlpapi.dll").as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if lib.is_null() {
            return None;
        }
        let f = GetProcAddress(lib, c"GetNetworkConnectivityHint".as_ptr() as _)?;
        let f: unsafe extern "system" fn(*mut Hint) -> u32 = std::mem::transmute(f);
        let mut h = Hint { level: 0, cost: 0, flags: [0; 4] };
        // 1 is "none"; "local access" may be wrong where Windows' own probe is blocked.
        (f(&mut h) == 0 && h.level != 0).then_some(h.level == 1)
    }
}

enum Failure {
    /// No connection to GitHub.
    Network(io::Error),
    /// GitHub answered, but not with a usable release.
    Answer(io::Error),
}
fn check() -> Result<Option<Release>, Failure> {
    let (latest, base) = source();
    let (status, body) = get(&latest, 4 << 20, |_| {}).map_err(Failure::Network)?;
    match status {
        200 => release::parse(&body, VERSION, &base).map_err(Failure::Answer),
        404 => Ok(None), // nothing released yet
        s => Err(Failure::Answer(err(format!("GitHub answered with code {s}")))),
    }
}

/// Keeps looking for a release for as long as the program runs. Checks at once when a connection appears.
pub fn watch(news: fn()) {
    spawn(move || {
        let mut due = Instant::now();
        let mut logged = String::new();
        loop {
            if disconnected() == Some(true) {
                due = Instant::now();
                if state().online != Some(false) {
                    change(|s| s.online = Some(false));
                    news();
                }
            } else if Instant::now() >= due && state().step == Step::Idle {
                let r = check();
                let (wait, problem) = match &r {
                    Ok(_) => (30 * 60, String::new()),
                    Err(Failure::Network(e)) => (30, format!("cannot look for updates: {e}")),
                    Err(Failure::Answer(e)) => (10 * 60, format!("cannot look for updates: {e}")),
                };
                due = Instant::now() + Duration::from_secs(wait);
                if problem != logged {
                    if !problem.is_empty() {
                        log(&problem);
                    }
                    logged = problem;
                }
                change(|s| match r {
                    Ok(r) => {
                        s.unsure = false;
                        s.online = Some(true);
                        s.release = r;
                    }
                    Err(Failure::Network(_)) => s.online = Some(false),
                    Err(Failure::Answer(_)) => (s.online, s.unsure) = (Some(true), true),
                });
                news();
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

// ---- installing ----

/// Inside the settings folder, which only administrators can write to: these programs will run with full rights.
fn folder() -> PathBuf {
    crate::config::dir().join("update")
}
/// Removes what the last update left behind.
pub fn clean() {
    for _ in 0..10 {
        if !folder().exists() || std::fs::remove_dir_all(folder()).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Downloads and checks the release, then lets the new program replace this one. `done` runs when it took over.
pub fn start(user: String, news: fn(), done: fn(Result<(), String>)) {
    let Some(r) = state().release else { return };
    {
        let mut s = STATE.lock().unwrap();
        if s.step != Step::Idle {
            return;
        }
        s.step = Step::Loading(0);
    }
    spawn(move || {
        let r = (|| -> io::Result<()> {
            clean();
            std::fs::create_dir_all(folder())?;
            let total: u64 = r.assets.iter().map(|a| a.size).sum();
            let mut before = 0;
            for a in &r.assets {
                let (status, data) = get(&a.url, MAX_SIZE, |n| {
                    let p = ((before + n) * 100 / total).min(100) as u8;
                    if state().step != Step::Loading(p) {
                        change(|s| s.step = Step::Loading(p));
                        news();
                    }
                })?;
                if status != 200 {
                    return Err(err(format!("GitHub answered with code {status}")));
                }
                a.verify(&data)?;
                before += a.size;
                std::fs::write(folder().join(a.name), data)?;
            }
            change(|s| s.step = Step::Installing);
            news();
            log(format!("updating from {VERSION} to {}", r.version));
            std::process::Command::new(folder().join("edgehop.exe")).args(["--update", &user]).current_dir(crate::config::dir()).spawn()?;
            Ok(())
        })();
        if let Err(e) = &r {
            log(format!("update: {e}"));
            change(|s| s.step = Step::Idle);
        }
        done(r.map_err(|e| e.to_string()));
    });
}

/// Runs in the downloaded program: puts itself in place of the installed one, or the old one back if that fails.
pub fn replace(user: &str) {
    super::app::wait_closed();
    let dir = install::program_dir();
    let keep = folder().join("previous");
    let copy = |from: &std::path::Path, to: &std::path::Path| {
        release::PROGRAMS.iter().try_for_each(|f| std::fs::copy(from.join(f), to.join(f)).map(|_| ()))
    };
    let r = std::fs::create_dir_all(&keep).and_then(|_| copy(&dir, &keep)).and_then(|_| install::install(user));
    match r {
        Ok(()) => log(format!("updated to {VERSION}")),
        Err(e) => {
            log(format!("update: {e}"));
            install::stop_agent();
            std::thread::sleep(Duration::from_millis(500));
            let back = copy(&keep, &dir).and_then(|_| install::start_agent());
            let text = match back {
                Ok(()) => format!("The update did not work, so the previous version is running again.\n\n{e}"),
                Err(b) => format!("The update did not work:\n\n{e}\n\nThe previous version could not be started either:\n\n{b}"),
            };
            message(null_mut(), &text, windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR);
        }
    }
    if let Err(e) = std::process::Command::new(dir.join("edgehop.exe")).args(["--app", "home", user]).current_dir(&dir).spawn() {
        log(format!("could not open the window again: {e}"));
    }
}

// ---- web ----

struct Handle(*mut c_void);
impl Handle {
    fn new(h: *mut c_void) -> io::Result<Handle> {
        if h.is_null() { Err(last()) } else { Ok(Handle(h)) }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}
fn last() -> io::Error {
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(12002) => err("GitHub does not answer"),
        Some(12007) => err("no internet connection"),
        Some(12029 | 12030) => err("no connection to GitHub"),
        Some(12175) => err("no secure connection to GitHub"),
        Some(n) if (12000..12200).contains(&n) => err(format!("the connection failed (code {n})")),
        _ => e,
    }
}
fn ok(r: i32) -> io::Result<()> {
    if r == 0 { Err(last()) } else { Ok(()) }
}

/// Fetches a page with Windows' own web client, which checks certificates and follows the system's proxy.
fn get(url: &str, max: u64, mut progress: impl FnMut(u64)) -> io::Result<(u32, Vec<u8>)> {
    let (secure, rest) = match url.split_once("://") {
        Some(("https", r)) => (true, r),
        Some(("http", r)) if cfg!(feature = "testhooks") => (false, r),
        _ => return Err(err("only secure addresses are allowed")),
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match host.split_once(':') {
        Some((h, p)) => (h, p.parse().map_err(err)?),
        None => (host, if secure { 443 } else { 80 }),
    };
    unsafe {
        let proxy = if cfg!(feature = "testhooks") { WINHTTP_ACCESS_TYPE_DEFAULT_PROXY } else { WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY };
        let s = Handle::new(WinHttpOpen(wide(format!("EdgeHop/{VERSION}")).as_ptr(), proxy, null(), null(), 0))?;
        ok(WinHttpSetTimeouts(s.0, 10_000, 10_000, 15_000, 20_000))?;
        let c = Handle::new(WinHttpConnect(s.0, wide(host).as_ptr(), port, 0))?;
        let r = Handle::new(WinHttpOpenRequest(c.0, wide("GET").as_ptr(), wide(format!("/{path}")).as_ptr(), null(), null(), null(),
            if secure { WINHTTP_FLAG_SECURE } else { 0 }))?;
        ok(WinHttpSendRequest(r.0, wide("Cache-Control: no-cache").as_ptr(), u32::MAX, null(), 0, 0, 0))?;
        ok(WinHttpReceiveResponse(r.0, null_mut()))?;
        let (mut status, mut n) = (0u32, 4u32);
        ok(WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, null(), &mut status as *mut u32 as _, &mut n, null_mut()))?;
        let mut body = vec![];
        let mut b = vec![0u8; 64 * 1024];
        loop {
            let mut n = 0;
            ok(WinHttpReadData(r.0, b.as_mut_ptr() as _, b.len() as u32, &mut n))?;
            if n == 0 {
                return Ok((status, body));
            }
            body.extend_from_slice(&b[..n as usize]);
            if body.len() as u64 > max {
                return Err(err("the download is larger than expected"));
            }
            progress(body.len() as u64);
        }
    }
}
