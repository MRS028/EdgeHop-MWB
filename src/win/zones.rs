// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Puts windows into zones: Shift + drag, programs that return to their zone, neighbours that resize together.
//!
//! One thread waits for Windows to say that a window starts or stops moving; between those moments it sleeps.
use super::util::*;
use crate::edge::{Pt, Rect};
use crate::zones::{self, inside, Arrangement, Edge, Homes, Part, Place, Saved, Setup, PLACES};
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

/// The desktop is not there yet, or has been for less than three minutes.
fn just_signed_in() -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetShellWindow(), &mut pid);
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return GetShellWindow().is_null();
        }
        let mut t: [FILETIME; 4] = std::mem::zeroed();
        let [start, exit, kernel, user] = &mut t;
        let ok = GetProcessTimes(p, start, exit, kernel, user);
        CloseHandle(p);
        // 100 ns steps since 1601
        let start = ((t[0].dwHighDateTime as u64) << 32 | t[0].dwLowDateTime as u64) / 10_000_000;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) + 11_644_473_600;
        ok != 0 && now.saturating_sub(start) < 180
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
    /// Windows that were in front already.
    seen: HashSet<isize>,
    /// Ordinary windows that are not new any more.
    known: HashSet<isize>,
    /// Windows that were just put in place by their titles, which may still change.
    fresh: Vec<HWND>,
    /// Titles changed since the places were saved.
    stale: bool,
    saved: Instant,
    /// Windows in a zone.
    placed: HashMap<isize, (String, u32)>,
    moving: Option<Moving>,
    shown: Vec<(Screen, HWND)>,
    target: Option<(String, u32)>,
    later: Vec<(Instant, Later)>,
}
#[derive(Clone, Copy, PartialEq)]
enum Later {
    /// Is this window still where we put it?
    Check(HWND),
    /// Have new windows appeared?
    Arrive,
    /// Do the titles now say something else than when the windows opened?
    Titles,
}
fn shown(h: HWND) -> bool {
    unsafe { IsWindow(h) != 0 && IsWindowVisible(h) != 0 }
}
fn normal(h: HWND) -> bool {
    unsafe { IsZoomed(h) == 0 && IsIconic(h) == 0 }
}

impl Work {
    fn zone(&self, on: &[Screen], key: &str, id: u32) -> Option<Rect> {
        let s = on.iter().find(|s| s.key == key)?;
        Some(self.setup.layout(key, s.work).zone(id)?.pixels(s.work, self.setup.gap))
    }
    /// The zone that a window fills exactly.
    fn fills(&self, on: &[Screen], h: HWND) -> Option<(String, u32)> {
        let f = frame(h);
        let s = screen_at(on, middle(f))?;
        let z = self.setup.layout(&s.key, s.work).zones().into_iter().find(|z| near(z.1.pixels(s.work, self.setup.gap), f, 2))?;
        Some((s.key.clone(), z.0))
    }
    /// Finds windows that already fill a zone, for instance after a restart.
    fn adopt(&mut self, on: &[Screen]) {
        for h in windows() {
            if self.placed.contains_key(&(h as isize)) || !normal(h) {
                continue;
            }
            if let Some((key, id)) = self.fills(on, h) {
                self.placed.insert(h as isize, (key.clone(), id));
                self.remember(h, key, id);
            }
        }
    }
    /// This window belongs here from now on, also when its program is opened the next time.
    fn remember(&mut self, h: HWND, screen: String, zone: u32) {
        let Some(p) = program(h).filter(|_| ordinary(h)) else { return };
        let (class, title, window) = (class_of(h), text_of(h), h as isize);
        let places = self.homes.entry(p).or_default();
        let free = |p: &Place| p.window == 0 || p.window != window && !shown(p.window as _);
        let same = |p: &Place| p.screen == screen && p.zone == zone;
        let had = places.iter().position(|p| p.window == window);
        // A place left from last time is taken over rather than remembered twice.
        let i = match places.iter().position(|p| same(p) && (free(p) || p.window == window)) {
            Some(i) => {
                if let Some(old) = had.filter(|old| *old != i) {
                    places[old].window = 0;
                }
                i
            }
            None => had.unwrap_or_else(|| {
                if places.len() >= PLACES {
                    let i = places.iter().position(free).unwrap_or(0);
                    places.remove(i);
                }
                places.push(Place::default());
                places.len() - 1
            }),
        };
        let new = Place { screen, zone, class, title, window };
        if places[i] != new {
            places[i] = new;
            self.save_homes();
        }
    }
    /// Taken out by hand: it need not go back next time.
    fn forget(&mut self, h: HWND) {
        let n: usize = self.homes.values().map(Vec::len).sum();
        self.homes.values_mut().for_each(|v| v.retain(|p| p.window != h as isize));
        self.homes.retain(|_, v| !v.is_empty());
        if n != self.homes.values().map(Vec::len).sum::<usize>() {
            self.save_homes();
        }
    }
    /// Places of a program that exist on the screens we have and belong to none of its open windows (except `but`).
    fn free(&self, on: &[Screen], p: &str, but: &[isize]) -> Vec<usize> {
        let Some(v) = self.homes.get(p) else { return vec![] };
        (0..v.len()).filter(|i| {
            let p = &v[*i];
            (p.window == 0 || but.contains(&p.window) || !shown(p.window as _)) && self.zone(on, &p.screen, p.zone).is_some()
        }).collect()
    }
    /// Puts new windows where windows of their program were before.
    fn arrive(&mut self) {
        self.known.retain(|h| unsafe { IsWindow(*h as _) != 0 });
        // The list begins with the window in front, which is usually the last one opened.
        let mut new: Vec<HWND> = windows().into_iter().rev().filter(|h| !self.known.contains(&(*h as isize))).collect();
        self.known.extend(new.iter().map(|h| *h as isize));
        new.retain(|h| normal(*h) && !self.placed.contains_key(&(*h as isize)));
        if new.is_empty() || !self.setup.on || !self.setup.remember {
            return;
        }
        let on = screens();
        let mut by: HashMap<String, Vec<HWND>> = HashMap::new();
        for h in new {
            if let Some(p) = program(h).filter(|p| self.homes.contains_key(p)) {
                by.entry(p).or_default().push(h);
            }
        }
        for (p, mut list) in by {
            // Some programs open their windows where they were: those are right already.
            list.retain(|h| {
                let Some((key, id)) = self.fills(&on, *h) else { return true };
                let ours = self.free(&on, &p, &[]).into_iter().any(|i| self.homes[&p][i].zone == id && self.homes[&p][i].screen == key);
                if ours {
                    self.placed.insert(*h as isize, (key.clone(), id));
                    self.remember(*h, key, id);
                }
                !ours
            });
            self.share(&on, &p, &list);
        }
    }
    /// Gives windows of one program its free places; they may keep those they have.
    fn share(&mut self, on: &[Screen], p: &str, list: &[HWND]) {
        let ids: Vec<isize> = list.iter().map(|h| *h as isize).collect();
        let free = self.free(on, p, &ids);
        let Some(places) = self.homes.get_mut(p) else { return };
        let names = |i: &usize| (places[*i].class.clone(), places[*i].title.clone());
        let open: Vec<_> = list.iter().map(|h| (class_of(*h), text_of(*h))).collect();
        let (found, fit) = zones::choose(&free.iter().map(names).collect::<Vec<_>>(), &open);
        // Windows that have a place only change it for a better one.
        let now: Vec<usize> = ids.iter().filter_map(|h| places.iter().position(|p| p.window == *h)).collect();
        if now.len() == list.len() && !list.is_empty() {
            let each: usize = now.iter().zip(&open).map(|(i, o)| zones::choose(&[names(i)], std::slice::from_ref(o)).1).sum();
            if fit <= each {
                return;
            }
        }
        for p in places.iter_mut().filter(|p| ids.contains(&p.window)) {
            p.window = 0;
        }
        let mut go = vec![];
        for (h, i) in list.iter().zip(found) {
            if let Some(i) = i {
                let p = &mut places[free[i]];
                p.window = *h as isize;
                go.push((*h, p.screen.clone(), p.zone));
            }
        }
        for (h, key, id) in go {
            self.put(h, key, id);
            if !self.fresh.contains(&h) {
                self.fresh.push(h);
            }
            self.later.push((Instant::now() + Duration::from_millis(400), Later::Check(h)));
        }
    }
    /// A moment after opening, windows have their real titles: now we know better which is which.
    fn titles(&mut self) {
        let on = screens();
        let mut by: HashMap<String, Vec<HWND>> = HashMap::new();
        for h in std::mem::take(&mut self.fresh) {
            // Not those the user has moved meanwhile.
            let still = self.placed.get(&(h as isize)).and_then(|(k, id)| self.zone(&on, k, *id)).is_some_and(|r| normal(h) && near(r, frame(h), 12));
            if let Some(p) = program(h).filter(|_| still) {
                by.entry(p).or_default().push(h);
            }
        }
        for (p, list) in by {
            self.share(&on, &p, &list);
        }
        self.fresh.clear();
        self.note_titles();
    }
    fn note_titles(&mut self) {
        for p in self.homes.values_mut().flatten().filter(|p| p.window != 0 && shown(p.window as _)) {
            let t = text_of(p.window as _);
            if !t.is_empty() && t != p.title && !self.fresh.contains(&(p.window as _)) {
                p.title = t;
                self.stale = true;
            }
        }
        if self.stale && self.saved.elapsed() > Duration::from_secs(20) {
            self.save_homes();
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
            self.later.push((Instant::now() + Duration::from_millis(150), Later::Check(h)));
            self.fresh.retain(|f| *f != h);
            self.remember(h, key, id);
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
            if same_size {
                self.forget(h);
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
    fn save_homes(&mut self) {
        (self.stale, self.saved) = (false, Instant::now());
        if let Err(e) = zones::save_homes(&self.homes) {
            log(format!("window layout: {e}"));
        }
    }
    fn front(&mut self, h: HWND) {
        if h.is_null() || !self.setup.on {
            return;
        }
        self.note_titles();
        if !self.seen.insert(h as isize) {
            // Back from being minimized, or moved by something else: it may fill a zone we do not know of.
            if !self.placed.contains_key(&(h as isize)) && ordinary(h) && normal(h) {
                if let Some((key, id)) = self.fills(&screens(), h) {
                    self.placed.insert(h as isize, (key.clone(), id));
                    self.remember(h, key, id);
                }
            }
            return;
        }
        if self.seen.len() > 600 {
            self.seen.retain(|h| unsafe { IsWindow(*h as _) != 0 });
        }
        self.expect();
    }
    /// A program is opening: its windows come one by one, and not all of them come to the front.
    fn expect(&mut self) {
        let now = Instant::now();
        self.later.retain(|l| l.1 != Later::Titles);
        self.later.extend([200, 900, 2500].map(|ms| (now + Duration::from_millis(ms), Later::Arrive)));
        self.later.push((now + Duration::from_millis(2800), Later::Titles));
    }
    fn look_again(&mut self) {
        let now = Instant::now();
        let (due, rest): (Vec<_>, Vec<_>) = self.later.drain(..).partition(|l| l.0 <= now);
        self.later = rest;
        for (_, l) in due {
            match l {
                Later::Check(h) => {
                    // A program that maximizes its new window is left alone.
                    let leave = self.moving.is_some() || self.fresh.contains(&h) && !normal(h);
                    if let Some((key, id)) = self.placed.get(&(h as isize)).cloned().filter(|_| !leave) {
                        self.put(h, key, id);
                    }
                }
                Later::Arrive => self.arrive(),
                Later::Titles => self.titles(),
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
        // Right after signing in, windows that are already open were opened by Windows: they are new to us as well.
        let early = just_signed_in();
        let open: HashSet<isize> = if early { HashSet::new() } else { windows().into_iter().map(|h| h as isize).collect() };
        let mut w = Work { setup: Setup::load(), homes: zones::homes(), seen: open.clone(), known: open, fresh: vec![], stale: false, saved: Instant::now(),
            placed: HashMap::new(), moving: None, shown: vec![], target: None, later: vec![] };
        if w.setup.on {
            w.adopt(&screens());
            w.expect();
        }
        let (mut timer, mut rate) = (0, 0);
        loop {
            let want = if w.moving.is_some() { 15 } else if !w.later.is_empty() { 50 } else { 0 };
            if want != rate {
                if timer != 0 {
                    KillTimer(null_mut(), timer);
                }
                timer = if want != 0 { SetTimer(null_mut(), 0, want, None) } else { 0 };
                rate = want;
            }
            if GetMessageW(&mut m, null_mut(), 0, 0) <= 0 {
                return;
            }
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
                }
                _ => {
                    DispatchMessageW(&m);
                }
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
