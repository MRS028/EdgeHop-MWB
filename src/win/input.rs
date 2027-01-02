// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Low-level hooks on the PC you are sitting at, and input injection on the other one.
use super::{agent, drag, util::*};
use crate::edge::{self, Pt, Rect};
use crate::proto::{Ctl, Side};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, Ordering::SeqCst};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, OpenInputDesktop};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Accessibility::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Marks events we inject, so our own hooks leave them alone.
const MARK: usize = 0x5E70_1A5E;
const M_ENTER: u32 = WM_APP + 1;
const M_LOCAL: u32 = WM_APP + 2;
const M_REHOOK: u32 = WM_APP + 3;

/// Our mouse and keyboard currently drive the other PC.
static REMOTE: AtomicBool = AtomicBool::new(false);
static LINKED: AtomicBool = AtomicBool::new(false);
pub static PINNED: AtomicBool = AtomicBool::new(false);
static SIDE: AtomicU8 = AtomicU8::new(0);
static OUT: Mutex<Option<Sender<Ctl>>> = Mutex::new(None);
static MONS: Mutex<Vec<Rect>> = Mutex::new(vec![]);
static HOOK_TID: AtomicU32 = AtomicU32::new(0);
static UI: AtomicIsize = AtomicIsize::new(0);
static UI_HOTKEY: AtomicU32 = AtomicU32::new(0);
static BUTTONS: AtomicU32 = AtomicU32::new(0);
/// Keys whose press the local PC saw; their release must stay local too.
static LOCAL_DOWN: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];
/// Keys held while driving the other PC (Windows does not track swallowed keys for us).
static REMOTE_DOWN: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];
/// Where the left button went down, and whether this drag was already examined at the edge.
static DOWN_AT: Mutex<Pt> = Mutex::new((0, 0));
static EXAMINED: AtomicBool = AtomicBool::new(false);
/// The real left button, whatever Windows was told.
static HELD: AtomicBool = AtomicBool::new(false);
/// Our files, travelling on the other PC's screen.
static CARRY: Mutex<Option<Vec<String>>> = Mutex::new(None);
/// The other PC's files, travelling on our screen.
static INCOMING: Mutex<Option<Vec<String>>> = Mutex::new(None);
static HAS_INCOMING: AtomicBool = AtomicBool::new(false);
static EAT_UP: AtomicU32 = AtomicU32::new(0);
/// When the user was last told that the other PC refuses input.
static TOLD_BLOCKED: Mutex<Option<Instant>> = Mutex::new(None);

struct Driven {
    active: bool,
    pos: Pt,
    last: Instant,
    checked: Instant,
    /// How often in a row the desktop was found closed to us.
    refused: u32,
    down_at: Pt,
    examined: bool,
    carry: bool,
    buttons: u32,
    keys: Vec<(u16, u16, bool)>,
}
static DRIVEN: Mutex<Option<Driven>> = Mutex::new(None);

pub fn set_side(s: Side) {
    SIDE.store(s as u8, SeqCst);
}
fn side() -> Side {
    [Side::Left, Side::Right, Side::Top, Side::Bottom][SIDE.load(SeqCst) as usize & 3]
}
pub fn send(m: Ctl) {
    if let Some(s) = &*OUT.lock().unwrap() {
        let _ = s.send(m);
    }
}

pub fn refresh_monitors() {
    unsafe extern "system" fn each(_: HMONITOR, _: HDC, r: *mut RECT, l: LPARAM) -> i32 {
        let r = &*r;
        (*(l as *mut Vec<Rect>)).push(Rect { l: r.left, t: r.top, r: r.right, b: r.bottom });
        1
    }
    let mut v: Vec<Rect> = vec![];
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(each), &mut v as *mut _ as isize) };
    if !v.is_empty() {
        *MONS.lock().unwrap() = v;
    }
}
fn mons() -> Vec<Rect> {
    MONS.lock().unwrap().clone()
}

fn to_hook(msg: u32, l: isize) {
    unsafe { PostThreadMessageW(HOOK_TID.load(SeqCst), msg, 0, l) };
}
fn cursor() -> Pt {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

pub fn linked(tx: Option<Sender<Ctl>>) {
    let up = tx.is_some();
    *OUT.lock().unwrap() = tx;
    LINKED.store(up, SeqCst);
    if up {
        to_hook(M_REHOOK, 0);
    } else {
        take_back(None);
        incoming(None);
        release_driven();
    }
}

fn go_remote(at: u16) {
    if REMOTE.swap(true, SeqCst) {
        return;
    }
    for (i, d) in REMOTE_DOWN.iter().enumerate() {
        d.store(LOCAL_DOWN[i].load(SeqCst) && unsafe { GetAsyncKeyState(i as i32) } < 0, SeqCst);
    }
    release_driven();
    send(Ctl::Enter { at });
    to_hook(M_ENTER, 0);
}

/// The local PC gets its mouse and keyboard back.
fn take_back(at: Option<u16>) -> bool {
    if !REMOTE.swap(false, SeqCst) {
        return false;
    }
    CARRY.lock().unwrap().take();
    let p = match at {
        Some(a) => edge::landing(&mons(), side(), a),
        None => cursor(),
    };
    to_hook(M_LOCAL, (p.0 as u32 as u64 | (p.1 as u32 as u64) << 32) as isize);
    true
}

pub fn toggle() {
    if take_back(None) {
        send(Ctl::Release);
    } else if LINKED.load(SeqCst) {
        go_remote(32768);
    }
}

/// A drag with our own mouse reached the edge.
fn drag_out(at: u16, p: Pt) {
    let from = *DOWN_AT.lock().unwrap();
    spawn(move || {
        let nudge = || { mouse(1, 0, 0, MOUSEEVENTF_MOVE); mouse(-1, 0, 0, MOUSEEVENTF_MOVE) };
        let Some(v) = drag::catch(from, p, nudge, || button(0, false)) else { return };
        BUTTONS.fetch_and(!1, SeqCst);
        if !HELD.load(SeqCst) || !LINKED.load(SeqCst) {
            return; // let go at the edge: nothing was moved
        }
        let count = v.len() as u32;
        go_remote(at);
        *CARRY.lock().unwrap() = Some(v);
        send(Ctl::Carry { count });
    });
}
/// A drag on this PC, made with the other PC's mouse, reached the edge back to it.
fn drag_back(at: u16, p: Pt, from: Pt) {
    spawn(move || {
        let nudge = || { mouse(1, 0, 0, MOUSEEVENTF_MOVE); mouse(-1, 0, 0, MOUSEEVENTF_MOVE) };
        let Some(carry) = drag::catch(from, p, nudge, || button(0, false)) else { return };
        let mut g = DRIVEN.lock().unwrap();
        if let Some(d) = g.as_mut().filter(|d| d.active && d.buttons & 1 != 0) {
            d.buttons &= !1;
            let_go(d);
            agent::offer(&carry);
            send(Ctl::Leave { at, blocked: false, carry });
        }
    });
}
fn incoming(v: Option<Vec<String>>) -> Option<Vec<String>> {
    HAS_INCOMING.store(v.is_some(), SeqCst);
    match &v {
        Some(v) => drag::label(v.len() as u32),
        None => drag::label_at(None),
    }
    std::mem::replace(&mut *INCOMING.lock().unwrap(), v)
}

fn hotkey(vk: u32) -> bool {
    if !matches!(vk as u16, VK_HOME | 0x46 | 0x54 | 0x50 | 0x4C | 0x53 | 0x5A) {
        return false;
    }
    let remote = REMOTE.load(SeqCst);
    let down = |v: u16| if remote { REMOTE_DOWN[v as usize].load(SeqCst) } else { unsafe { GetAsyncKeyState(v as i32) < 0 } };
    (down(VK_LCONTROL) || down(VK_RCONTROL)) && (down(VK_LMENU) || down(VK_RMENU))
        // Letters also need Shift: editors already use Ctrl+Alt+L, T and F.
        && (down(VK_LSHIFT) || down(VK_RSHIFT)) == (vk as u16 != VK_HOME) && !down(VK_LWIN) && !down(VK_RWIN)
}

unsafe extern "system" fn key_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let k = &*(l as *const KBDLLHOOKSTRUCT);
    if code < 0 || k.dwExtraInfo == MARK {
        return CallNextHookEx(null_mut(), code, w, l);
    }
    let up = k.flags & LLKHF_UP != 0;
    let i = (k.vkCode & 255) as usize;
    if up && EAT_UP.compare_exchange(k.vkCode, 0, SeqCst, SeqCst).is_ok() {
        return 1;
    }
    if !up && hotkey(k.vkCode) {
        if EAT_UP.swap(k.vkCode, SeqCst) != k.vkCode {
            PostMessageW(UI.load(SeqCst) as _, UI_HOTKEY.load(SeqCst), k.vkCode as usize, 0);
        }
        return 1;
    }
    let remote = REMOTE.load(SeqCst);
    if remote {
        REMOTE_DOWN[i].store(!up, SeqCst);
        if !up && LOCAL_DOWN[i].load(SeqCst) && GetAsyncKeyState(i as i32) < 0 {
            return 1; // auto-repeat of a key pressed before crossing over; its release will stay here
        }
    }
    if remote && !(up && LOCAL_DOWN[i].swap(false, SeqCst)) {
        send(Ctl::Key { vk: k.vkCode as u16, scan: k.scanCode as u16, ext: k.flags & LLKHF_EXTENDED != 0, up });
        return 1;
    }
    LOCAL_DOWN[i].store(!up, SeqCst);
    CallNextHookEx(null_mut(), code, w, l)
}

unsafe extern "system" fn mouse_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let m = &*(l as *const MSLLHOOKSTRUCT);
    let foreign = m.flags & LLMHF_INJECTED != 0 && !cfg!(feature = "testhooks");
    if code < 0 || m.dwExtraInfo == MARK || foreign {
        return CallNextHookEx(null_mut(), code, w, l);
    }
    let hi = (m.mouseData >> 16) as u16;
    let button = match w as u32 {
        WM_LBUTTONDOWN => Some((0, true)),
        WM_LBUTTONUP => Some((0, false)),
        WM_RBUTTONDOWN => Some((1, true)),
        WM_RBUTTONUP => Some((1, false)),
        WM_MBUTTONDOWN => Some((2, true)),
        WM_MBUTTONUP => Some((2, false)),
        WM_XBUTTONDOWN => Some((2 + hi as u8, true)),
        WM_XBUTTONUP => Some((2 + hi as u8, false)),
        _ => None,
    };
    if let Some((0, down)) = button {
        HELD.store(down, SeqCst);
        if down {
            *DOWN_AT.lock().unwrap() = (m.pt.x, m.pt.y);
            EXAMINED.store(false, SeqCst);
        } else if HAS_INCOMING.load(SeqCst) {
            if let Some(v) = incoming(None) {
                agent::drop_here(v, (m.pt.x, m.pt.y));
            }
            return 1; // Windows never saw this button go down here
        }
    }
    if REMOTE.load(SeqCst) {
        if let Some((0, false)) = button {
            let carried = CARRY.lock().unwrap().take();
            if let Some(paths) = carried {
                agent::offer(&paths);
                send(Ctl::Drop { paths });
                return 1;
            }
        }
        if let Some((b, down)) = button {
            if !down && BUTTONS.fetch_and(!(1 << b), SeqCst) & 1 << b != 0 {
                return CallNextHookEx(null_mut(), code, w, l);
            }
            send(Ctl::Button { button: b, down });
        } else {
            match w as u32 {
                WM_MOUSEMOVE => {
                    let c = cursor();
                    let (dx, dy) = (m.pt.x - c.0, m.pt.y - c.1);
                    if (dx, dy) != (0, 0) {
                        send(Ctl::Move { dx, dy });
                    }
                }
                WM_MOUSEWHEEL => send(Ctl::Wheel { delta: hi as i16 as i32, horizontal: false }),
                WM_MOUSEHWHEEL => send(Ctl::Wheel { delta: hi as i16 as i32, horizontal: true }),
                _ => {}
            }
        }
        return 1;
    }
    if let Some((b, down)) = button {
        if down { BUTTONS.fetch_or(1 << b, SeqCst) } else { BUTTONS.fetch_and(!(1 << b), SeqCst) };
    } else if w as u32 == WM_MOUSEMOVE && HAS_INCOMING.load(SeqCst) {
        drag::label_at(Some((m.pt.x, m.pt.y)));
    } else if w as u32 == WM_MOUSEMOVE && LINKED.load(SeqCst) && !PINNED.load(SeqCst) && BUTTONS.load(SeqCst) == 1 {
        if !EXAMINED.load(SeqCst) {
            let hit = edge::touches(&MONS.lock().unwrap(), (m.pt.x, m.pt.y), side());
            if let Some(at) = hit {
                EXAMINED.store(true, SeqCst);
                drag_out(at, edge::clamp(&mons(), (m.pt.x, m.pt.y)));
            }
        }
    } else if w as u32 == WM_MOUSEMOVE && LINKED.load(SeqCst) && !PINNED.load(SeqCst) && BUTTONS.load(SeqCst) == 0 {
        let hit = edge::touches(&MONS.lock().unwrap(), (m.pt.x, m.pt.y), side());
        if let Some(at) = hit {
            go_remote(at);
            return 1;
        }
    }
    CallNextHookEx(null_mut(), code, w, l)
}

/// UAC, Ctrl+Alt+Del or the lock screen took over here: stop driving the other PC, or keys would stay stuck there.
unsafe extern "system" fn desktop_switched(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    if take_back(None) {
        send(Ctl::Release);
    }
    BUTTONS.store(0, SeqCst);
    LOCAL_DOWN.iter().for_each(|d| d.store(false, SeqCst));
    to_hook(M_REHOOK, 0);
}

unsafe extern "system" fn cloak_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_SETCURSOR {
        SetCursor(null_mut());
        return 1;
    }
    DefWindowProcW(h, m, w, l)
}

pub fn start(ui: isize, hotkey_msg: u32) {
    UI.store(ui, SeqCst);
    UI_HOTKEY.store(hotkey_msg, SeqCst);
    refresh_monitors();
    let (ready, wait) = std::sync::mpsc::channel();
    spawn(move || unsafe {
        let mut m: MSG = std::mem::zeroed();
        PeekMessageW(&mut m, null_mut(), 0, 0, PM_NOREMOVE); // creates the queue
        HOOK_TID.store(GetCurrentThreadId(), SeqCst);
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        class("EdgeHopCloak", Some(cloak_proc));
        let ex = WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let cloak = CreateWindowExW(ex, wide("EdgeHopCloak").as_ptr(), null(), WS_POPUP, 0, 0, 64, 64, null_mut(), null_mut(), hinst(), null());
        SetLayeredWindowAttributes(cloak, 0, 1, LWA_ALPHA);
        SetWinEventHook(EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH, null_mut(), Some(desktop_switched), 0, 0, WINEVENT_OUTOFCONTEXT);
        let hook = || (SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), hinst(), 0), SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), hinst(), 0));
        let mut hooks = hook();
        if hooks.0.is_null() || hooks.1.is_null() {
            log("could not install the input hooks");
        }
        let _ = ready.send(());
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            match m.message {
                M_ENTER if m.hwnd.is_null() && REMOTE.load(SeqCst) => {
                    // Park in the middle, so movement in every direction can be measured.
                    let (x, y) = (GetSystemMetrics(SM_CXSCREEN) / 2, GetSystemMetrics(SM_CYSCREEN) / 2);
                    SetWindowPos(cloak, HWND_TOPMOST, x - 32, y - 32, 64, 64, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    SetCursorPos(x, y);
                }
                M_LOCAL if m.hwnd.is_null() => {
                    ShowWindow(cloak, SW_HIDE);
                    if !REMOTE.load(SeqCst) {
                        SetCursorPos(m.lParam as i32, (m.lParam >> 32) as i32);
                    }
                }
                M_REHOOK if m.hwnd.is_null() => {
                    // Windows silently drops hooks that were once too slow; renew them at natural breaks.
                    UnhookWindowsHookEx(hooks.0);
                    UnhookWindowsHookEx(hooks.1);
                    hooks = hook();
                }
                _ => {
                    DispatchMessageW(&m);
                }
            }
        }
    });
    let _ = wait.recv();
}

// ---- the driven side ----

fn inject(i: INPUT) {
    unsafe { SendInput(1, &i, std::mem::size_of::<INPUT>() as i32) };
}
fn mouse(dx: i32, dy: i32, data: i32, flags: u32) {
    inject(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: MARK } },
    });
}
fn move_to(m: &[Rect], p: Pt) {
    let b = edge::bounds(m);
    // Smallest 0..65536 value that Windows maps back to exactly this pixel.
    let f = |v: i32, lo: i32, hi: i32| (((v - lo) as i64 * 65536 + (hi - lo) as i64 - 1) / (hi - lo) as i64) as i32;
    mouse(f(p.0, b.l, b.r), f(p.1, b.t, b.b), 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK);
}
fn button(b: u8, down: bool) {
    let (f, d) = match (b, down) {
        (0, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (0, false) => (MOUSEEVENTF_LEFTUP, 0),
        (1, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (1, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (2, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (2, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (n @ 3..=4, true) => (MOUSEEVENTF_XDOWN, n as i32 - 2),
        (n @ 3..=4, false) => (MOUSEEVENTF_XUP, n as i32 - 2),
        _ => return,
    };
    mouse(0, 0, d, f);
}
fn key(vk: u16, scan: u16, ext: bool, up: bool) {
    let mut flags = if up { KEYEVENTF_KEYUP } else { 0 };
    let mut v = vk;
    if vk == VK_PACKET {
        flags |= KEYEVENTF_UNICODE; // text typed by an input method such as Avro
        v = 0;
    } else if ext {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    inject(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: v, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: MARK } },
    });
}

fn let_go(d: &mut Driven) {
    for b in 0..5 {
        if d.buttons >> b & 1 == 1 {
            button(b, false);
        }
    }
    for (vk, scan, ext) in d.keys.drain(..) {
        key(vk, scan, ext, true);
    }
    if d.carry {
        d.carry = false;
        drag::label_at(None);
    }
    d.buttons = 0;
    d.active = false;
}
fn release_driven() {
    if let Some(d) = &mut *DRIVEN.lock().unwrap() {
        let_go(d);
    }
}

/// An error code while UAC's secure desktop or the lock screen is showing. Windows also refuses now and then
/// for a moment when it is merely busy, so one refusal proves nothing.
fn desktop_refusal() -> Option<u32> {
    #[cfg(feature = "testhooks")]
    if crate::config::dir().join("refuse-desktop").exists() {
        return Some(ERROR_ACCESS_DENIED);
    }
    unsafe {
        let d = OpenInputDesktop(0, 0, 0x100);
        if d.is_null() {
            return Some(GetLastError());
        }
        CloseDesktop(d);
        None
    }
}
/// The other PC sent us back. True if the user should be told: once, until control worked again or some time has passed.
fn tell_blocked(blocked: bool) -> bool {
    let mut t = TOLD_BLOCKED.lock().unwrap();
    if !blocked {
        *t = None;
        return false;
    }
    log("the other PC refused our input");
    let tell = t.is_none_or(|t| t.elapsed() > Duration::from_secs(600));
    if tell {
        *t = Some(Instant::now());
    }
    tell
}

/// Handles one message from the other PC. Returns text worth showing to the user.
pub fn handle(m: Ctl) -> Option<&'static str> {
    match m {
        Ctl::Leave { at, blocked, carry } => {
            // The button must still be down, or there would be no moment to let the files go.
            if take_back(Some(at)) && !carry.is_empty() && HELD.load(SeqCst) {
                incoming(Some(carry));
            }
            return tell_blocked(blocked).then_some("The other PC is showing a UAC prompt or its lock screen. Please answer it on that PC.");
        }
        Ctl::Release => release_driven(),
        Ctl::LockScreen => {
            unsafe { LockWorkStation() };
        }
        Ctl::Enter { at } => {
            take_back(None);
            refresh_monitors();
            let m = mons();
            let pos = edge::landing(&m, side(), at);
            let mut g = DRIVEN.lock().unwrap();
            if let Some(d) = &mut *g {
                let_go(d);
            }
            let t = Instant::now();
            *g = Some(Driven { active: true, pos, last: t, checked: t, refused: 0, down_at: pos, examined: false, carry: false, buttons: 0, keys: vec![] });
            move_to(&m, pos);
        }
        Ctl::Move { .. } | Ctl::Button { .. } | Ctl::Wheel { .. } | Ctl::Key { .. }
            | Ctl::Carry { .. } | Ctl::Drop { .. } => drive(m),
        Ctl::Hello2 { .. } | Ctl::Ping => {}
    }
    None
}

fn drive(m: Ctl) {
    let mut g = DRIVEN.lock().unwrap();
    let Some(d) = g.as_mut().filter(|d| d.active) else { return };
    let now = Instant::now();
    // Files on their way need no input here: they can be dropped and copied even behind a UAC prompt.
    if !d.carry && !matches!(m, Ctl::Carry { .. }) && now - d.checked > Duration::from_millis(300) {
        d.checked = now;
        match desktop_refusal() {
            None => d.refused = 0,
            Some(e) => {
                d.refused += 1;
                // Access denied is what the secure desktop answers; anything else needs more proof.
                if d.refused >= if e == ERROR_ACCESS_DENIED { 3 } else { 8 } {
                    log(format!("this PC takes no input (code {e}): UAC prompt or lock screen"));
                    let_go(d);
                    send(Ctl::Leave { at: 32768, blocked: true, carry: vec![] });
                    return;
                }
            }
        }
    }
    match m {
        Ctl::Move { dx, dy } => {
            if now - d.last > Duration::from_millis(150) {
                d.pos = cursor(); // someone may have moved the mouse here meanwhile
            }
            d.last = now;
            let mons = mons();
            let want = (d.pos.0.saturating_add(dx), d.pos.1.saturating_add(dy));
            if d.buttons == 0 && !PINNED.load(SeqCst) {
                if let Some(at) = edge::passes(&mons, want, side()) {
                    let_go(d);
                    send(Ctl::Leave { at, blocked: false, carry: vec![] });
                    return;
                }
            }
            if d.buttons == 1 && !d.examined && !PINNED.load(SeqCst) {
                if let Some(at) = edge::passes(&mons, want, side()) {
                    d.examined = true;
                    drag_back(at, edge::clamp(&mons, want), d.down_at);
                }
            }
            d.pos = edge::clamp(&mons, want);
            move_to(&mons, d.pos);
            if d.carry {
                drag::label_at(Some(d.pos));
            }
            #[cfg(feature = "testhooks")]
            let _ = std::fs::write(crate::config::dir().join("cursor.txt"), format!("{:?}", cursor()));
        }
        Ctl::Button { button: b, down } if b < 5 => {
            if b == 0 && down {
                (d.down_at, d.examined) = (d.pos, false);
            }
            if down { d.buttons |= 1 << b } else { d.buttons &= !(1 << b) }
            button(b, down);
        }
        Ctl::Carry { count } => {
            d.carry = true;
            drag::label(count);
            drag::label_at(Some(d.pos));
        }
        Ctl::Drop { paths } => {
            d.carry = false;
            drag::label_at(None);
            agent::drop_here(paths, d.pos);
        }
        Ctl::Wheel { delta, horizontal } => mouse(0, 0, delta, if horizontal { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL }),
        Ctl::Key { vk, scan, ext, up } => {
            let k = (vk, scan, ext);
            d.keys.retain(|x| *x != k);
            if !up && vk != VK_PACKET {
                d.keys.push(k);
            }
            key(vk, scan, ext, up);
        }
        _ => {}
    }
}
