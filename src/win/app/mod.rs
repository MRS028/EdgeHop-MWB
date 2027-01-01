//! The EdgeHop window: a side bar and one page per feature.
//!
//! To add a feature: write a type implementing `Page` in its own file and add it to `pages()`.
//! It then has its place in the side bar; give it a card in `home.rs` if it should be on the home page.
mod files;
mod home;
mod search;
mod settings;
pub mod ui;

use super::{agent, install, update, util::*};
use crate::config::Config;
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};
use std::time::{Duration, Instant};
use ui::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Ole::OleInitialize;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "EdgeHopApp";
const M_WAKE: u32 = WM_APP + 1;
const M_GOTO: u32 = WM_APP + 2;
const M_UPDATED: u32 = WM_APP + 3;
const WM_MOUSELEAVE: u32 = 0x02A3;
static WIN: AtomicIsize = AtomicIsize::new(0);

/// Redraws the window; for worker threads that have news.
pub fn wake() {
    unsafe { PostMessageW(WIN.load(SeqCst) as _, M_WAKE, 0, 0) };
}

/// Waits until no EdgeHop window is open any more.
pub fn wait_closed() {
    for _ in 0..50 {
        if unsafe { FindWindowW(wide(CLASS).as_ptr(), null()).is_null() } {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub trait Page {
    /// Name used on the command line and by `Shared::goto`.
    fn id(&self) -> &'static str;
    fn title(&self) -> &'static str;
    fn icon(&self) -> &'static str;
    fn draw(&mut self, ui: &mut Ui, sh: &mut Shared, area: Rect);
    /// The page was just opened.
    fn enter(&mut self, _ui: &mut Ui, _sh: &mut Shared) {}
    /// Files were dropped on the window.
    fn dropped(&mut self, _sh: &mut Shared, _files: Vec<String>) {}
    /// Something is running that should not be cut off by closing the window.
    fn busy(&self) -> bool {
        false
    }
}
fn pages() -> Vec<Box<dyn Page>> {
    vec![Box::new(home::Home), Box::<search::Search>::default(), Box::<files::Files>::default(), Box::<settings::Settings>::default()]
}

/// What all pages share.
pub struct Shared {
    pub cfg: Config,
    /// Is there a pairing code at all?
    pub paired: bool,
    /// Is this very program the installed one?
    pub installed: bool,
    pub user: String,
    pub agent: bool,
    pub linked: bool,
    pub pinned: bool,
    pub peer: String,
    pub goto: Option<&'static str>,
    toast: Option<(String, Instant)>,
}
impl Shared {
    pub fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }
    pub fn reload(&mut self) {
        if let Ok(c) = Config::load() {
            self.cfg = c;
        }
        self.paired = self.cfg.psk().is_ok();
        self.poll();
    }
    /// The agent may have mirrored a new layout meanwhile; settings not saved yet are kept.
    pub fn reload_if_saved(&mut self) {
        if self.paired && Config::load().is_ok() {
            self.reload();
        }
    }
    /// Asks the agent how things are; true if something changed.
    fn poll(&mut self) -> bool {
        let s = agent::status_bits();
        let new = (s.is_some(), s.unwrap_or(0) & 1 != 0, s.unwrap_or(0) & 2 != 0, agent::peer_name());
        let old = (self.agent, self.linked, self.pinned, std::mem::take(&mut self.peer));
        let changed = new != old;
        (self.agent, self.linked, self.pinned, self.peer) = new;
        changed
    }
}

struct App {
    ui: Ui,
    sh: Shared,
    pages: Vec<Box<dyn Page>>,
    cur: usize,
    entering: bool,
}
thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });
fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

impl App {
    fn go(&mut self, id: &str) {
        if let Some(i) = self.pages.iter().position(|p| p.id() == id) {
            self.cur = i;
            self.entering = true;
        }
    }
    fn frame(&mut self) {
        if self.ui.begin().is_err() {
            return;
        }
        let ui = &mut self.ui;
        let t = ui.t;
        if ui.ev.ctrl && (0x31..0x31 + self.pages.len() as u16).contains(&ui.ev.key) {
            self.cur = (ui.ev.key - 0x31) as usize;
            self.entering = true;
        }
        // side bar
        const SIDE: f32 = 196.0;
        ui.fill(rect(0.0, 0.0, SIDE, ui.h), 0.0, t.side);
        brand(ui, 20.0, 20.0);
        ui.text(rect(58.0, 20.0, 130.0, 28.0), "EdgeHop", 17.0, true, t.text, Align::Left);
        let mut to = None;
        for (i, p) in self.pages.iter().enumerate() {
            let r = rect(10.0, 70.0 + i as f32 * 42.0, SIDE - 20.0, 38.0);
            let on = i == self.cur;
            if on || ui.over(r) {
                ui.fill(r, 8.0, if on { t.select } else { t.hover });
            }
            ui.icon(p.icon(), r.x + 12.0, r.y + 9.0, 20.0, if on { t.accent } else { t.muted });
            ui.text(rect(r.x + 42.0, r.y, r.w - 46.0, r.h), p.title(), 14.0, on, t.text, Align::Left);
            ui.hand |= ui.over(r);
            if ui.clicked(r) && !on {
                to = Some(i);
            }
        }
        if update_button(ui, rect(10.0, ui.h - 90.0, SIDE - 20.0, 34.0)) {
            if self.pages.iter().any(|p| p.busy()) {
                self.sh.say("Something is still running. Update when it is finished.");
            } else {
                update::start(self.sh.user.clone(), wake, |r| post(WIN.load(SeqCst), M_UPDATED, r));
            }
        }
        let y = ui.h - 44.0;
        ui.dot((24.0, y + 15.0), 4.5, if self.sh.linked { t.accent } else { t.muted });
        let state = if self.sh.linked { self.sh.peer.clone() } else if self.sh.agent { "Not connected".into() } else { "Not running".into() };
        ui.text(rect(36.0, y, SIDE - 46.0, 30.0), &state, 12.5, false, t.muted, Align::Left);
        if let Some(i) = to {
            self.cur = i;
            self.entering = true;
        }
        // page
        let mut area = rect(SIDE + 28.0, 24.0, ui.w - SIDE - 56.0, ui.h - 44.0);
        if !self.sh.installed && self.pages[self.cur].id() != "settings" {
            let r = rect(area.x, area.y, area.w, 46.0);
            ui.fill(r, 10.0, t.select);
            ui.text(rect(r.x + 16.0, r.y, r.w - 180.0, r.h), concat!("Version ", env!("CARGO_PKG_VERSION"), " is not installed on this PC yet."), 13.5, true, t.text, Align::Left);
            if ui.button(rect(r.x + r.w - 140.0, r.y + 7.0, 130.0, 32.0), "Set it up", true, true) {
                self.sh.goto = Some("settings");
            }
            area = rect(area.x, area.y + 60.0, area.w, area.h - 60.0);
        }
        if std::mem::take(&mut self.entering) {
            self.pages[self.cur].enter(ui, &mut self.sh);
            ui.redraw(); // text boxes made in this frame can take the focus in the next
        }
        self.pages[self.cur].draw(ui, &mut self.sh, area);
        // short messages
        if let Some((s, since)) = &self.sh.toast {
            if since.elapsed() < Duration::from_secs(5) {
                let s = s.clone();
                let w = (ui.width(&s, 13.0, false) + 36.0).min(area.w);
                let r = rect(area.x + (area.w - w) / 2.0, ui.h - 58.0, w, 38.0);
                ui.fill(r, 19.0, t.text);
                ui.text(r.inset(16.0, 0.0), &s, 13.0, false, t.bg, Align::Center);
            } else {
                self.sh.toast = None;
            }
        }
        ui.end();
        if let Some(id) = self.sh.goto.take() {
            self.go(id);
            self.ui.redraw();
        }
    }
}

/// Comes alive as soon as GitHub has a newer release; true when it was clicked.
fn update_button(ui: &mut Ui, r: Rect) -> bool {
    use update::Step;
    let t = ui.t;
    let s = update::state();
    let online = s.online == Some(true);
    let ready = online && s.release.is_some() && s.step == Step::Idle;
    let label = match (s.step, &s.release, s.online) {
        (Step::Loading(p), ..) => format!("Downloading {p}%"),
        (Step::Installing, ..) => "Installing...".into(),
        (_, Some(n), _) => format!("Update to {}", n.version),
        _ => "Update".into(),
    };
    let note = match (&s.release, s.online) {
        (_, None) => "looking for updates",
        (_, Some(false)) => "no internet",
        (Some(_), _) => "update ready",
        _ if s.unsure => "will check again",
        _ => "up to date",
    };
    ui.text(rect(r.x + 4.0, r.y - 24.0, r.w - 8.0, 20.0), &format!("{}, {note}", update::VERSION), 12.0, false, t.muted, Align::Left);
    let hit = ui.icon_button(r, Some(icons::DOWN), &label, ready, ready);
    if let Step::Loading(p) = s.step {
        ui.fill(rect(r.x, r.y + r.h - 3.0, r.w * p as f32 / 100.0, 3.0), 1.5, t.accent);
    }
    hit
}

/// The mark: two screens and the hop between them.
fn brand(ui: &mut Ui, x: f32, y: f32) {
    let t = ui.t;
    ui.fill(rect(x, y, 28.0, 28.0), 7.0, 0x125E59);
    ui.fill(rect(x + 4.0, y + 15.0, 8.0, 7.0), 1.5, 0xFFFFFF);
    ui.fill(rect(x + 16.0, y + 15.0, 8.0, 7.0), 1.5, 0xFFFFFF);
    ui.curve((x + 8.0, y + 12.0), (x + 14.0, y + 1.0), (x + 20.0, y + 12.0), 0xFFC43D, 2.2);
    let _ = t;
}
pub fn heading(ui: &mut Ui, a: Rect, title: &str, sub: &str) -> f32 {
    let t = ui.t;
    ui.text(rect(a.x, a.y, a.w, 30.0), title, 22.0, true, t.text, Align::Left);
    ui.text(rect(a.x, a.y + 30.0, a.w, 22.0), sub, 13.0, false, t.muted, Align::Left);
    a.y + 66.0
}
pub fn when(t: i64) -> String {
    use windows_sys::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    if t <= 0 {
        return String::new();
    }
    let v = (t as u64 + 11_644_473_600) * 10_000_000;
    unsafe {
        let (mut l, mut s): (FILETIME, SYSTEMTIME) = std::mem::zeroed();
        FileTimeToLocalFileTime(&FILETIME { dwLowDateTime: v as u32, dwHighDateTime: (v >> 32) as u32 }, &mut l);
        windows_sys::Win32::System::Time::FileTimeToSystemTime(&l, &mut s);
        format!("{:04}-{:02}-{:02}  {:02}:{:02}", s.wYear, s.wMonth, s.wDay, s.wHour, s.wMinute)
    }
}
/// Context menu at the cursor; returns the chosen position. Empty names are separators.
pub fn popup(h: HWND, items: &[&str]) -> Option<usize> {
    unsafe {
        let m = CreatePopupMenu();
        for (i, s) in items.iter().enumerate() {
            AppendMenuW(m, if s.is_empty() { MF_SEPARATOR } else { MF_STRING }, i + 1, wide(s).as_ptr());
        }
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, 0, h, null());
        DestroyMenu(m);
        (r as usize).checked_sub(1)
    }
}

fn paint_now(h: HWND) {
    unsafe {
        InvalidateRect(h, null(), 0);
        UpdateWindow(h);
    }
}
fn input(h: HWND, f: impl FnOnce(&mut Ui)) {
    if with(|a| {
        a.ui.ev.ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
        a.ui.ev.shift = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
        f(&mut a.ui)
    }).is_some() {
        paint_now(h);
    }
}

unsafe extern "system" fn proc_(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let xy = |ui: &Ui| ((l & 0xFFFF) as i16 as f32 / ui.scale, (l >> 16 & 0xFFFF) as i16 as f32 / ui.scale);
    match m {
        WM_PAINT => {
            ValidateRect(h, null());
            let after = with(|a| {
                a.frame();
                std::mem::take(&mut a.ui.after)
            });
            for f in after.into_iter().flatten() {
                f(h);
                InvalidateRect(h, null(), 0);
            }
        }
        WM_ERASEBKGND => return 1,
        WM_SIZE => {
            InvalidateRect(h, null(), 0);
        }
        WM_GETMINMAXINFO => {
            let k = GetDpiForWindow(h).max(96) as f32 / 96.0;
            (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: (820.0 * k) as i32, y: (560.0 * k) as i32 };
        }
        WM_DPICHANGED => {
            let r = &*(l as *const RECT);
            with(|a| {
                a.ui.scale = (w & 0xFFFF) as f32 / 96.0;
                a.ui.rebuild();
            });
            SetWindowPos(h, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WM_SETTINGCHANGE => {
            with(|a| {
                a.ui.follow_theme();
                a.ui.rebuild();
            });
        }
        WM_CTLCOLOREDIT => return edit_colours(w),
        WM_COMMAND => {
            InvalidateRect(h, null(), 0); // a text box changed or gained focus
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
            with(|a| {
                a.ui.mouse = xy(&a.ui);
            });
            InvalidateRect(h, null(), 0);
        }
        WM_MOUSELEAVE => {
            with(|a| a.ui.mouse = (-1.0, -1.0));
            InvalidateRect(h, null(), 0);
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            SetFocus(h);
            SetCapture(h);
            input(h, |ui| {
                ui.mouse = xy(ui);
                ui.press = ui.mouse;
                ui.holding = true;
                ui.ev.down = true;
                ui.ev.double = m == WM_LBUTTONDBLCLK;
            });
        }
        WM_LBUTTONUP => {
            input(h, |ui| {
                ui.mouse = xy(ui);
                ui.ev.up = true;
            });
            with(|a| a.ui.holding = false);
            ReleaseCapture();
        }
        WM_RBUTTONUP => input(h, |ui| {
            ui.mouse = xy(ui);
            ui.ev.right = true;
        }),
        WM_MOUSEWHEEL => input(h, |ui| ui.ev.wheel = (w >> 16) as i16 as f32 / 120.0),
        WM_KEYDOWN => input(h, |ui| ui.ev.key = w as u16),
        WM_SETCURSOR if (l & 0xFFFF) as u32 == HTCLIENT => {
            if w as HWND != h {
                return DefWindowProcW(h, m, w, l);
            }
            let hand = with(|a| a.ui.hand).unwrap_or(false);
            SetCursor(LoadCursorW(null_mut(), if hand { IDC_HAND } else { IDC_ARROW }));
            return 1;
        }
        WM_DROPFILES => {
            let v = super::clip::drop_paths(w as _);
            DragFinish(w as _);
            with(|a| {
                let App { pages, sh, cur, .. } = a;
                pages[*cur].dropped(sh, v);
            });
            InvalidateRect(h, null(), 0);
        }
        WM_TIMER => {
            let need = with(|a| a.sh.poll() || a.sh.toast.is_some() || a.pages[a.cur].busy()).unwrap_or(false);
            if need {
                InvalidateRect(h, null(), 0);
            }
        }
        M_WAKE => {
            InvalidateRect(h, null(), 0);
        }
        M_GOTO => {
            if let Some(id) = PAGE_IDS.get(w) {
                with(|a| a.go(id));
                InvalidateRect(h, null(), 0);
            }
        }
        // The downloaded version waits for this window to close, then takes over and opens its own.
        M_UPDATED => match unbox::<Result<(), String>>(l) {
            Ok(()) => {
                DestroyWindow(h);
            }
            Err(e) => {
                with(|a| a.sh.say(format!("The update did not work: {e}")));
                InvalidateRect(h, null(), 0);
            }
        },
        WM_CLOSE => {
            if update::state().step == update::Step::Installing {
                return 0; // it closes by itself in a moment
            }
            let busy = with(|a| a.pages.iter().any(|p| p.busy())).unwrap_or(false);
            if busy && message(h, "Something is still running. Stop it and close?", MB_YESNO | MB_ICONQUESTION) != IDYES {
                return 0;
            }
            DestroyWindow(h);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(h, m, w, l),
    }
    0
}

const PAGE_IDS: [&str; 4] = ["home", "search", "files", "settings"];

/// Opens the window, or brings the one that is already open to `page`.
pub fn run(page: &str, user: String) {
    unsafe {
        // Windows only lets the program that got the last input come to the front; an empty event counts.
        let i: INPUT = std::mem::zeroed();
        SendInput(1, &i, std::mem::size_of::<INPUT>() as i32);
        let old = FindWindowW(wide(CLASS).as_ptr(), null());
        if !old.is_null() && install::is_installed() {
            PostMessageW(old, M_GOTO, PAGE_IDS.iter().position(|p| *p == page).unwrap_or(0), 0);
            if IsIconic(old) != 0 {
                ShowWindow(old, SW_RESTORE);
            }
            SetForegroundWindow(old);
            return;
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(null());
        if !cfg!(feature = "testhooks") {
            if let Err(e) = install::secure_config_dir() {
                message(null_mut(), &format!("The settings folder could not be protected:\n\n{e}"), MB_ICONERROR);
                return;
            }
        }
        let n = wide(CLASS);
        let mut c: WNDCLASSW = std::mem::zeroed();
        c.style = CS_DBLCLKS;
        c.lpfnWndProc = Some(proc_);
        c.hInstance = hinst();
        c.lpszClassName = n.as_ptr();
        c.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        c.hIcon = LoadIconW(hinst(), 1 as _);
        RegisterClassW(&c);
        let k = GetDpiForSystem() as f32 / 96.0;
        let (w, hh) = ((1040.0 * k) as i32, (700.0 * k) as i32);
        let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - hh) / 2);
        let h = CreateWindowExW(0, n.as_ptr(), wide("EdgeHop").as_ptr(), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, x.max(0), y.max(0), w, hh,
            null_mut(), null_mut(), hinst(), null());
        WIN.store(h as isize, SeqCst);
        let ui = match Ui::new(h, GetDpiForWindow(h).max(96) as f32 / 96.0) {
            Ok(u) => u,
            Err(e) => {
                message(null_mut(), &format!("Windows could not start its graphics:\n\n{e}"), MB_ICONERROR);
                return;
            }
        };
        let cfg = Config::load().ok().or_else(install::adopt_old_settings).unwrap_or_default();
        let mut sh = Shared { paired: cfg.psk().is_ok(), cfg, installed: install::is_installed(), user, agent: false, linked: false, pinned: false,
            peer: String::new(), goto: None, toast: None };
        sh.poll();
        let page = if sh.paired { page } else { "settings" };
        let mut app = App { ui, sh, pages: pages(), cur: 0, entering: true };
        app.go(page);
        APP.with(|a| *a.borrow_mut() = Some(app));
        for m in [WM_DROPFILES, WM_COPYDATA, 0x0049] {
            ChangeWindowMessageFilterEx(h, m, MSGFLT_ALLOW, null_mut());
        }
        DragAcceptFiles(h, 1);
        SetTimer(h, 1, 700, None);
        ShowWindow(h, SW_SHOW);
        SetForegroundWindow(h);
        spawn(|| {
            update::clean();
            update::watch(wake);
        });
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            // Keys that steer the page also work while a text box has the focus.
            if m.message == WM_KEYDOWN && m.hwnd != h && IsChild(h, m.hwnd) != 0 {
                let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                let k = m.wParam as u16;
                if matches!(k, VK_RETURN | VK_ESCAPE | VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_F2 | VK_F5) || ctrl && (0x31..=0x39).contains(&k) {
                    SendMessageW(h, WM_KEYDOWN, m.wParam, m.lParam);
                    continue;
                }
            }
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    super::usn::release();
}
