// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Dragging files from one PC to the other.
//!
//! Windows tells nobody what is being dragged until it is dropped. So when a file drag reaches the shared
//! edge, an almost invisible window catches the drop there; the files then travel with the cursor and are
//! copied to the folder under it once the real mouse button is released.
use super::util::*;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::Duration;
use windows::core::Interface;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IServiceProvider, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{IShellBrowser, IShellWindows, IWebBrowser2, SID_STopLevelBrowser, ShellWindows};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static NET: AtomicIsize = AtomicIsize::new(0);
static LABEL: AtomicIsize = AtomicIsize::new(0);
static CAUGHT: Mutex<Option<Sender<Vec<String>>>> = Mutex::new(None);

fn class_of(h: HWND) -> String {
    let mut b = [0u16; 80];
    unsafe { GetClassNameW(h, b.as_mut_ptr(), 80) };
    from_wide(&b)
}
fn root_at(p: (i32, i32)) -> HWND {
    unsafe { GetAncestor(WindowFromPoint(POINT { x: p.0, y: p.1 }), GA_ROOT) }
}

unsafe extern "system" fn net_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_DROPFILES {
        let v = super::clip::drop_paths(w as _);
        // Wine does not carry the file list between processes the way Windows does.
        #[cfg(feature = "testhooks")]
        let v = if v.is_empty() { std::fs::read_to_string(crate::config::dir().join("dragged.txt")).into_iter().collect() } else { v };
        DragFinish(w as _);
        if let Some(s) = CAUGHT.lock().unwrap().take() {
            let _ = s.send(v);
        }
        return 0;
    }
    DefWindowProcW(h, m, w, l)
}
unsafe extern "system" fn label_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_PAINT {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(h, &mut ps);
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(h, &mut r);
        let f = font(false);
        let old = SelectObject(dc, f as _);
        SetBkMode(dc, TRANSPARENT as _);
        DrawTextW(dc, wide(text_of(h)).as_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, old);
        DeleteObject(f as _);
        EndPaint(h, &ps);
        return 0;
    }
    DefWindowProcW(h, m, w, l)
}

/// Creates the helper windows. Call on the UI thread.
pub fn init() {
    unsafe {
        let ex = WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let make = |name: &str, proc_: WNDPROC, ex: u32, w: i32, h: i32, alpha: u8| {
            class(name, proc_);
            let win = CreateWindowExW(ex, wide(name).as_ptr(), std::ptr::null(), WS_POPUP, 0, 0, w, h, null_mut(), null_mut(), hinst(), std::ptr::null());
            SetLayeredWindowAttributes(win, 0, alpha, LWA_ALPHA);
            win
        };
        let net = make("EdgeHopNet", Some(net_proc), ex, 160, 160, 1);
        // Explorer runs with normal rights and we do not; without this its drops are blocked.
        for m in [WM_DROPFILES, WM_COPYDATA, 0x0049] {
            ChangeWindowMessageFilterEx(net, m, MSGFLT_ALLOW, null_mut());
        }
        DragAcceptFiles(net, 1);
        NET.store(net as isize, SeqCst);
        LABEL.store(make("EdgeHopLabel", Some(label_proc), ex | WS_EX_TRANSPARENT, px(130), px(26), 235) as isize, SeqCst);
    }
}

/// Is the drag that began at `from` one of Explorer's file drags (not a window move, scroll or selection)?
fn is_file_drag(from: (i32, i32)) -> bool {
    unsafe {
        let root = root_at(from);
        let class = class_of(root);
        let explorer = matches!(class.as_str(), "CabinetWClass" | "ExploreWClass" | "Progman" | "WorkerW")
            || (cfg!(feature = "testhooks") && class == "DragTest");
        if !explorer {
            return false;
        }
        let mut g: GUITHREADINFO = std::mem::zeroed();
        g.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        GetGUIThreadInfo(GetWindowThreadProcessId(root, null_mut()), &mut g);
        // Scrolling and rubber-band selection capture the mouse in Explorer's own window; a real drag does not.
        let own = !g.hwndCapture.is_null() && (g.hwndCapture == root || IsChild(root, g.hwndCapture) != 0);
        let ok = g.flags & GUI_INMOVESIZE == 0 && !own;
        log(format!("drag at the edge from {class}: capture {:?}, flags {:#x}, files: {ok}", class_of(g.hwndCapture), g.flags));
        ok
    }
}

/// Takes the dragged files out of the running drag. `at` is the cursor, `release` lets go of the button for Windows.
pub fn catch(from: (i32, i32), at: (i32, i32), nudge: impl Fn(), release: impl Fn()) -> Option<Vec<String>> {
    if !is_file_drag(from) {
        return None;
    }
    let net = NET.load(SeqCst) as HWND;
    let (s, r) = channel();
    *CAUGHT.lock().unwrap() = Some(s);
    unsafe { SetWindowPos(net, HWND_TOPMOST, at.0 - 80, at.1 - 80, 160, 160, SWP_NOACTIVATE | SWP_SHOWWINDOW) };
    // The drag must notice our window before the button goes up.
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(30));
        nudge();
    }
    std::thread::sleep(Duration::from_millis(30));
    release();
    let v = r.recv_timeout(Duration::from_millis(1500)).ok().filter(|v| !v.is_empty());
    CAUGHT.lock().unwrap().take();
    unsafe { ShowWindowAsync(net, SW_HIDE) };
    if v.is_none() {
        log("the drag did not hand over any files");
    }
    v
}

/// Small note next to the cursor while files travel with it.
pub fn label(count: u32) {
    let h = LABEL.load(SeqCst) as HWND;
    set_text(h, &if count == 1 { "1 item".into() } else { format!("{count} items") });
}
pub fn label_at(p: Option<(i32, i32)>) {
    let h = LABEL.load(SeqCst) as HWND;
    unsafe {
        match p {
            Some((x, y)) => SetWindowPos(h, HWND_TOPMOST, x + px(16), y + px(18), 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS),
            None => ShowWindowAsync(h, SW_HIDE),
        };
    }
}

/// The folder shown at this point: the desktop, or an Explorer window's current tab.
pub fn folder_at(p: (i32, i32)) -> Option<PathBuf> {
    let root = root_at(p);
    match class_of(root).as_str() {
        "Progman" | "WorkerW" => known_folder(&FOLDERID_Desktop),
        "CabinetWClass" | "ExploreWClass" => unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let r = explorer_folder(root);
            if let Err(e) = &r {
                log(format!("folder under the cursor: {e}"));
            }
            if init.is_ok() {
                CoUninitialize();
            }
            r.ok().flatten().filter(|d| d.is_dir())
        },
        _ => None,
    }
}
unsafe fn explorer_folder(root: HWND) -> windows::core::Result<Option<PathBuf>> {
    let all: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
    // Windows 11 tabs share one top-level window; the active tab is the first in z-order.
    let tab = FindWindowExW(root, null_mut(), wide("ShellTabWindowClass").as_ptr(), std::ptr::null());
    for i in 0..all.Count()? {
        let Ok(b) = all.Item(&i.into()).and_then(|d| d.cast::<IWebBrowser2>()) else { continue };
        if b.HWND().map_or(true, |h| h.0 as isize as i32 != root as isize as i32) {
            continue;
        }
        if !tab.is_null() {
            let own = b.cast::<IServiceProvider>()
                .and_then(|s| s.QueryService::<IShellBrowser>(&SID_STopLevelBrowser))
                .and_then(|s| s.GetWindow());
            if own.is_ok_and(|w| w.0 as isize as i32 != tab as isize as i32) {
                continue;
            }
        }
        let url = b.LocationURL()?.to_string();
        let (mut out, mut n) = ([0u16; 2084], 2084u32);
        if url.is_empty() || PathCreateFromUrlW(wide(&url).as_ptr(), out.as_mut_ptr(), &mut n, 0) != 0 {
            return Ok(None); // "This PC" and other places without a real folder
        }
        return Ok(Some(from_wide(&out).into()));
    }
    Ok(None)
}
