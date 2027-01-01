//! Puts windows into zones: Shift + drag, programs that return to their zone, neighbours that resize together.
//!
//! One thread waits for Windows to say that a window starts or stops moving; between those moments it sleeps.
use super::util::*;
use crate::edge::{Pt, Rect};
use crate::zones::{self, inside, Arrangement, Edge, Homes, Part, Saved, Setup};
use std::collections::{HashMap, HashSet};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Accessibility::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const M_EVENT: u32 = WM_APP + 1;
const M_SETUP: u32 = WM_APP + 2;
const FRAME_BOUNDS: u32 = 9; // DWMWA_EXTENDED_FRAME_BOUNDS
const CLOAKED: u32 = 14; // DWMWA_CLOAKED
static THREAD: AtomicU32 = AtomicU32::new(0);

// ---- screens and windows ----

#[derive(Clone, Debug)]
pub struct Screen {
    /// Stays the same when screens are unplugged and come back.
    pub key: String,
    pub full: Rect,
    /// Without the taskbar.
    pub work: Rect,
}
fn to_rect(r: &RECT) -> Rect {
    Rect { l: r.left, t: r.top, r: r.right, b: r.bottom }
}
pub fn screens() -> Vec<Screen> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> i32 {
        (*(l as *mut Vec<HMONITOR>)).push(m);
        1
    }
    let mut ms: Vec<HMONITOR> = vec![];
    let mut out: Vec<Screen> = vec![];
    unsafe {
        EnumDisplayMonitors(null_mut(), null(), Some(each), &mut ms as *mut _ as isize);
        for m in ms {
            let mut i: MONITORINFOEXW = std::mem::zeroed();
            i.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(m, &mut i as *mut _ as _) == 0 {
                continue;
            }
            let mut d: DISPLAY_DEVICEW = std::mem::zeroed();
            d.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            let mut key = String::new();
            if EnumDisplayDevicesW(i.szDevice.as_ptr(), 0, &mut d, 1) != 0 {
                key = from_wide(&d.DeviceID);
            }
            if key.is_empty() {
                key = from_wide(&i.szDevice);
            }
            while out.iter().any(|s| s.key == key) {
                key.push('+');
            }
            out.push(Screen { key, full: to_rect(&i.monitorInfo.rcMonitor), work: to_rect(&i.monitorInfo.rcWork) });
        }
    }
    out.sort_by_key(|s| (s.full.l, s.full.t));
    out
}
fn screen_at(v: &[Screen], p: Pt) -> Option<&Screen> {
    v.iter().find(|s| inside(s.full, p))
}

fn outer(h: HWND) -> Rect {
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(h, &mut r);
        to_rect(&r)
    }
}
/// What one sees of a window; Windows adds invisible borders around it.
fn frame(h: HWND) -> Rect {
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        if DwmGetWindowAttribute(h, FRAME_BOUNDS, &mut r as *mut _ as _, std::mem::size_of::<RECT>() as u32) == 0 && r.right > r.left {
            to_rect(&r)
        } else {
            outer(h)
        }
    }
}
fn near(a: Rect, b: Rect, by: i32) -> bool {
    [a.l - b.l, a.t - b.t, a.r - b.r, a.b - b.b].iter().all(|d| d.abs() <= by)
}
fn middle(r: Rect) -> Pt {
    ((r.l + r.r) / 2, (r.t + r.b) / 2)
}
fn class_of(h: HWND) -> String {
    let mut b = [0u16; 128];
    unsafe { GetClassNameW(h, b.as_mut_ptr(), 128) };
    from_wide(&b)
}
fn style(h: HWND) -> u32 {
    unsafe { GetWindowLongW(h, GWL_STYLE) as u32 }
}
/// A program's main window: on screen, resizable, nobody's dialog.
fn ordinary(h: HWND) -> bool {
    unsafe {
        if IsWindowVisible(h) == 0 || !GetWindow(h, GW_OWNER).is_null() || style(h) & WS_THICKFRAME == 0 || style(h) & WS_CHILD != 0 {
            return false;
        }
        if GetWindowLongW(h, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 {
            return false;
        }
        let mut hidden = 0u32;
        DwmGetWindowAttribute(h, CLOAKED, &mut hidden as *mut _ as _, 4);
        hidden == 0 && !matches!(class_of(h).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd")
    }
}
fn program(h: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(h, &mut pid);
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return None;
        }
        let (mut b, mut n) = ([0u16; 1024], 1024u32);
        let ok = QueryFullProcessImageNameW(p, 0, b.as_mut_ptr(), &mut n);
        CloseHandle(p);
        if ok == 0 {
            return None;
        }
        let mut s = from_wide(&b).to_lowercase();
        if s.ends_with("\\applicationframehost.exe") {
            // All Store apps share this program; their titles tell them apart.
            s = format!("{s}|{}", text_of(h));
        }
        Some(s)
    }
}
fn windows() -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> i32 {
        (*(l as *mut Vec<HWND>)).push(h);
        1
    }
    let mut v: Vec<HWND> = vec![];
    unsafe { EnumWindows(Some(each), &mut v as *mut _ as isize) };
    v.retain(|h| ordinary(*h));
    v
}

/// Moves a window so that what one sees of it fills `to`.
fn place(h: HWND, to: Rect) {
    unsafe {
        if IsWindow(h) == 0 || IsHungAppWindow(h) != 0 {
            return;
        }
        if IsIconic(h) != 0 || IsZoomed(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
        let fixed = if style(h) & WS_THICKFRAME == 0 { SWP_NOSIZE } else { 0 };
        // Crossing to a screen with another scale changes the borders: look again after the first try.
        for _ in 0..3 {
            let (o, f) = (outer(h), frame(h));
            if near(f, to, 0) {
                return;
            }
            let (l, t) = (to.l - (f.l - o.l), to.t - (f.t - o.t));
            SetWindowPos(h, null_mut(), l, t, to.r + (o.r - f.r) - l, to.b + (o.b - f.b) - t,
                SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | fixed);
        }
    }
}

// ---- the picture of the zones while dragging ----

struct Picture {
    zones: Vec<(u32, Rect)>,
    hot: Option<u32>,
}
static PICTURES: Mutex<Option<HashMap<isize, Picture>>> = Mutex::new(None);
const CLEAR: u32 = 0x00FF00FF;

unsafe extern "system" fn picture_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_ERASEBKGND {
        return 1;
    }
    if m != WM_PAINT {
        return DefWindowProcW(h, m, w, l);
    }
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let screen = BeginPaint(h, &mut ps);
    let mut all: RECT = std::mem::zeroed();
    GetClientRect(h, &mut all);
    let dc = CreateCompatibleDC(screen);
    let bmp = CreateCompatibleBitmap(screen, all.right, all.bottom);
    let before = SelectObject(dc, bmp as _);
    let fill = |c: u32, f: &dyn Fn()| {
        let b = CreateSolidBrush(c);
        let old = SelectObject(dc, b as _);
        f();
        SelectObject(dc, old);
        DeleteObject(b as _);
    };
    fill(CLEAR, &|| {
        PatBlt(dc, 0, 0, all.right, all.bottom, PATCOPY);
    });
    if let Some(p) = PICTURES.lock().unwrap().as_ref().and_then(|m| m.get(&(h as isize))) {
        let font = CreateFontW(-px(44), 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 3, 0, wide("Segoe UI").as_ptr());
        let (old_font, pen) = (SelectObject(dc, font as _), CreatePen(PS_SOLID, px(2), 0x00AEBD35));
        let old_pen = SelectObject(dc, pen as _);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x00FFFFFF);
        for (i, (id, r)) in p.zones.iter().enumerate() {
            fill(if p.hot == Some(*id) { 0x00A09A1E } else { 0x003B3A24 }, &|| {
                RoundRect(dc, r.l, r.t, r.r, r.b, px(16), px(16));
            });
            let mut t = RECT { left: r.l, top: r.t, right: r.r, bottom: r.b };
            DrawTextW(dc, wide((i + 1).to_string()).as_ptr(), -1, &mut t, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        SelectObject(dc, old_font);
        SelectObject(dc, old_pen);
        DeleteObject(font as _);
        DeleteObject(pen as _);
    }
    BitBlt(screen, 0, 0, all.right, all.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, before);
    DeleteObject(bmp as _);
    DeleteDC(dc);
    EndPaint(h, &ps);
    0
}

// ---- the thread ----

struct Moving {
    h: HWND,
    start: Rect,
}
struct Work {
    setup: Setup,
    homes: Homes,
    /// Windows that were already there when we looked last.
    seen: HashSet<isize>,
    /// Windows in a zone.
    placed: HashMap<isize, (String, u32)>,
    moving: Option<Moving>,
    shown: Vec<(Screen, HWND)>,
    target: Option<(String, u32)>,
    /// Windows to look at again in a moment; `true`: new ones.
    later: Vec<(Instant, HWND, bool)>,
}

impl Work {
    fn zone(&self, on: &[Screen], key: &str, id: u32) -> Option<Rect> {
        let s = on.iter().find(|s| s.key == key)?;
        Some(self.setup.layout(key, s.work).zone(id)?.pixels(s.work, self.setup.gap))
    }
    /// Finds windows that already fill a zone, for instance after a restart.
    fn adopt(&mut self, on: &[Screen]) {
        for h in windows() {
            if self.placed.contains_key(&(h as isize)) || unsafe { IsZoomed(h) != 0 || IsIconic(h) != 0 } {
                continue;
            }
            let f = frame(h);
            let Some(s) = screen_at(on, middle(f)) else { continue };
            let found = self.setup.layout(&s.key, s.work).zones().into_iter().find(|z| near(z.1.pixels(s.work, self.setup.gap), f, 2));
            if let Some((id, _)) = found {
                self.placed.insert(h as isize, (s.key.clone(), id));
            }
        }
    }
    fn put(&mut self, h: HWND, key: String, id: u32) {
        let on = screens();
        let Some(r) = self.zone(&on, &key, id) else { return };
        place(h, r);
        self.placed.insert(h as isize, (key, id));
    }
    /// Brings every window in a zone to where the zone is now.
    fn settle(&mut self, only: Option<&str>) {
        let on = screens();
        self.placed.retain(|h, _| unsafe { IsWindow(*h as _) != 0 });
        for (h, (key, id)) in &self.placed {
            if only.is_some_and(|k| k != key) || unsafe { IsIconic(*h as _) != 0 || IsZoomed(*h as _) != 0 } {
                continue;
            }
            if let Some(r) = self.zone(&on, key, *id) {
                place(*h as _, r);
            }
        }
    }
    fn new_setup(&mut self) {
        let on = screens();
        // Windows that left their zone on their own are not pulled back.
        let gone: Vec<isize> = self.placed.iter().filter(|(h, (key, id))| {
            let h = **h as HWND;
            let (alive, normal) = unsafe { (IsWindow(h) != 0, IsIconic(h) == 0 && IsZoomed(h) == 0) };
            !alive || normal && self.zone(&on, key, *id).is_none_or(|r| !near(r, frame(h), 12))
        }).map(|(h, _)| *h).collect();
        for h in gone {
            self.placed.remove(&h);
        }
        self.setup = Setup::load();
        if self.setup.on {
            self.adopt(&on);
            self.settle(None);
        }
    }

    fn start(&mut self, h: HWND) {
        if !self.setup.on || h.is_null() || unsafe { GetAncestor(h, GA_ROOT) } != h {
            return;
        }
        self.moving = Some(Moving { h, start: frame(h) });
        unsafe { SetTimer(null_mut(), 0, 15, None) };
    }
    /// Follows the cursor: shows the zones while Shift is down.
    fn follow(&mut self) {
        let Some(m) = &self.moving else { return };
        if unsafe { IsWindow(m.h) } == 0 {
            self.moving = None;
            self.hide();
            return;
        }
        let f = frame(m.h);
        let resizing = (f.r - f.l, f.b - f.t) != (m.start.r - m.start.l, m.start.b - m.start.t)
            // A maximized or snapped window shrinks when it is pulled away; then its corner moves with the cursor.
            && [f.l == m.start.l, f.r == m.start.r].contains(&true) && [f.t == m.start.t, f.b == m.start.b].contains(&true);
        let shift = unsafe { GetAsyncKeyState(VK_SHIFT as i32) } < 0;
        if !shift || resizing {
            self.hide();
            return;
        }
        let h = m.h;
        if self.shown.is_empty() {
            self.show(h);
        }
        let mut p = POINT { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut p) };
        let at = (p.x, p.y);
        self.target = None;
        for (s, win) in &self.shown {
            let hot = inside(s.full, at).then(|| {
                let w = s.work;
                let x = (at.0 - w.l) as f32 / (w.r - w.l).max(1) as f32;
                let y = (at.1 - w.t) as f32 / (w.b - w.t).max(1) as f32;
                self.setup.layout(&s.key, w).hit(x, y)
            }).flatten();
            if let Some(id) = hot {
                self.target = Some((s.key.clone(), id));
            }
            let mut g = PICTURES.lock().unwrap();
            if let Some(pic) = g.as_mut().and_then(|g| g.get_mut(&(*win as isize))) {
                if pic.hot != hot {
                    pic.hot = hot;
                    unsafe {
                        InvalidateRect(*win, null(), 0);
                        SetWindowPos(*win, h, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); // it may have been raised since
                    }
                }
            }
        }
    }
    fn show(&mut self, under: HWND) {
        for s in screens() {
            let w = s.work;
            let zones = self.setup.layout(&s.key, w).zones().into_iter()
                .map(|(id, p)| (id, p.pixels(Rect { l: 0, t: 0, r: w.r - w.l, b: w.b - w.t }, self.setup.gap.max(6)))).collect();
            unsafe {
                let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                let win = CreateWindowExW(ex, wide("EdgeHopZones").as_ptr(), null(), WS_POPUP, w.l, w.t, w.r - w.l, w.b - w.t, null_mut(), null_mut(), hinst(), null());
                if win.is_null() {
                    continue;
                }
                SetLayeredWindowAttributes(win, CLEAR, 165, LWA_COLORKEY | LWA_ALPHA);
                PICTURES.lock().unwrap().get_or_insert_default().insert(win as isize, Picture { zones, hot: None });
                // Right below the window being dragged, above all others.
                SetWindowPos(win, under, w.l, w.t, w.r - w.l, w.b - w.t, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                self.shown.push((s, win));
            }
        }
    }
    fn hide(&mut self) {
        self.target = None;
        for (_, win) in self.shown.drain(..) {
            unsafe { DestroyWindow(win) };
        }
        *PICTURES.lock().unwrap() = None;
    }
    fn stop(&mut self, h: HWND) {
        self.follow();
        let target = self.target.take();
        self.hide();
        let Some(m) = self.moving.take().filter(|m| m.h == h) else { return };
        if unsafe { GetAsyncKeyState(VK_ESCAPE as i32) } < 0 {
            return;
        }
        if let Some((key, id)) = target {
            self.put(h, key.clone(), id);
            // Windows may have its own idea when a window is let go at the edge of the screen.
            self.later.push((Instant::now() + Duration::from_millis(150), h, false));
            if let Some(p) = program(h).filter(|_| ordinary(h)) {
                let new = (key, id);
                if self.homes.get(&p) != Some(&new) {
                    self.homes.insert(p, new);
                    self.save_homes();
                }
            }
            return;
        }
        let Some((key, id)) = self.placed.get(&(h as isize)).cloned() else { return };
        let f = frame(h);
        if near(f, m.start, 1) {
            return;
        }
        let same_size = (f.r - f.l, f.b - f.t) == (m.start.r - m.start.l, m.start.b - m.start.t);
        if same_size || unsafe { IsZoomed(h) } != 0 || !self.setup.together {
            self.placed.remove(&(h as isize));
            if same_size && program(h).is_some_and(|p| self.homes.remove(&p).is_some()) {
                self.save_homes(); // taken out by hand: it need not go back next time
            }
            return;
        }
        // Resized: move the lines the window was pulled by.
        let Some(s) = screens().into_iter().find(|s| s.key == key) else { return };
        let mut layout = self.setup.layout(&key, s.work);
        let (now, half) = (Part::of(f, s.work), self.setup.gap as f32 / 2.0);
        let (x, y) = (half / (s.work.r - s.work.l).max(1) as f32, half / (s.work.b - s.work.t).max(1) as f32);
        for (edge, moved, to) in [(Edge::Left, f.l - m.start.l, now.l - x), (Edge::Right, f.r - m.start.r, now.r + x),
            (Edge::Top, f.t - m.start.t, now.t - y), (Edge::Bottom, f.b - m.start.b, now.b + y)] {
            if moved.abs() > 2 {
                if let Some(path) = layout.divider_at(id, edge) {
                    layout.move_divider(&path, to);
                }
            }
        }
        // The window may have changed the file meanwhile; only this screen is ours.
        self.setup = Setup::load();
        self.setup.screens.insert(key.clone(), layout);
        if let Err(e) = self.setup.save() {
            log(format!("window layout: {e}"));
        }
        self.settle(Some(&key));
    }
    fn save_homes(&self) {
        if let Err(e) = zones::save_homes(&self.homes) {
            log(format!("window layout: {e}"));
        }
    }
    fn front(&mut self, h: HWND) {
        if h.is_null() || !self.seen.insert(h as isize) {
            return;
        }
        if self.seen.len() > 600 {
            self.seen.retain(|h| unsafe { IsWindow(*h as _) != 0 });
        }
        if self.setup.on && self.setup.remember {
            self.later.push((Instant::now() + Duration::from_millis(200), h, true));
        }
    }
    fn look_again(&mut self) {
        let now = Instant::now();
        let (due, rest): (Vec<_>, Vec<_>) = self.later.drain(..).partition(|l| l.0 <= now);
        self.later = rest;
        for (_, h, new) in due {
            if !new {
                if let Some((key, id)) = self.placed.get(&(h as isize)).cloned() {
                    self.put(h, key, id);
                }
            } else if ordinary(h) && unsafe { IsZoomed(h) == 0 && IsIconic(h) == 0 } && !self.placed.contains_key(&(h as isize)) {
                if let Some((key, id)) = program(h).and_then(|p| self.homes.get(&p).cloned()) {
                    self.put(h, key, id);
                }
            }
        }
    }
}

unsafe extern "system" fn event(_: HWINEVENTHOOK, e: u32, h: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object == 0 {
        // Handled from the loop: moving windows lets other events in, and one thing at a time is easier.
        PostThreadMessageW(GetCurrentThreadId(), M_EVENT, e as usize, h as isize);
    }
}

pub fn start() {
    spawn(|| unsafe {
        let mut m: MSG = std::mem::zeroed();
        PeekMessageW(&mut m, null_mut(), 0, 0, PM_NOREMOVE); // creates the queue
        THREAD.store(GetCurrentThreadId(), SeqCst);
        class("EdgeHopZones", Some(picture_proc));
        for e in [EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_FOREGROUND] {
            SetWinEventHook(e, e, null_mut(), Some(event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }
        let mut w = Work { setup: Setup::load(), homes: zones::homes(), seen: windows().into_iter().map(|h| h as isize).collect(),
            placed: HashMap::new(), moving: None, shown: vec![], target: None, later: vec![] };
        if w.setup.on {
            w.adopt(&screens());
        }
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            match m.message {
                M_EVENT if m.hwnd.is_null() => match m.wParam as u32 {
                    EVENT_SYSTEM_MOVESIZESTART => w.start(m.lParam as _),
                    EVENT_SYSTEM_MOVESIZEEND => w.stop(m.lParam as _),
                    _ => w.front(m.lParam as _),
                },
                M_SETUP if m.hwnd.is_null() => w.new_setup(),
                WM_TIMER if m.hwnd.is_null() => {
                    w.follow();
                    w.look_again();
                    if w.moving.is_none() && w.later.is_empty() {
                        KillTimer(null_mut(), m.wParam);
                    }
                }
                _ => {
                    DispatchMessageW(&m);
                }
            }
            if !w.later.is_empty() && m.message == M_EVENT {
                SetTimer(null_mut(), 0, 50, None);
            }
        }
    });
}
/// The layout file has changed.
pub fn reload() {
    unsafe { PostThreadMessageW(THREAD.load(SeqCst), M_SETUP, 0, 0) };
}

// ---- saved arrangements ----

pub fn capture(name: &str) -> Arrangement {
    let on = screens();
    let mut v = vec![];
    for h in windows() {
        let class = class_of(h);
        if unsafe { IsIconic(h) } != 0 || class == "EdgeHopApp" {
            continue;
        }
        let f = frame(h);
        let (Some(s), Some(program)) = (screen_at(&on, middle(f)), program(h)) else { continue };
        v.push(Saved { program, class, title: text_of(h), screen: s.key.clone(), part: Part::of(f, s.work), maximized: unsafe { IsZoomed(h) } != 0 });
    }
    Arrangement { name: name.into(), windows: v }
}
/// Puts the open windows back; returns how many, and the programs that are not open.
pub fn restore(a: &Arrangement) -> (usize, Vec<String>) {
    let on = screens();
    let open: Vec<(HWND, (String, String, String))> = windows().into_iter()
        .filter_map(|h| Some((h, (program(h)?, class_of(h), text_of(h))))).collect();
    let keys: Vec<_> = open.iter().map(|o| o.1.clone()).collect();
    let (mut done, mut missing) = (0, vec![]);
    for (s, found) in a.windows.iter().zip(zones::pair(&a.windows, &keys)) {
        let Some(i) = found else {
            let name = s.program.split('|').next_back().and_then(|p| p.rsplit('\\').next()).unwrap_or_default().trim_end_matches(".exe").to_string();
            if !missing.contains(&name) {
                missing.push(name);
            }
            continue;
        };
        let Some(screen) = on.iter().find(|x| x.key == s.screen).or(on.first()) else { continue };
        let h = open[i].0;
        if s.maximized {
            if unsafe { IsZoomed(h) == 0 } || screen_at(&on, middle(frame(h))).is_none_or(|x| x.key != screen.key) {
                place(h, Part { l: 0.1, t: 0.1, r: 0.9, b: 0.9 }.pixels(screen.work, 0));
                unsafe { ShowWindow(h, SW_SHOWMAXIMIZED) };
            }
        } else {
            place(h, s.part.pixels(screen.work, 0));
        }
        done += 1;
    }
    (done, missing)
}
pub fn count(n: usize) -> String {
    if n == 1 { "1 window".into() } else { format!("{n} windows") }
}
/// For messages: what became of a restored arrangement.
pub fn report(a: &Arrangement) -> String {
    let (n, missing) = restore(a);
    let mut s = format!("{}: {} back in place.", a.name, count(n));
    if !missing.is_empty() {
        s += &format!(" Not open: {}.", missing.join(", "));
    }
    s
}
