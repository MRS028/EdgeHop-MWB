//! Pairing and settings window.
use super::{install, util::*};
use crate::config::{self, Config};
use crate::proto::Side;
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

struct St {
    cfg: Config,
    user: String,
    key: HWND,
    side: HWND,
    ip: HWND,
    mb: HWND,
    clip: HWND,
    files: HWND,
    shell: HWND,
    note: HWND,
}
thread_local!(static ST: RefCell<Option<St>> = const { RefCell::new(None) });
const SIDES: [(Side, &str); 4] = [(Side::Right, "to the right of this PC"), (Side::Left, "to the left of this PC"),
    (Side::Top, "above this PC"), (Side::Bottom, "below this PC")];

unsafe fn build(h: HWND, cfg: Config, user: String) {
    let (f, b) = (font(false), font(true));
    let lbl = |t: &str, x, y, w, hh, f| child(h, "STATIC", t, 0, 0, (x, y, w, hh), f);
    lbl("1. Pairing code (must be the same on both PCs)", 20, 16, 420, 20, b);
    let key = child(h, "EDIT", &config::pretty_key(&config::normalize_key(&cfg.key).unwrap_or_default()), WS_TABSTOP | ES_UPPERCASE as u32 | ES_AUTOHSCROLL as u32, 10, (20, 40, 260, 26), f);
    child(h, "BUTTON", "Create new code", WS_TABSTOP, 11, (290, 39, 130, 28), f);
    lbl("Create it on the first PC, then type the same code on the second.", 20, 72, 420, 20, f);
    lbl("2. Where is the other PC?", 20, 106, 420, 20, b);
    let side = child(h, "COMBOBOX", "", WS_TABSTOP | CBS_DROPDOWNLIST as u32, 12, (20, 130, 260, 200), f);
    for (s, t) in SIDES {
        SendMessageW(side, CB_ADDSTRING, 0, wide(t).as_ptr() as isize);
        if s == cfg.side {
            SendMessageW(side, CB_SETCURSEL, SendMessageW(side, CB_GETCOUNT, 0, 0) as usize - 1, 0);
        }
    }
    lbl("3. What may the other PC do here?", 20, 172, 420, 20, b);
    let chk = |t: &str, id, y, on: bool| {
        let c = child(h, "BUTTON", t, WS_TABSTOP | BS_AUTOCHECKBOX as u32, id, (20, y, 420, 22), f);
        SendMessageW(c, BM_SETCHECK, on as usize, 0);
        c
    };
    let clip = chk("Share the clipboard (text, pictures, copied files)", 13, 196, cfg.sync_clipboard);
    let files = chk("Browse, read and change files on this PC", 14, 220, cfg.allow_files);
    let shell = chk("Open a terminal on this PC with administrator rights", 15, 244, cfg.allow_shell);
    lbl("Bring copied files over automatically up to (MB):", 20, 280, 300, 20, f);
    let mb = child(h, "EDIT", &cfg.auto_files_mb.to_string(), WS_TABSTOP | ES_NUMBER as u32, 16, (330, 277, 90, 26), f);
    lbl("Other PC's IP address (only if it is not found):", 20, 314, 300, 20, f);
    let ip = child(h, "EDIT", &cfg.peer_ip, WS_TABSTOP | ES_AUTOHSCROLL as u32, 17, (330, 311, 90, 26), f);
    let note = lbl("", 20, 352, 270, 40, f);
    child(h, "BUTTON", "Save and start", WS_TABSTOP | BS_DEFPUSHBUTTON as u32, 1, (290, 352, 130, 32), b);
    ST.with(|s| *s.borrow_mut() = Some(St { cfg, user, key, side, ip, mb, clip, files, shell, note }));
}

unsafe fn save(h: HWND) {
    let r = ST.with(|s| {
        let mut g = s.borrow_mut();
        let s = g.as_mut()?;
        let Some(k) = config::normalize_key(&text_of(s.key)) else {
            message(h, "The pairing code must be 20 letters and digits.\n\nOn the first PC press \"Create new code\"; on the second PC type the same code.", MB_ICONWARNING);
            return None;
        };
        let ip = text_of(s.ip).trim().to_string();
        if !ip.is_empty() && ip.parse::<std::net::Ipv4Addr>().is_err() {
            message(h, "The IP address should look like 192.168.0.12, or be empty.", MB_ICONWARNING);
            return None;
        }
        let on = |c| SendMessageW(c, BM_GETCHECK, 0, 0) == 1;
        let side = SIDES[(SendMessageW(s.side, CB_GETCURSEL, 0, 0).max(0) as usize).min(3)].0;
        let c = &mut s.cfg;
        // Only an actual choice counts as the newest layout.
        if side != c.side || c.key.is_empty() {
            c.side = side;
            c.side_ts = crate::files::now();
        }
        c.key = k;
        c.peer_ip = ip;
        c.auto_files_mb = text_of(s.mb).parse().unwrap_or(200);
        c.sync_clipboard = on(s.clip);
        c.allow_files = on(s.files);
        c.allow_shell = on(s.shell);
        set_text(s.note, "Setting up...");
        Some((c.clone(), s.user.clone(), s.note))
    });
    let Some((c, user, note)) = r else { return };
    EnableWindow(h, 0);
    // Stop first: a running agent may save its own copy of the settings.
    install::stop_agent();
    let r = c.save().and_then(|_| install::install(&user));
    EnableWindow(h, 1);
    match r {
        Ok(()) => {
            message(h, "EdgeHop is running and will start by itself every time you sign in to Windows. Look for its icon near the clock.\n\nDo the same on the other PC with the same code; they will find each other.", MB_ICONINFORMATION);
            DestroyWindow(h);
        }
        Err(e) => {
            set_text(note, "");
            message(h, &format!("Setup did not finish:\n\n{e}"), MB_ICONERROR);
        }
    }
}

unsafe extern "system" fn proc_(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_COMMAND if w & 0xFFFF == 1 => save(h),
        WM_COMMAND if w & 0xFFFF == 2 => {
            DestroyWindow(h);
        }
        WM_COMMAND if w & 0xFFFF == 11 => {
            let k = config::new_key();
            ST.with(|s| {
                if let Some(s) = &*s.borrow() {
                    set_text(s.key, &k);
                    set_text(s.note, "Write this code down, then type it on the other PC.");
                }
            });
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(h, m, w, l),
    }
    0
}

pub fn run(user: String) {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        InitCommonControls();
        if let Some(e) = (!cfg!(feature = "testhooks")).then(install::secure_config_dir).and_then(Result::err) {
            message(null_mut(), &format!("The settings folder could not be protected:\n\n{e}"), MB_ICONERROR);
            return;
        }
        class("EdgeHopSetup", Some(proc_));
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut r = RECT { left: 0, top: 0, right: px(440), bottom: px(402) };
        AdjustWindowRectEx(&mut r, style, 0, 0);
        let (ww, hh) = (r.right - r.left, r.bottom - r.top);
        let h = CreateWindowExW(0, wide("EdgeHopSetup").as_ptr(), wide("EdgeHop settings").as_ptr(), style,
            (GetSystemMetrics(SM_CXSCREEN) - ww) / 2, (GetSystemMetrics(SM_CYSCREEN) - hh) / 2, ww, hh, null_mut(), null_mut(), hinst(), null());
        build(h, Config::load().ok().or_else(install::adopt_old_settings).unwrap_or_default(), user);
        ShowWindow(h, SW_SHOW);
        SetForegroundWindow(h);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(h, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}
