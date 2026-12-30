//! Window showing the other PC's files. Runs as its own process, so it costs nothing while closed.
use super::{agent, clip, drag, util::*};
use crate::config::Config;
use crate::files::{Progress, Session};
use crate::proto::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Ole::OleInitialize;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const M_DONE: u32 = WM_APP + 1;
const GO: i32 = 1;
const UP: i32 = 20;
const REFRESH: i32 = 21;
const DOWNLOAD: i32 = 22;
const UPLOAD: i32 = 23;
const NEWDIR: i32 = 24;
const RENAME: i32 = 25;
const DELETE: i32 = 26;
const EDIT: i32 = 27;
const CANCEL: i32 = 28;
const ADDR: i32 = 29;
const LIST: i32 = 30;
static WIN: AtomicIsize = AtomicIsize::new(0);
static DRAGGING: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicU64 = AtomicU64::new(0);
static PROGRESS: Progress = Progress { total: AtomicU64::new(0), done: AtomicU64::new(0), cancel: AtomicBool::new(false) };

enum Job {
    List(String),
    Do(Req, String),
    Get { paths: Vec<String>, into: PathBuf },
    Put { local: Vec<String>, dir: String },
    Edit(String),
}
enum Done {
    Listed(String, Vec<Entry>),
    /// Message, and the folder to show again.
    Ok(String, Option<String>),
    Err(String),
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.into() } else { format!("{}\\{name}", dir.trim_end_matches('\\')) }
}
pub fn parent(p: &str) -> String {
    let t = p.trim_end_matches('\\');
    match t.rfind('\\') {
        None => String::new(),
        Some(i) if i == 2 && t.as_bytes()[1] == b':' => t[..3].into(),
        Some(i) => t[..i].into(),
    }
}

// ---- worker: owns the connection ----

struct Edited {
    remote: String,
    local: PathBuf,
    seen: Option<SystemTime>,
}

fn modified(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn connect() -> io::Result<Session> {
    let (mut tx, rx) = agent::dial_peer(&Config::load()?)?;
    tx.send(&Open::Files)?;
    Ok(Session { tx, rx })
}

fn work(jobs: Receiver<Job>) {
    let mut s: Option<Session> = None;
    let mut edits: Vec<Edited> = vec![];
    let say = |d: Done| post(WIN.load(SeqCst), M_DONE, d);
    loop {
        let job = if edits.is_empty() {
            jobs.recv().ok()
        } else {
            match jobs.recv_timeout(Duration::from_secs(1)) {
                Ok(j) => Some(j),
                Err(RecvTimeoutError::Disconnected) => None,
                Err(_) => {
                    for e in &mut edits {
                        let now = modified(&e.local);
                        if now.is_some() && now != e.seen {
                            std::thread::sleep(Duration::from_millis(300)); // let the editor finish writing
                            let now = modified(&e.local);
                            match run(&mut s, |s| s.put(&[e.local.to_string_lossy().into()], &parent(&e.remote), true, &PROGRESS)) {
                                Ok(()) => {
                                    e.seen = now;
                                    say(Done::Ok(format!("Saved to the other PC: {}", e.remote), None));
                                }
                                Err(x) => {
                                    e.seen = now;
                                    say(Done::Err(format!("{} could not be saved on the other PC: {x}\n\nYour edited copy is here:\n{}\nSaving it again will retry.", e.remote, e.local.display())));
                                }
                            }
                        }
                    }
                    continue;
                }
            }
        };
        let Some(job) = job else { return };
        BUSY.store(true, SeqCst);
        let r = match job {
            Job::List(d) => run(&mut s, |s| s.list(&d)).map(|v| Done::Listed(d, v)),
            Job::Do(r, dir) => run(&mut s, |s| s.simple(&r)).map(|_| Done::Ok("Done.".into(), Some(dir))),
            Job::Get { paths, into } => run(&mut s, |s| s.get(paths, &into, false, &PROGRESS)).map(|(_, bad)| {
                if bad.is_empty() { Done::Ok(format!("Downloaded to {}", into.display()), None) } else { Done::Err(format!("Some files failed:\n{}", bad.join("\n"))) }
            }),
            Job::Put { local, dir } => run(&mut s, |s| s.put(&local, &dir, false, &PROGRESS)).map(|_| Done::Ok("Upload finished.".into(), Some(dir))),
            Job::Edit(remote) => {
                let into = scratch().join("edit").join(format!("{}-{}", crate::files::now(), edits.len()));
                run(&mut s, |s| s.get(vec![remote.clone()], &into, false, &PROGRESS)).and_then(|(v, bad)| {
                    if !bad.is_empty() {
                        return Err(crate::net::err(bad.join("\n")));
                    }
                    let local = v.into_iter().next().ok_or_else(|| crate::net::err("nothing received"))?;
                    open_normal(&local);
                    edits.push(Edited { remote, seen: modified(&local), local });
                    Ok(Done::Ok("Opened. Each time you save, it is written back to the other PC while this window stays open.".into(), None))
                })
            }
        };
        BUSY.store(false, SeqCst);
        say(r.unwrap_or_else(|e| Done::Err(e.to_string())));
    }
}

/// Runs on the open session. After any error the session is dropped, since it may be mid-transfer.
fn run<T>(s: &mut Option<Session>, f: impl FnOnce(&mut Session) -> io::Result<T>) -> io::Result<T> {
    let mut cur = match s.take() {
        Some(s) => s,
        None => connect()?,
    };
    let r = f(&mut cur);
    if r.is_ok() {
        *s = Some(cur);
    }
    r
}

// ---- window ----

struct St {
    jobs: Sender<Job>,
    dir: String,
    rows: Vec<Entry>,
    icons: HashMap<String, i32>,
    c: HashMap<i32, HWND>,
    status: HWND,
}
thread_local!(static ST: RefCell<Option<St>> = const { RefCell::new(None) });
fn with<T>(f: impl FnOnce(&mut St) -> T) -> Option<T> {
    ST.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

fn job(j: Job) {
    if BUSY.load(SeqCst) {
        with(|s| set_text(s.status, "Please wait for the current transfer, or cancel it."));
        return;
    }
    BUSY.store(true, SeqCst);
    PROGRESS.reset();
    STARTED.store(crate::files::now(), SeqCst);
    with(|s| {
        set_text(s.status, "Working...");
        let _ = s.jobs.send(j);
    });
}

fn icon(s: &mut St, e: &Entry) -> i32 {
    let ext = if e.dir { "/".into() } else { e.name.rsplit_once('.').map_or(String::new(), |x| x.1.to_lowercase()) };
    *s.icons.entry(ext.clone()).or_insert_with(|| unsafe {
        let mut i: SHFILEINFOW = std::mem::zeroed();
        let (n, a) = if e.dir { ("folder".into(), 0x10) } else { (format!("x.{ext}"), 0x80) };
        SHGetFileInfoW(wide(n).as_ptr(), a, &mut i, std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_USEFILEATTRIBUTES | SHGFI_SYSICONINDEX | SHGFI_SMALLICON);
        i.iIcon
    })
}

fn when(t: i64) -> String {
    use windows_sys::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    if t <= 0 {
        return String::new();
    }
    let v = (t as u64 + 11_644_473_600) * 10_000_000;
    unsafe {
        let (mut l, mut s): (FILETIME, SYSTEMTIME) = std::mem::zeroed();
        FileTimeToLocalFileTime(&FILETIME { dwLowDateTime: v as u32, dwHighDateTime: (v >> 32) as u32 }, &mut l);
        windows_sys::Win32::System::Time::FileTimeToSystemTime(&l, &mut s);
        format!("{:04}-{:02}-{:02} {:02}:{:02}", s.wYear, s.wMonth, s.wDay, s.wHour, s.wMinute)
    }
}

fn show(dir: String, rows: Vec<Entry>) {
    // Filling the list sends notifications back to us, so gather everything first and release the state.
    let Some((lv, icons)) = with(|s| {
        s.dir = dir;
        set_text(s.c[&ADDR], if s.dir.is_empty() { "This PC" } else { &s.dir });
        let ic: Vec<i32> = rows.iter().map(|e| icon(s, e)).collect();
        s.rows = rows.clone();
        set_text(s.status, &format!("{} items", rows.len()));
        (s.c[&LIST], ic)
    }) else { return };
    unsafe {
        SendMessageW(lv, WM_SETREDRAW, 0, 0);
        SendMessageW(lv, LVM_DELETEALLITEMS, 0, 0);
        for (i, e) in rows.iter().enumerate() {
            let cells = [e.name.clone(), if e.dir { String::new() } else { agent::human(e.size) }, when(e.mtime)];
            for (c, t) in cells.iter().enumerate() {
                let mut t = wide(t);
                let mut it: LVITEMW = std::mem::zeroed();
                it.mask = LVIF_TEXT | if c == 0 { LVIF_IMAGE } else { 0 };
                it.iItem = i as i32;
                it.iSubItem = c as i32;
                it.pszText = t.as_mut_ptr();
                it.iImage = icons[i];
                SendMessageW(lv, if c == 0 { LVM_INSERTITEMW } else { LVM_SETITEMW }, 0, &it as *const _ as isize);
            }
        }
        SendMessageW(lv, WM_SETREDRAW, 1, 0);
        windows_sys::Win32::Graphics::Gdi::InvalidateRect(lv, null(), 1);
    }
}

fn picked() -> Vec<(String, Entry)> {
    let Some((lv, dir, rows)) = with(|s| (s.c[&LIST], s.dir.clone(), s.rows.clone())) else { return vec![] };
    let mut v = vec![];
    let mut i = -1isize;
    loop {
        i = unsafe { SendMessageW(lv, LVM_GETNEXTITEM, i as usize, LVNI_SELECTED as isize) };
        if i < 0 {
            return v;
        }
        if let Some(e) = rows.get(i as usize) {
            v.push((join(&dir, &e.name), e.clone()));
        }
    }
}
fn dir() -> String {
    with(|s| s.dir.clone()).unwrap_or_default()
}

fn choose_folder(h: HWND) -> Option<PathBuf> {
    unsafe {
        let title = wide("Where should the files go on this PC?");
        let mut b: BROWSEINFOW = std::mem::zeroed();
        b.hwndOwner = h;
        b.lpszTitle = title.as_ptr();
        b.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        let id = SHBrowseForFolderW(&b);
        if id.is_null() {
            return None;
        }
        let mut p = [0u16; 260];
        let ok = SHGetPathFromIDListW(id, p.as_mut_ptr());
        CoTaskMemFree(id as _);
        (ok != 0).then(|| from_wide(&p).into())
    }
}
fn choose_files(h: HWND) -> Vec<String> {
    let mut b = vec![0u16; 65536];
    let filter: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
    unsafe {
        let mut o: OPENFILENAMEW = std::mem::zeroed();
        o.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        o.hwndOwner = h;
        o.lpstrFilter = filter.as_ptr();
        o.lpstrFile = b.as_mut_ptr();
        o.nMaxFile = b.len() as u32;
        o.Flags = OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY;
        if GetOpenFileNameW(&mut o) == 0 {
            return vec![];
        }
    }
    let parts: Vec<String> = b.split(|c| *c == 0).take_while(|p| !p.is_empty()).map(String::from_utf16_lossy).collect();
    if parts.len() == 1 { parts } else { parts[1..].iter().map(|n| join(&parts[0], n)).collect() }
}

fn upload(v: Vec<String>) {
    let d = dir();
    if d.is_empty() {
        with(|s| set_text(s.status, "Open a drive or folder first."));
    } else if !v.is_empty() {
        job(Job::Put { local: v, dir: d });
    }
}

fn command(h: HWND, id: i32) {
    let sel = picked();
    match id {
        GO => {
            let (focus, list, addr) = (unsafe { GetFocus() }, with(|s| s.c[&LIST]), with(|s| text_of(s.c[&ADDR])).unwrap_or_default());
            if Some(focus) == list {
                open_selected(sel);
            } else {
                let a = addr.trim().replace('/', "\\");
                let a = if a.len() == 2 && a.ends_with(':') { a + "\\" } else { a };
                job(Job::List(if a == "This PC" { String::new() } else { a }));
            }
        }
        UP => job(Job::List(parent(&dir()))),
        REFRESH => job(Job::List(dir())),
        DOWNLOAD if !sel.is_empty() => {
            if let Some(into) = choose_folder(h) {
                job(Job::Get { paths: sel.into_iter().map(|s| s.0).collect(), into });
            }
        }
        UPLOAD => upload(choose_files(h)),
        NEWDIR if !dir().is_empty() => {
            let taken = with(|s| s.rows.iter().map(|e| e.name.to_lowercase()).collect::<Vec<_>>()).unwrap_or_default();
            let name = (1..).map(|i| if i == 1 { "New folder".into() } else { format!("New folder ({i})") })
                .find(|n: &String| !taken.contains(&n.to_lowercase())).unwrap();
            job(Job::Do(Req::Mkdir(join(&dir(), &name)), dir()));
        }
        RENAME if sel.len() == 1 && !dir().is_empty() => {
            if let Some(lv) = with(|s| s.c[&LIST]) {
                unsafe {
                    SetFocus(lv);
                    let i = SendMessageW(lv, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                    SendMessageW(lv, LVM_EDITLABELW, i as usize, 0);
                }
            }
        }
        DELETE if !sel.is_empty() && !dir().is_empty() => {
            let what = if sel.len() == 1 { sel[0].1.name.clone() } else { format!("{} items", sel.len()) };
            if message(h, &format!("Move {what} to the Recycle Bin on the other PC?"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES {
                job(Job::Do(Req::Delete(sel.into_iter().map(|s| s.0).collect()), dir()));
            }
        }
        EDIT => match sel.into_iter().next() {
            Some((p, e)) if !e.dir => job(Job::Edit(p)),
            _ => {
                with(|s| set_text(s.status, "Select one file to edit."));
            }
        },
        CANCEL => PROGRESS.cancel.store(true, SeqCst),
        _ => {}
    }
}
fn open_selected(sel: Vec<(String, Entry)>) {
    match sel.into_iter().next() {
        Some((p, e)) if e.dir => job(Job::List(p)),
        Some((p, _)) => job(Job::Edit(p)),
        None => {}
    }
}

fn layout(h: HWND) {
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(h, &mut r);
        let (w, hh) = (r.right, r.bottom);
        let _ = with(|s| {
            let mv = |c: HWND, x, y, w, h| {
                MoveWindow(c, x, y, w, h, 1);
            };
            mv(s.c[&ADDR], px(164), px(9), (w - px(164 + 70)).max(px(50)), px(26));
            mv(s.c[&GO], w - px(62), px(8), px(54), px(28));
            mv(s.c[&LIST], px(8), px(78), w - px(16), (hh - px(78 + 30)).max(px(40)));
            mv(s.status, px(10), hh - px(24), w - px(20), px(20));
        });
    }
}

unsafe fn build(h: HWND, jobs: Sender<Job>) {
    let f = font(false);
    let mut c = HashMap::new();
    let mut btn = |id: i32, t: &str, x: i32, y: i32, w: i32| {
        c.insert(id, child(h, "BUTTON", t, WS_TABSTOP | if id == GO { BS_DEFPUSHBUTTON as u32 } else { 0 }, id, (x, y, w, 28), f));
    };
    btn(UP, "Up", 8, 8, 60);
    btn(REFRESH, "Refresh", 74, 8, 80);
    btn(GO, "Go", 700, 8, 54);
    let mut x = 8;
    for (id, t, w) in [(DOWNLOAD, "Download", 90), (UPLOAD, "Upload files", 100), (EDIT, "Edit", 60), (NEWDIR, "New folder", 90),
        (RENAME, "Rename", 74), (DELETE, "Delete", 70), (CANCEL, "Cancel transfer", 120)] {
        btn(id, t, x, 42, w);
        x += w + 6;
    }
    c.insert(ADDR, child(h, "EDIT", "", WS_TABSTOP | ES_AUTOHSCROLL as u32, ADDR, (164, 9, 400, 26), f));
    let lv = child(h, "SysListView32", "", WS_TABSTOP | WS_BORDER | LVS_REPORT | LVS_SHOWSELALWAYS | LVS_EDITLABELS | LVS_SHAREIMAGELISTS, LIST, (8, 78, 600, 300), f);
    let ex = LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER;
    SendMessageW(lv, LVM_SETEXTENDEDLISTVIEWSTYLE, ex as usize, ex as isize);
    let mut i: SHFILEINFOW = std::mem::zeroed();
    let il = SHGetFileInfoW(wide("x.txt").as_ptr(), 0x80, &mut i, std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_USEFILEATTRIBUTES | SHGFI_SYSICONINDEX | SHGFI_SMALLICON);
    SendMessageW(lv, LVM_SETIMAGELIST, LVSIL_SMALL as usize, il as isize);
    for (n, (t, w, fmt)) in [("Name", 380, LVCFMT_LEFT), ("Size", 100, LVCFMT_RIGHT), ("Changed", 140, LVCFMT_LEFT)].into_iter().enumerate() {
        let mut t = wide(t);
        let mut col: LVCOLUMNW = std::mem::zeroed();
        col.mask = LVCF_TEXT | LVCF_WIDTH | LVCF_FMT;
        col.pszText = t.as_mut_ptr();
        col.cx = px(w);
        col.fmt = fmt;
        SendMessageW(lv, LVM_INSERTCOLUMNW, n, &col as *const _ as isize);
    }
    c.insert(LIST, lv);
    let status = child(h, "STATIC", "", 0, 0, (8, 380, 600, 20), f);
    ST.with(|s| *s.borrow_mut() = Some(St { jobs, dir: String::new(), rows: vec![], icons: HashMap::new(), c, status }));
    // We run elevated; without this, Windows blocks files dragged from the normal Explorer.
    for m in [WM_DROPFILES, WM_COPYDATA, 0x0049] {
        ChangeWindowMessageFilterEx(h, m, MSGFLT_ALLOW, null_mut());
    }
    DragAcceptFiles(h, 1);
    SetTimer(h, 1, 300, None);
    layout(h);
}

unsafe extern "system" fn proc_(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_SIZE => layout(h),
        WM_GETMINMAXINFO => {
            (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: px(680), y: px(320) };
        }
        WM_COMMAND if (w >> 16) == 0 => command(h, (w & 0xFFFF) as i32),
        WM_NOTIFY if (*(l as *const NMHDR)).idFrom == LIST as usize => match (*(l as *const NMHDR)).code {
            LVN_BEGINDRAG => {
                DRAGGING.store(true, SeqCst);
                SetCapture(h);
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                with(|s| set_text(s.status, "Let go over a folder window or the desktop to download there."));
            }
            NM_DBLCLK => open_selected(picked()),
            LVN_KEYDOWN => match (*(l as *const NMLVKEYDOWN)).wVKey {
                VK_DELETE => command(h, DELETE),
                VK_BACK => command(h, UP),
                VK_F2 => command(h, RENAME),
                VK_F5 => command(h, REFRESH),
                _ => {}
            },
            LVN_BEGINLABELEDITW => return dir().is_empty() as isize, // drives cannot be renamed
            LVN_ENDLABELEDITW => {
                let it = &(*(l as *const NMLVDISPINFOW)).item;
                if !it.pszText.is_null() {
                    let n = (0..).take_while(|i| *it.pszText.add(*i) != 0).count();
                    let name = String::from_utf16_lossy(std::slice::from_raw_parts(it.pszText, n));
                    let old = with(|s| s.rows.get(it.iItem as usize).map(|e| e.name.clone())).flatten();
                    if let Some(old) = old.filter(|o| *o != name && !name.trim().is_empty()) {
                        if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
                            with(|s| set_text(s.status, "A name cannot contain \\ / : * ? \" < > |"));
                        } else {
                            let d = dir();
                            job(Job::Do(Req::Rename { from: join(&d, &old), to: join(&d, &name) }, d));
                        }
                    }
                }
            }
            _ => {}
        },
        WM_LBUTTONUP if DRAGGING.swap(false, SeqCst) => {
            ReleaseCapture();
            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            match drag::folder_at((p.x, p.y)) {
                Some(into) => job(Job::Get { paths: picked().into_iter().map(|s| s.0).collect(), into }),
                None => {
                    with(|s| set_text(s.status, "Not downloaded: let go over an open folder window or the desktop."));
                }
            }
        }
        WM_CAPTURECHANGED => DRAGGING.store(false, SeqCst),
        WM_DROPFILES => {
            let v = clip::drop_paths(w as _);
            DragFinish(w as _);
            upload(v);
        }
        WM_TIMER => {
            let t = PROGRESS.total.load(SeqCst);
            if BUSY.load(SeqCst) && t > 0 {
                let d = PROGRESS.done.load(SeqCst);
                let secs = crate::files::now().saturating_sub(STARTED.load(SeqCst)).max(1);
                with(|s| set_text(s.status, &format!("{}%  -  {} of {}  -  {}/s", d * 100 / t, agent::human(d), agent::human(t), agent::human(d / secs))));
            }
        }
        M_DONE => match unbox::<Done>(l) {
            Done::Listed(d, v) => show(d, v),
            Done::Ok(t, again) => {
                with(|s| set_text(s.status, &t));
                if let Some(d) = again {
                    job(Job::List(d));
                }
            }
            Done::Err(e) => {
                with(|s| set_text(s.status, "Failed."));
                if e != "cancelled" {
                    message(h, &e, MB_ICONWARNING);
                }
            }
        },
        WM_CLOSE => {
            if BUSY.load(SeqCst) && message(h, "A transfer is still running. Stop it and close?", MB_YESNO | MB_ICONQUESTION) != IDYES {
                return 0;
            }
            DestroyWindow(h);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(h, m, w, l),
    }
    0
}

pub fn run_window() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        OleInitialize(null());
        InitCommonControls();
        class("EdgeHopFiles", Some(proc_));
        let (tx, rx) = channel();
        let h = CreateWindowExW(0, wide("EdgeHopFiles").as_ptr(), wide(format!("Files on {} - EdgeHop", agent::peer_name())).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, CW_USEDEFAULT, CW_USEDEFAULT, px(860), px(560), null_mut(), null_mut(), hinst(), null());
        WIN.store(h as isize, SeqCst);
        build(h, tx);
        spawn(move || work(rx));
        ShowWindow(h, SW_SHOW);
        SetForegroundWindow(h);
        job(Job::List(String::new()));
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(h, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}
