use crate::net::err;
use std::ffi::{c_void, OsStr};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const CREATE_NEW_CONSOLE: u32 = 0x10;

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
pub fn from_wide(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())])
}
pub fn hinst() -> *mut c_void {
    unsafe { GetModuleHandleW(null()) }
}

/// Worker thread with a small stack; most of them only shuffle bytes.
pub fn spawn(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().stack_size(512 * 1024).spawn(f);
}

pub fn log(s: impl std::fmt::Display) {
    let p = crate::config::dir().join("edgehop.log");
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 512 * 1024) {
        let _ = std::fs::rename(&p, p.with_extension("old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} {s}", crate::files::now());
    }
}

pub fn message(owner: HWND, text: &str, flags: MESSAGEBOX_STYLE) -> i32 {
    unsafe { MessageBoxW(owner, wide(text).as_ptr(), wide("EdgeHop").as_ptr(), flags) }
}

pub fn recycle(paths: &[String]) -> io::Result<()> {
    let mut from: Vec<u16> = vec![];
    for p in paths {
        if p.trim_end_matches('\\').len() < 3 {
            return Err(err("refusing to delete a whole drive"));
        }
        from.extend(wide(p.replace('/', "\\")));
    }
    if from.is_empty() {
        return Ok(());
    }
    from.push(0);
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 || op.fAnyOperationsAborted != 0 {
        return Err(err(format!("delete failed (code {r}); the file may be open")));
    }
    Ok(())
}

pub fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut p: *mut u16 = null_mut();
    unsafe {
        let ok = SHGetKnownFolderPath(id, 0, null_mut(), &mut p) == 0 && !p.is_null();
        let dir = ok.then(|| {
            let n = (0..).take_while(|i| *p.add(*i) != 0).count();
            PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)))
        });
        CoTaskMemFree(p as _);
        dir
    }
}
pub fn downloads() -> PathBuf {
    known_folder(&FOLDERID_Downloads)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Downloads"))
        .join("EdgeHop")
}
/// Per-user scratch space (staged clipboard files, files opened for editing).
pub fn scratch() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("EdgeHop")
}

/// Opens through the running Explorer, so programs start with normal rights even though we are elevated.
pub fn open_normal(p: &std::path::Path) {
    let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
}
pub fn hidden(cmd: &str, args: &[&str]) -> io::Result<()> {
    let o = std::process::Command::new(cmd).args(args).creation_flags(CREATE_NO_WINDOW).output()?;
    if o.status.success() {
        return Ok(());
    }
    let text = [&o.stdout[..], &o.stderr[..]].concat();
    Err(err(format!("{cmd}: {}", String::from_utf8_lossy(&text).trim())))
}

// ---- small helpers for plain Win32 windows ----

pub fn px(v: i32) -> i32 {
    v * unsafe { GetDpiForSystem() } as i32 / 96
}
pub fn font(bold: bool) -> HFONT {
    unsafe {
        CreateFontW(-px(13), 0, 0, 0, if bold { 700 } else { 400 }, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr())
    }
}
pub fn class(name: &str, proc_: WNDPROC) {
    unsafe {
        let n = wide(name);
        let mut c: WNDCLASSW = std::mem::zeroed();
        c.lpfnWndProc = proc_;
        c.hInstance = hinst();
        c.lpszClassName = n.as_ptr();
        c.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        c.hIcon = LoadIconW(hinst(), 1 as _);
        c.hbrBackground = (COLOR_BTNFACE + 1) as _;
        RegisterClassW(&c);
    }
}
#[allow(clippy::too_many_arguments)]
pub fn child(parent: HWND, cls: &str, text: &str, style: u32, id: i32, r: (i32, i32, i32, i32), f: HFONT) -> HWND {
    unsafe {
        let ex = if cls == "EDIT" { WS_EX_CLIENTEDGE } else { 0 };
        let h = CreateWindowExW(ex, wide(cls).as_ptr(), wide(text).as_ptr(), WS_CHILD | WS_VISIBLE | style,
            px(r.0), px(r.1), px(r.2), px(r.3), parent, id as usize as _, hinst(), null());
        SendMessageW(h, WM_SETFONT, f as usize, 1);
        h
    }
}
pub fn text_of(h: HWND) -> String {
    unsafe {
        let mut b = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
        GetWindowTextW(h, b.as_mut_ptr(), b.len() as i32);
        from_wide(&b)
    }
}
pub fn set_text(h: HWND, s: &str) {
    unsafe { SetWindowTextW(h, wide(s).as_ptr()) };
}
/// Hands ownership of `v` to a window procedure; it takes it back with `unbox`.
pub fn post<T>(h: isize, msg: u32, v: T) {
    let p = Box::into_raw(Box::new(v));
    if unsafe { PostMessageW(h as _, msg, 0, p as isize) } == 0 {
        drop(unsafe { Box::from_raw(p) });
    }
}
/// # Safety
/// `l` must come from `post` with the same `T`, and be used once.
pub unsafe fn unbox<T>(l: isize) -> T {
    *Box::from_raw(l as *mut T)
}
