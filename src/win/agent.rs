// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! The background program: one encrypted link, hooks, clipboard and tray icon.
use super::{clip, drag, input, shell, update, usn, util::*, zones};
use crate::config::{self, Config};
use crate::net::{self, err, Rx, Tx};
use crate::proto::*;
use crate::{discover, files};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::DataExchange::AddClipboardFormatListener;
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: &str = "EdgeHopAgent";
const M_TRAY: u32 = WM_APP + 1;
const M_HOTKEY: u32 = WM_APP + 2;
const M_SETCLIP: u32 = WM_APP + 3;
const M_BALLOON: u32 = WM_APP + 4;
const M_LINK: u32 = WM_APP + 5;
const M_STATUS: u32 = WM_APP + 6;
const M_ACT: u32 = WM_APP + 7;
const M_RELOAD: u32 = WM_APP + 8;
const T_CLIP: usize = 1;
const T_TRAY: usize = 2;

static CFG: OnceLock<Mutex<Config>> = OnceLock::new();
static UI: AtomicIsize = AtomicIsize::new(0);
static LINK: AtomicU64 = AtomicU64::new(0); // 0 = down, else generation
static GEN: AtomicU64 = AtomicU64::new(0);
static PEER: Mutex<Option<(SocketAddr, String)>> = Mutex::new(None);
/// Files on our clipboard: the other PC may fetch exactly these even when file access is off.
static OFFERED: Mutex<Vec<String>> = Mutex::new(vec![]);
/// Files on the other PC's clipboard that were too large to fetch unasked.
static WAITING: Mutex<Option<Vec<String>>> = Mutex::new(None);
static CLIP_GEN: AtomicU64 = AtomicU64::new(0);
static OWN_CLIP_SEQ: AtomicU32 = AtomicU32::new(0);
static CONNS: AtomicUsize = AtomicUsize::new(0);
static PULLING: AtomicBool = AtomicBool::new(false);

fn cfg() -> Config {
    CFG.get().unwrap().lock().unwrap().clone()
}
fn linked() -> bool {
    LINK.load(SeqCst) != 0
}
/// The note on screen is about an update: a click on it opens the window.
static UPDATE_NOTE: AtomicBool = AtomicBool::new(false);
/// Tells about a new release once per version.
fn update_news() {
    let Some(r) = update::state().release else { return };
    let f = config::dir().join("update-told");
    if std::fs::read_to_string(&f).is_ok_and(|v| v == r.version) {
        return;
    }
    let _ = std::fs::write(f, &r.version);
    balloon(format!("EdgeHop {} is available. Click here to update.", r.version));
    UPDATE_NOTE.store(true, SeqCst);
}
fn balloon(s: impl Into<String>) {
    UPDATE_NOTE.store(false, SeqCst);
    post::<String>(UI.load(SeqCst), M_BALLOON, s.into());
}

/// Opens a connection to the PC the agent is, or was last, linked with.
pub fn dial_peer(c: &Config) -> io::Result<(Tx, Rx)> {
    let saved = std::fs::read_to_string(config::dir().join("peer")).unwrap_or_default();
    let addr = saved.lines().next().and_then(|l| l.parse::<SocketAddr>().ok())
        .or_else(|| c.peer_ip.parse::<IpAddr>().ok().map(|i| SocketAddr::new(i, c.port)))
        .ok_or_else(|| err("the other PC has not been found yet"))?;
    net::connect(addr, &c.psk()?).map_err(|e| err(format!("cannot reach the other PC ({}): {e}", addr.ip())))
}
pub fn peer_name() -> String {
    std::fs::read_to_string(config::dir().join("peer")).ok()
        .and_then(|s| s.lines().nth(1).map(String::from)).unwrap_or_else(|| "the other PC".into())
}
fn window() -> HWND {
    unsafe { FindWindowW(wide(CLASS).as_ptr(), std::ptr::null()) }
}
/// For the EdgeHop window: bit 0 connected, bit 1 cursor kept here. None when the agent is not running.
pub fn status_bits() -> Option<u32> {
    let h = window();
    let mut r = 0;
    let ok = !h.is_null() && unsafe { SendMessageTimeoutW(h, M_STATUS, 0, 0, SMTO_ABORTIFHUNG, 300, &mut r) } != 0;
    ok.then_some(r as u32)
}
/// Same actions as the tray menu.
pub fn act(id: usize) {
    unsafe { PostMessageW(window(), M_ACT, id, 0) };
}
/// The settings file has changed.
pub fn reload() {
    unsafe { PostMessageW(window(), M_RELOAD, 0, 0) };
}
/// Asks a running agent to open the window. Works without administrator rights.
pub fn open_window() -> bool {
    let h = window();
    !h.is_null() && unsafe { PostMessageW(h, open_message(), 0, 0) } != 0
}
fn open_message() -> u32 {
    unsafe { RegisterWindowMessageW(wide("EdgeHopOpenWindow").as_ptr()) }
}
fn reload_config() {
    zones::reload();
    let Ok(n) = Config::load() else { return };
    if n.psk().is_err() {
        return;
    }
    let old = std::mem::replace(&mut *CFG.get().unwrap().lock().unwrap(), n.clone());
    if n.side != old.side {
        input::set_side(n.side);
        // Connecting again tells the other PC about the new layout.
        if LINK.swap(0, SeqCst) != 0 {
            input::linked(None);
            unsafe { tray(NIM_MODIFY, None) };
        }
    }
}

fn open(o: &Open) -> io::Result<(Tx, Rx)> {
    let (mut tx, rx) = dial_peer(&cfg())?;
    tx.send(o)?;
    Ok((tx, rx))
}

// ---- link ----

fn hello() -> Hello {
    let c = cfg();
    Hello { id: c.id, name: c.name, side: c.side, side_ts: c.side_ts }
}

fn link(mut tx: Tx, mut rx: Rx, h: Hello) {
    let Ok(peer) = rx.peer() else { return };
    let c = cfg();
    if h.id == c.id {
        return;
    }
    // Whoever chose the layout last wins; the other PC mirrors it.
    if h.side_ts > c.side_ts {
        let mut g = CFG.get().unwrap().lock().unwrap();
        g.side = h.side.opposite();
        g.side_ts = h.side_ts;
        let _ = g.save();
        input::set_side(g.side);
    }
    let test_port = if cfg!(feature = "testhooks") { std::env::var("EDGEHOP_PEER_PORT").ok().and_then(|p| p.parse().ok()) } else { None };
    let addr = SocketAddr::new(peer.ip(), test_port.unwrap_or(c.port));
    *PEER.lock().unwrap() = Some((addr, h.name.clone()));
    let _ = std::fs::write(config::dir().join("peer"), format!("{addr}\n{}\n", h.name.replace(['\r', '\n'], " ")));
    let gen = GEN.fetch_add(1, SeqCst) + 1;
    LINK.store(gen, SeqCst);
    let (s, r) = channel::<Ctl>();
    input::linked(Some(s));
    log(format!("linked with {} at {}", h.name, peer.ip()));
    post(UI.load(SeqCst), M_LINK, ());

    let writer = std::thread::spawn(move || {
        let mut next: Option<Ctl> = None;
        loop {
            let mut m = match next.take() {
                Some(m) => m,
                None => match r.recv_timeout(Duration::from_secs(1)) {
                    Ok(m) => m,
                    Err(RecvTimeoutError::Timeout) => Ctl::Ping,
                    Err(_) => break,
                },
            };
            // While the network is busy, merge queued movement instead of replaying it late.
            while let Ctl::Move { dx, dy } = m {
                match r.try_recv() {
                    Ok(Ctl::Move { dx: x, dy: y }) => m = Ctl::Move { dx: dx.saturating_add(x), dy: dy.saturating_add(y) },
                    Ok(o) => {
                        next = Some(o);
                        break;
                    }
                    Err(_) => break,
                }
            }
            if tx.send(&m).is_err() {
                break;
            }
        }
        tx.close();
    });
    let _ = rx.timeout(Some(Duration::from_secs(5)));
    while let Ok(m) = rx.recv::<Ctl>() {
        if LINK.load(SeqCst) != gen {
            break; // replaced by a newer connection
        }
        if let Some(t) = input::handle(m) {
            log(format!("told: {t}"));
            balloon(t);
        }
    }
    if LINK.compare_exchange(gen, 0, SeqCst, SeqCst).is_ok() {
        input::linked(None);
        log("link lost");
        post(UI.load(SeqCst), M_LINK, ());
    }
    drop(rx);
    let _ = writer.join();
}

fn dial(addr: SocketAddr) -> io::Result<()> {
    let (mut tx, mut rx) = net::connect(addr, &cfg().psk()?)?;
    rx.timeout(Some(Duration::from_secs(5)))?;
    tx.send(&Open::Control(hello()))?;
    let Ctl::Hello2 { id, name, side, side_ts } = rx.recv()? else { return Err(err("unexpected reply")) };
    link(tx, rx, Hello { id, name, side, side_ts });
    Ok(())
}

fn serve(s: TcpStream) -> io::Result<()> {
    let ip = s.peer_addr()?.ip();
    // Programs on this PC must not be able to borrow the agent's administrator rights.
    if !cfg!(feature = "testhooks") && (ip.is_loopback() || s.local_addr()?.ip() == ip) {
        return Ok(());
    }
    let c = cfg();
    let (mut tx, mut rx) = net::accept(s, &c.psk()?)?;
    rx.timeout(Some(Duration::from_secs(10)))?;
    let o: Open = rx.recv()?;
    rx.timeout(None)?;
    match o {
        Open::Control(h) => {
            let me = hello();
            tx.send(&Ctl::Hello2 { id: me.id, name: me.name, side: me.side, side_ts: me.side_ts })?;
            link(tx, rx, h);
        }
        Open::Clip => {
            rx.timeout(Some(Duration::from_secs(30)))?;
            let m = rx.recv()?;
            if c.sync_clipboard {
                clip_arrived(m);
            }
        }
        Open::Files => {
            files::serve(&mut tx, &mut rx, c.allow_files, |v| {
                let o = OFFERED.lock().unwrap();
                v.iter().all(|p| o.contains(p))
            })?;
        }
        Open::Search => {
            while let Ok(q) = rx.recv::<Ask>() {
                let a = if c.allow_files {
                    let mut a = usn::shared().answer(&q.text);
                    a.hits.truncate(300);
                    a.hits.iter_mut().for_each(usn::details);
                    a
                } else {
                    Answer { error: Some("file access is turned off there".into()), ..Default::default() }
                };
                tx.send(&a)?;
            }
            usn::release(); // the index only takes memory while someone is searching
        }
        Open::Shell { .. } | Open::Run { .. } if !c.allow_shell => {
            tx.send(&Term::Err(b"Terminal access is turned off on the other PC.\r\n".to_vec()))?;
            tx.send(&Term::Exit(5))?;
        }
        Open::Shell { program, cols, rows } => {
            log(format!("terminal opened from {ip}: {program}"));
            shell::serve(tx, rx, &program, cols, rows)?;
        }
        Open::Run { command } => {
            log(format!("command from {ip}: {command}"));
            shell::serve_run(tx, rx, &command)?;
        }
    }
    Ok(())
}

fn network() -> io::Result<()> {
    let c = cfg();
    let psk = c.psk()?;
    let l = TcpListener::bind((Ipv4Addr::UNSPECIFIED, c.port))?;
    spawn(move || {
        for s in l.incoming() {
            let Ok(s) = s else {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            if CONNS.load(SeqCst) >= 48 {
                continue;
            }
            CONNS.fetch_add(1, SeqCst);
            spawn(move || {
                if let Err(e) = serve(s) {
                    log(format!("connection: {e}"));
                }
                CONNS.fetch_sub(1, SeqCst);
            });
        }
    });
    static HEARD: Mutex<Option<(IpAddr, String, Instant)>> = Mutex::new(None);
    let id = c.id.clone();
    if let Ok(u) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, c.port)) {
        spawn(move || {
            let mut b = [0u8; 256];
            loop {
                let Ok((n, from)) = u.recv_from(&mut b) else {
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                };
                if linked() {
                    continue;
                }
                if let Some(other) = discover::parse(&psk, &b[..n]).filter(|o| *o != id) {
                    *HEARD.lock().unwrap() = Some((from.ip(), other, Instant::now()));
                }
            }
        });
    }
    spawn(move || {
        let beacon = discover::beacon(&psk, &c.id);
        let manual = c.peer_ip.trim().parse::<IpAddr>().ok();
        let mut down = Instant::now();
        loop {
            if linked() {
                std::thread::sleep(Duration::from_secs(1));
                down = Instant::now();
                continue;
            }
            discover::shout(&beacon, c.port);
            let heard = HEARD.lock().unwrap().clone().filter(|h| h.2.elapsed() < Duration::from_secs(8));
            // One side goes first, so both do not connect at the same moment.
            let mut target = heard.filter(|h| c.id < h.1 || down.elapsed() > Duration::from_secs(8)).map(|h| h.0);
            if target.is_none() && (down.elapsed() > Duration::from_secs(4) || c.side_ts % 2 == 0) {
                target = manual;
            }
            if let Some(ip) = target {
                let _ = dial(SocketAddr::new(ip, c.port));
                down = Instant::now();
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    Ok(())
}

// ---- clipboard and copied files ----

fn send_clip(mut c: Clip, gen: u64) -> io::Result<()> {
    if let Clip::Files { paths, bytes, count } = &mut c {
        *OFFERED.lock().unwrap() = paths.clone();
        (*bytes, *count) = files::measure(paths)?;
        if CLIP_GEN.load(SeqCst) != gen {
            return Ok(()); // something newer was copied while we were counting
        }
    }
    open(&Open::Clip)?.0.send(&c)
}

fn clip_arrived(c: Clip) {
    let gen = CLIP_GEN.fetch_add(1, SeqCst) + 1;
    *WAITING.lock().unwrap() = None;
    match c {
        Clip::Files { paths, bytes, count } => {
            if bytes <= cfg().auto_files_mb << 20 {
                spawn(move || match pull(paths, stage_dir()) {
                    Ok((v, bad)) => {
                        if CLIP_GEN.load(SeqCst) == gen && !v.is_empty() {
                            post(UI.load(SeqCst), M_SETCLIP, clip::Set::Files(v));
                        }
                        if !bad.is_empty() {
                            balloon(format!("Some files could not be copied:\n{}", bad.join("\n")));
                        }
                    }
                    Err(e) => balloon(format!("Copying files failed: {e}")),
                });
            } else {
                *WAITING.lock().unwrap() = Some(paths);
                balloon(format!("{count} files ({}) were copied on the other PC.\nPress Ctrl+Alt+Shift+P to bring them here.", human(bytes)));
            }
        }
        c => post(UI.load(SeqCst), M_SETCLIP, clip::Set::Data(c)),
    }
}

fn pull(paths: Vec<String>, into: PathBuf) -> io::Result<(Vec<PathBuf>, Vec<String>)> {
    let (tx, rx) = open(&Open::Files)?;
    files::Session { tx, rx }.get(paths, &into, false, &files::Progress::default())
}

/// Fresh folder for clipboard files. Older ones go, except the last two, which may still be pasting.
fn stage_dir() -> PathBuf {
    let base = scratch().join("clip");
    let mut old: Vec<PathBuf> = std::fs::read_dir(&base).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    old.sort();
    for p in old.iter().take(old.len().saturating_sub(2)) {
        let _ = std::fs::remove_dir_all(p);
    }
    base.join(format!("{:012}-{}", files::now(), CLIP_GEN.load(SeqCst)))
}

/// Lets the other PC fetch these files, even when general file access is off.
pub fn offer(paths: &[String]) {
    OFFERED.lock().unwrap().extend_from_slice(paths);
}
/// Dragged files were let go here: copy them into the folder under the cursor.
pub fn drop_here(paths: Vec<String>, at: (i32, i32)) {
    spawn(move || {
        let found = drag::folder_at(at);
        let dir = found.clone().unwrap_or_else(downloads);
        let n = paths.len();
        log(format!("dropped {n} items into {}", dir.display()));
        match pull(paths, dir.clone()) {
            Ok((_, bad)) if bad.is_empty() => {
                balloon(format!("{n} copied to {}", dir.display()));
                if found.is_none() {
                    open_normal(&dir);
                }
            }
            Ok((_, bad)) => balloon(format!("Some files could not be copied:\n{}", bad.join("\n"))),
            Err(e) => balloon(format!("Copying files failed: {e}")),
        }
    });
}

fn pull_waiting() {
    let Some(v) = WAITING.lock().unwrap().clone() else {
        balloon("There are no waiting files. Copy files on the other PC first.");
        return;
    };
    if PULLING.swap(true, SeqCst) {
        balloon("A transfer is already running.");
        return;
    }
    balloon("Transfer started. You will be told when it is finished.");
    spawn(move || {
        let dir = downloads();
        match pull(v, dir.clone()) {
            Ok((_, bad)) => {
                balloon(if bad.is_empty() { "Files have arrived in Downloads\\EdgeHop.".into() } else { format!("Finished, but some files failed:\n{}", bad.join("\n")) });
                open_normal(&dir);
            }
            Err(e) => balloon(format!("Transfer failed: {e}")),
        }
        PULLING.store(false, SeqCst);
    });
}

pub fn human(b: u64) -> String {
    let u = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else { format!("{v:.1} {}", u[i]) }
}

// ---- tray and window ----

unsafe fn tray(op: NOTIFY_ICON_MESSAGE, note: Option<&str>) -> bool {
    let mut n: NOTIFYICONDATAW = std::mem::zeroed();
    n.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    n.hWnd = UI.load(SeqCst) as _;
    n.uID = 1;
    n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    n.uCallbackMessage = M_TRAY;
    n.hIcon = LoadIconW(hinst(), 1 as _);
    if n.hIcon.is_null() {
        n.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
    }
    copy(&mut n.szTip, &status());
    if let Some(t) = note {
        n.uFlags |= NIF_INFO;
        copy(&mut n.szInfoTitle, "EdgeHop");
        copy(&mut n.szInfo, t);
    }
    Shell_NotifyIconW(op, &n) != 0
}
/// Right after logon the taskbar may not exist yet; keep trying until the icon is really there.
unsafe fn show_icon(h: HWND) {
    if tray(NIM_ADD, None) || tray(NIM_MODIFY, None) {
        KillTimer(h, T_TRAY);
    } else {
        SetTimer(h, T_TRAY, 2000, None);
    }
}
fn copy(dst: &mut [u16], s: &str) {
    let max = dst.len() - 1;
    let mut n = 0;
    for c in s.chars() {
        let mut b = [0u16; 2];
        let e = c.encode_utf16(&mut b);
        if n + e.len() > max {
            break;
        }
        dst[n..n + e.len()].copy_from_slice(e);
        n += e.len();
    }
    dst[n] = 0;
}
fn status() -> String {
    match &*PEER.lock().unwrap() {
        Some((a, n)) if linked() => format!("EdgeHop: connected to {n} ({})", a.ip()),
        _ => "EdgeHop: looking for the other PC...".into(),
    }
}

fn start_self(args: &[&str], console: bool) {
    let Ok(mut exe) = std::env::current_exe() else { return };
    if console {
        exe.set_file_name("edgehop-cli.exe");
    }
    use std::os::windows::process::CommandExt;
    let mut c = std::process::Command::new(&exe);
    c.args(args);
    if console {
        c.creation_flags(CREATE_NEW_CONSOLE);
    }
    if let Err(e) = c.spawn() {
        balloon(format!("Could not start {}: {e}", exe.display()));
    }
}

fn action(id: usize) {
    let need = matches!(id, 1..=4);
    if need && !linked() {
        balloon("Not connected to the other PC yet.");
        return;
    }
    match id {
        1 => start_self(&["--app", "files"], false),
        10 => start_self(&["--app", "search"], false),
        11 => start_self(&["--app", "home"], false),
        2 => start_self(&["shell", "powershell"], true),
        3 => start_self(&["shell", "cmd"], true),
        4 => pull_waiting(),
        5 => {
            input::send(Ctl::LockScreen);
            unsafe { LockWorkStation() };
        }
        6 => {
            let on = !input::PINNED.fetch_xor(true, SeqCst);
            balloon(if on { "The cursor now stays on this PC." } else { "The cursor can cross over again." });
        }
        7 => start_self(&["--app", "settings"], false),
        8 => unsafe {
            DestroyWindow(UI.load(SeqCst) as _);
        },
        9 => input::toggle(),
        12 => spawn(|| balloon(match crate::zones::arrangements().first() {
            Some(a) => {
                let s = zones::report(a);
                zones::reload(); // takes note of where they are now
                s
            }
            None => "No window arrangement is saved yet. Save one under Window layout.".into(),
        })),
        13 => start_self(&["--app", "zones"], false),
        _ => {}
    }
}

unsafe fn menu(h: HWND) {
    let m = CreatePopupMenu();
    let on = if linked() { MF_STRING } else { MF_STRING | MF_GRAYED };
    let add = |f: u32, id: usize, t: &str| {
        AppendMenuW(m, f, id, wide(t).as_ptr());
    };
    add(MF_STRING | MF_GRAYED, 0, &status());
    add(MF_SEPARATOR, 0, "");
    add(MF_STRING, 11, "Open EdgeHop");
    if let Some(r) = update::state().release {
        add(MF_STRING, 11, &format!("Update to {}...", r.version));
    }
    add(MF_STRING, 10, "Search files\tCtrl+Alt+Shift+S");
    add(MF_SEPARATOR, 0, "");
    add(on, 9, "Switch mouse and keyboard\tCtrl+Alt+Home");
    add(on, 1, "Files on the other PC\tCtrl+Alt+Shift+F");
    add(on, 2, "PowerShell on the other PC\tCtrl+Alt+Shift+T");
    add(on, 3, "Command Prompt on the other PC");
    add(on, 4, "Bring waiting files here\tCtrl+Alt+Shift+P");
    add(MF_SEPARATOR, 0, "");
    add(MF_STRING, 13, "Window layout...");
    add(MF_STRING, 12, "Put windows back\tCtrl+Alt+Shift+Z");
    add(MF_SEPARATOR, 0, "");
    add(MF_STRING, 5, "Lock both PCs\tCtrl+Alt+Shift+L");
    add(MF_STRING | if input::PINNED.load(SeqCst) { MF_CHECKED } else { 0 }, 6, "Keep the cursor on this PC");
    add(MF_SEPARATOR, 0, "");
    add(MF_STRING, 7, "Settings...");
    add(MF_STRING, 8, "Exit");
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    SetForegroundWindow(h);
    let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, p.x, p.y, 0, h, std::ptr::null());
    DestroyMenu(m);
    action(id as usize);
}

unsafe extern "system" fn proc_(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    static TASKBAR: AtomicU32 = AtomicU32::new(0);
    static OPEN: AtomicU32 = AtomicU32::new(0);
    match m {
        WM_CREATE => {
            let t = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            TASKBAR.store(t, SeqCst);
            // Explorer has normal rights and we are elevated: without this its message never arrives.
            ChangeWindowMessageFilterEx(h, t, MSGFLT_ALLOW, null_mut());
            // The Start menu entry runs with normal rights and may only ask for the window.
            OPEN.store(open_message(), SeqCst);
            ChangeWindowMessageFilterEx(h, OPEN.load(SeqCst), MSGFLT_ALLOW, null_mut());
            AddClipboardFormatListener(h);
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => input::refresh_monitors(),
        WM_CLIPBOARDUPDATE => {
            // One copy often raises several updates; act once it is quiet.
            SetTimer(h, T_CLIP, 80, None);
        }
        WM_TIMER if w == T_TRAY => show_icon(h),
        WM_TIMER if w == T_CLIP => {
            KillTimer(h, T_CLIP);
            if !linked() || !cfg().sync_clipboard || clip::sequence() == OWN_CLIP_SEQ.load(SeqCst) {
                return 0;
            }
            let gen = CLIP_GEN.fetch_add(1, SeqCst) + 1;
            if let Some(c) = clip::read(h) {
                spawn(move || {
                    if let Err(e) = send_clip(c, gen) {
                        log(format!("clipboard: {e}"));
                    }
                });
            }
        }
        M_SETCLIP => {
            if clip::write(h, &unbox::<clip::Set>(l)) {
                OWN_CLIP_SEQ.store(clip::sequence(), SeqCst);
            }
        }
        M_BALLOON => {
            tray(NIM_MODIFY, Some(&unbox::<String>(l)));
        }
        M_LINK => {
            unbox::<()>(l);
            tray(NIM_MODIFY, None);
        }
        M_STATUS => return linked() as isize | (input::PINNED.load(SeqCst) as isize) << 1,
        M_ACT => action(w),
        M_RELOAD => reload_config(),
        M_HOTKEY => action(match w as u16 {
            VK_HOME => 9,
            0x46 => 1,
            0x54 => 2,
            0x50 => 4,
            0x4C => 5,
            0x53 => 10,
            0x5A => 12,
            _ => 0,
        }),
        M_TRAY => match l as u32 {
            WM_RBUTTONUP => menu(h),
            WM_LBUTTONUP => action(11),
            NIN_BALLOONUSERCLICK if UPDATE_NOTE.swap(false, SeqCst) => action(11),
            _ => {}
        },
        WM_CLOSE => {
            DestroyWindow(h);
        }
        WM_DESTROY => {
            input::linked(None);
            tray(NIM_DELETE, None);
            PostQuitMessage(0);
        }
        _ if m == OPEN.load(SeqCst) && m != 0 => action(11),
        _ if m == TASKBAR.load(SeqCst) && m != 0 => show_icon(h),
        _ => return DefWindowProcW(h, m, w, l),
    }
    0
}

pub fn run() -> io::Result<()> {
    unsafe {
        CreateMutexW(std::ptr::null(), 0, wide("Local\\EdgeHopAgent").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Terminals we start must use their pseudo console, never handles inherited from whoever started us.
        for s in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            SetStdHandle(s, null_mut());
        }
        let c = Config::load()?;
        c.psk()?;
        input::set_side(c.side);
        let _ = CFG.set(Mutex::new(c));
        class(CLASS, Some(proc_));
        let h = CreateWindowExW(WS_EX_TOOLWINDOW, wide(CLASS).as_ptr(), wide("EdgeHop").as_ptr(), WS_POPUP, 0, 0, 0, 0,
            null_mut(), null_mut(), hinst(), std::ptr::null());
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        UI.store(h as isize, SeqCst);
        show_icon(h);
        drag::init();
        input::start(h as isize, M_HOTKEY);
        zones::start();
        let _ = std::fs::remove_dir_all(scratch().join("clip"));
        spawn(|| {
            // At startup the network service may need a moment; a single failure must not be final.
            let mut told = false;
            while let Err(e) = network() {
                if !told {
                    told = true;
                    log(format!("network: {e}"));
                    balloon(format!("EdgeHop cannot listen on the network yet and keeps trying: {e}"));
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        });
        update::watch(update_news);
        log("started");
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    Ok(())
}
