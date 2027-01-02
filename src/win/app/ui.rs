// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Small drawing toolkit on Direct2D. Pages redraw completely on every event and ask in the same breath
//! whether something was clicked; there are no widget objects to keep in step.
use crate::win::util::*;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::SeqCst};
use windows::core::{w, Interface, HSTRING};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::Vector2;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{CreateFontW, CreateSolidBrush, DeleteObject, SetBkColor, SetTextColor};
use windows_sys::Win32::UI::Controls::EM_SETCUEBANNER;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}
impl Rect {
    pub fn has(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        rect(self.x + dx, self.y + dy, self.w - 2.0 * dx, self.h - 2.0 * dy)
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

/// Colours are 0xRRGGBB.
#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub bg: u32,
    pub side: u32,
    pub card: u32,
    pub line: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub hover: u32,
    pub select: u32,
    pub hop: u32,
}
const DARK: Theme = Theme { dark: true, bg: 0x131918, side: 0x0D1211, card: 0x1C2423, line: 0x2B3634, text: 0xE7EDEB, muted: 0x97A5A1,
    accent: 0x35BDAE, on_accent: 0x06211E, hover: 0x26302E, select: 0x1D3F3B, hop: 0xFFC43D };
const LIGHT: Theme = Theme { dark: false, bg: 0xF5F8F7, side: 0xE9EFED, card: 0xFFFFFF, line: 0xD8E1DE, text: 0x15201E, muted: 0x5A6A66,
    accent: 0x0E7168, on_accent: 0xFFFFFF, hover: 0xEDF3F1, select: 0xD5ECE8, hop: 0xE09A00 };

/// Icons on a 24 x 24 grid: M/L lines, O circle (centre, radius), R rounded box (x y w h r), C curve (two pulls and the end).
pub mod icons {
    pub const HOME: &str = "M3.5 11 L12 4 L20.5 11 M6 9.5 L6 20 L18 20 L18 9.5";
    pub const SEARCH: &str = "O10.5 10.5 6.5 M15.3 15.3 L20.5 20.5";
    pub const FOLDER: &str = "M3.5 18.5 L3.5 5.5 L9.5 5.5 L11.5 8 L20.5 8 L20.5 18.5 L3.5 18.5";
    pub const FILE: &str = "M6 3.5 L14 3.5 L18.5 8 L18.5 20.5 L6 20.5 L6 3.5 M14 3.5 L14 8 L18.5 8";
    pub const DRIVE: &str = "R3.5 7 17 10 2 M7 12 L12 12 M16.5 12 L17 12";
    pub const TERMINAL: &str = "R3 4.5 18 15 2 M7 9.5 L10 12 L7 14.5 M12.5 15 L17 15";
    pub const SETTINGS: &str = "M4 7 L13 7 M18 7 L20 7 O15.5 7 2.3 M4 17 L6 17 M11 17 L20 17 O8.5 17 2.3 M4 12 L20 12";
    pub const CLIPBOARD: &str = "R5.5 5 13 15.5 2 M9 5 L9 3.5 L15 3.5 L15 6.5 L9 6.5 L9 5 M9 11.5 L15 11.5 M9 15.5 L13 15.5";
    pub const PIN: &str = "M5 3.5 L19 10.5 L12.5 12.5 L10 19 L5 3.5";
    pub const LOCK: &str = "R5 10.5 14 10 2 M8 10.5 L8 8 C8 2.7 16 2.7 16 8 L16 10.5";
    pub const UP: &str = "M12 19.5 L12 5 M6 11 L12 5 L18 11";
    pub const REFRESH: &str = "M19 8.5 C16.5 3 7.5 3 5 9 M5 15.5 C7.5 21 16.5 21 19 15 M19.5 4 L19 8.5 L14.6 8 M4.5 20 L5 15.5 L9.4 16";
    pub const DOWN: &str = "M12 4 L12 15.5 M7 11 L12 16 L17 11 M4.5 20 L19.5 20";
    pub const LAYOUT: &str = "R3.5 5 17 14 2 M10.5 5 L10.5 19 M10.5 12 L20.5 12";
    pub const ASIDE: &str = "R4 5 16 14 2 M12 5 L12 19";
    pub const STACK: &str = "R4 5 16 14 2 M4 12 L20 12";
    pub const PLUS: &str = "M12 5.5 L12 18.5 M5.5 12 L18.5 12";
    pub const MINUS: &str = "M5.5 12 L18.5 12";
    pub const CLOSE: &str = "M6.5 6.5 L17.5 17.5 M17.5 6.5 L6.5 17.5";
    pub const UPLOAD: &str = "M12 16 L12 4.5 M7 9 L12 4 L17 9 M4.5 20 L19.5 20";
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}
#[derive(Clone, Copy, Default)]
pub struct Event {
    /// Left button pressed / released in this frame.
    pub down: bool,
    pub up: bool,
    pub double: bool,
    pub right: bool,
    pub wheel: f32,
    pub key: u16,
    pub ctrl: bool,
    pub shift: bool,
}
struct Edit {
    h: HWND,
    frame: u32,
    at: RECT,
    size: f32,
}

pub struct Ui {
    pub hwnd: HWND,
    pub t: Theme,
    pub scale: f32,
    pub w: f32,
    pub h: f32,
    pub mouse: (f32, f32),
    pub press: (f32, f32),
    pub holding: bool,
    pub ev: Event,
    pub hand: bool,
    /// Over something that is pulled sideways (true) or up and down (false).
    pub pull: Option<bool>,
    /// Work that opens dialogs or menus; runs after the frame, when nothing is borrowed.
    pub after: Vec<Box<dyn FnOnce(HWND)>>,
    factory: ID2D1Factory,
    dw: IDWriteFactory,
    rt: Option<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)>,
    round: ID2D1StrokeStyle,
    formats: HashMap<(u32, bool), IDWriteTextFormat>,
    shapes: HashMap<usize, Vec<ID2D1PathGeometry>>,
    edits: HashMap<u32, Edit>,
    fonts: HashMap<u32, isize>,
    frame: u32,
}

// The colours text boxes ask for while the app itself is busy.
static EDIT_TEXT: AtomicU32 = AtomicU32::new(0);
static EDIT_BACK: AtomicU32 = AtomicU32::new(0);
static EDIT_BRUSH: AtomicIsize = AtomicIsize::new(0);
fn bgr(c: u32) -> u32 {
    (c & 0xFF) << 16 | c & 0xFF00 | c >> 16
}
/// Answer to WM_CTLCOLOREDIT.
pub fn edit_colours(dc: usize) -> isize {
    unsafe {
        SetTextColor(dc as _, EDIT_TEXT.load(SeqCst));
        SetBkColor(dc as _, EDIT_BACK.load(SeqCst));
    }
    EDIT_BRUSH.load(SeqCst)
}

fn rgb(c: u32, a: f32) -> D2D1_COLOR_F {
    let f = |s: u32| (c >> s & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r: f(16), g: f(8), b: f(0), a }
}
fn at(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}
fn light_mode() -> bool {
    std::process::Command::new("reg")
        .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", "AppsUseLightTheme"])
        .no_window().output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("0x1"))
}

/// Loads the graphics libraries by hand: linked normally they would also sit in the memory of the background program.
unsafe fn graphics() -> windows::core::Result<(ID2D1Factory, IDWriteFactory)> {
    use windows::core::{Error, GUID, HRESULT};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    type D2D = unsafe extern "system" fn(i32, *const GUID, *const std::ffi::c_void, *mut *mut std::ffi::c_void) -> HRESULT;
    type DWrite = unsafe extern "system" fn(i32, *const GUID, *mut *mut std::ffi::c_void) -> HRESULT;
    let find = |dll: &str, name: &[u8]| {
        let m = LoadLibraryExW(wide(dll).as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        (!m.is_null()).then(|| GetProcAddress(m, name.as_ptr())).flatten().ok_or_else(Error::from_thread)
    };
    let d2d: D2D = std::mem::transmute(find("d2d1.dll", b"D2D1CreateFactory\0")?);
    let dwrite: DWrite = std::mem::transmute(find("dwrite.dll", b"DWriteCreateFactory\0")?);
    let (mut a, mut b) = (std::ptr::null_mut(), std::ptr::null_mut());
    d2d(0, &ID2D1Factory::IID, std::ptr::null(), &mut a).ok()?;
    dwrite(0, &IDWriteFactory::IID, &mut b).ok()?;
    Ok((ID2D1Factory::from_raw(a), IDWriteFactory::from_raw(b)))
}

impl Ui {
    pub fn new(hwnd: HWND, scale: f32) -> windows::core::Result<Ui> {
        unsafe {
            let (factory, dw) = graphics()?;
            let round = factory.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 1.0, ..Default::default() }, None)?;
            let mut ui = Ui {
                hwnd, t: DARK, scale, w: 0.0, h: 0.0, mouse: (-1.0, -1.0), press: (-1.0, -1.0), holding: false, ev: Event::default(),
                hand: false, pull: None, after: vec![], factory, dw, rt: None, round,
                formats: HashMap::new(), shapes: HashMap::new(), edits: HashMap::new(), fonts: HashMap::new(), frame: 0,
            };
            ui.follow_theme();
            Ok(ui)
        }
    }
    pub fn follow_theme(&mut self) {
        let light = if cfg!(feature = "testhooks") { std::env::var_os("EDGEHOP_LIGHT").is_some() } else { light_mode() };
        self.t = if light { LIGHT } else { DARK };
        EDIT_TEXT.store(bgr(self.t.text), SeqCst);
        EDIT_BACK.store(bgr(self.t.card), SeqCst);
        unsafe {
            let old = EDIT_BRUSH.swap(CreateSolidBrush(bgr(self.t.card)) as isize, SeqCst);
            DeleteObject(old as _);
            let (dark, bar) = (self.t.dark as i32, bgr(self.t.side));
            use windows_sys::Win32::Graphics::Dwm::*;
            DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &dark as *const _ as _, 4);
            DwmSetWindowAttribute(self.hwnd, DWMWA_CAPTION_COLOR as u32, &bar as *const _ as _, 4);
        }
    }

    // ---- frame ----

    pub fn begin(&mut self) -> windows::core::Result<()> {
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(self.hwnd, &mut r);
            let size = D2D_SIZE_U { width: r.right.max(1) as u32, height: r.bottom.max(1) as u32 };
            (self.w, self.h) = (r.right as f32 / self.scale, r.bottom as f32 / self.scale);
            let dpi = self.scale * 96.0;
            if self.rt.is_none() {
                let rt = self.factory.CreateHwndRenderTarget(
                    &D2D1_RENDER_TARGET_PROPERTIES { dpiX: dpi, dpiY: dpi, ..Default::default() },
                    &D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: windows::Win32::Foundation::HWND(self.hwnd), pixelSize: size, presentOptions: D2D1_PRESENT_OPTIONS_NONE })?;
                let b = rt.CreateSolidColorBrush(&rgb(0, 1.0), None)?;
                self.rt = Some((rt, b));
            }
            let rt = &self.rt.as_ref().unwrap().0;
            let now = rt.GetPixelSize();
            if (now.width, now.height) != (size.width, size.height) {
                rt.Resize(&size)?;
            }
            rt.SetDpi(dpi, dpi);
            rt.BeginDraw();
            rt.Clear(Some(&rgb(self.t.bg, 1.0)));
        }
        self.frame += 1;
        self.hand = false;
        self.pull = None;
        Ok(())
    }
    pub fn end(&mut self) {
        let r = unsafe { self.rt.as_ref().unwrap().0.EndDraw(None, None) };
        if r.is_err() {
            self.rt = None; // graphics device lost; made anew in the next frame
            self.redraw();
        }
        for e in self.edits.values().filter(|e| e.frame != self.frame) {
            unsafe {
                if IsWindowVisible(e.h) != 0 {
                    if GetFocus() == e.h {
                        SetFocus(self.hwnd);
                    }
                    ShowWindow(e.h, SW_HIDE);
                }
            }
        }
        self.ev = Event::default();
    }
    pub fn redraw(&self) {
        unsafe { windows_sys::Win32::Graphics::Gdi::InvalidateRect(self.hwnd, std::ptr::null(), 0) };
    }
    fn paint(&self, c: u32, a: f32) -> (&ID2D1HwndRenderTarget, &ID2D1SolidColorBrush) {
        let (rt, b) = self.rt.as_ref().unwrap();
        unsafe { b.SetColor(&rgb(c, a)) };
        (rt, b)
    }

    // ---- shapes and text ----

    pub fn fill(&self, r: Rect, radius: f32, c: u32) {
        self.fill_a(r, radius, c, 1.0);
    }
    pub fn fill_a(&self, r: Rect, radius: f32, c: u32, a: f32) {
        let (rt, b) = self.paint(c, a);
        unsafe { rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, b) };
    }
    pub fn frame(&self, r: Rect, radius: f32, c: u32, width: f32) {
        let (rt, b) = self.paint(c, 1.0);
        let r = r.inset(width / 2.0, width / 2.0);
        unsafe { rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, b, width, None) };
    }
    pub fn line(&self, a: (f32, f32), z: (f32, f32), c: u32, width: f32) {
        let (rt, b) = self.paint(c, 1.0);
        unsafe { rt.DrawLine(at(a.0, a.1), at(z.0, z.1), b, width, &self.round) };
    }
    pub fn dot(&self, p: (f32, f32), r: f32, c: u32) {
        let (rt, b) = self.paint(c, 1.0);
        unsafe { rt.FillEllipse(&D2D1_ELLIPSE { point: at(p.0, p.1), radiusX: r, radiusY: r }, b) };
    }
    /// Curve from `a` to `z`, pulled towards `via`.
    pub fn curve(&self, a: (f32, f32), via: (f32, f32), z: (f32, f32), c: u32, width: f32) {
        let (rt, b) = self.paint(c, 1.0);
        let r = (|| unsafe {
            let g = self.factory.CreatePathGeometry()?;
            let s = g.Open()?;
            s.BeginFigure(at(a.0, a.1), D2D1_FIGURE_BEGIN_HOLLOW);
            s.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: at(via.0, via.1), point2: at(z.0, z.1) });
            s.EndFigure(D2D1_FIGURE_END_OPEN);
            s.Close()?;
            rt.DrawGeometry(&g, b, width, &self.round);
            windows::core::Result::Ok(())
        })();
        debug_assert!(r.is_ok());
    }
    pub fn icon(&mut self, path: &'static str, x: f32, y: f32, size: f32, c: u32) {
        let key = path.as_ptr() as usize;
        if !self.shapes.contains_key(&key) {
            let g = self.shape(path).unwrap_or_default();
            self.shapes.insert(key, g);
        }
        let k = size / 24.0;
        let (rt, b) = self.paint(c, 1.0);
        unsafe {
            let mut old = Default::default();
            rt.GetTransform(&mut old);
            rt.SetTransform(&windows_numerics::Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: x, M32: y });
            for g in &self.shapes[&key] {
                rt.DrawGeometry(g, b, 1.7, &self.round);
            }
            rt.SetTransform(&old);
        }
    }
    fn shape(&self, path: &str) -> windows::core::Result<Vec<ID2D1PathGeometry>> {
        unsafe {
            let g = self.factory.CreatePathGeometry()?;
            let s = g.Open()?;
            let mut open = false;
            // Quarter circles as curves; `K` is how far their pulls reach.
            const K: f32 = 0.5523;
            let curve = |a: (f32, f32), b: (f32, f32), z: (f32, f32)| s.AddBezier(&D2D1_BEZIER_SEGMENT { point1: at(a.0, a.1), point2: at(b.0, b.1), point3: at(z.0, z.1) });
            let mut it = path.split_whitespace().peekable();
            while let Some(w) = it.next() {
                let (cmd, first) = w.split_at(1);
                let mut n = vec![first.parse::<f32>().unwrap_or(0.0)];
                while let Some(v) = it.peek().and_then(|v| v.parse::<f32>().ok()) {
                    n.push(v);
                    it.next();
                }
                if matches!(cmd, "M" | "O" | "R") && open {
                    s.EndFigure(D2D1_FIGURE_END_OPEN);
                    open = false;
                }
                match (cmd, &n[..]) {
                    ("M", &[x, y]) => {
                        s.BeginFigure(at(x, y), D2D1_FIGURE_BEGIN_HOLLOW);
                        open = true;
                    }
                    ("L", &[x, y]) => s.AddLine(at(x, y)),
                    ("C", &[a, b, c, d, x, y]) => curve((a, b), (c, d), (x, y)),
                    ("O", &[x, y, r]) => {
                        let k = r * K;
                        s.BeginFigure(at(x - r, y), D2D1_FIGURE_BEGIN_HOLLOW);
                        curve((x - r, y - k), (x - k, y - r), (x, y - r));
                        curve((x + k, y - r), (x + r, y - k), (x + r, y));
                        curve((x + r, y + k), (x + k, y + r), (x, y + r));
                        curve((x - k, y + r), (x - r, y + k), (x - r, y));
                        s.EndFigure(D2D1_FIGURE_END_CLOSED);
                    }
                    ("R", &[x, y, w, h, r]) => {
                        let (z, u, k) = (x + w, y + h, r * (1.0 - K));
                        s.BeginFigure(at(x + r, y), D2D1_FIGURE_BEGIN_HOLLOW);
                        s.AddLine(at(z - r, y));
                        curve((z - k, y), (z, y + k), (z, y + r));
                        s.AddLine(at(z, u - r));
                        curve((z, u - k), (z - k, u), (z - r, u));
                        s.AddLine(at(x + r, u));
                        curve((x + k, u), (x, u - k), (x, u - r));
                        s.AddLine(at(x, y + r));
                        curve((x, y + k), (x + k, y), (x + r, y));
                        s.EndFigure(D2D1_FIGURE_END_CLOSED);
                    }
                    _ => debug_assert!(false, "icon command {w}"),
                }
            }
            if open {
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            }
            s.Close()?;
            Ok(vec![g])
        }
    }

    fn layout(&mut self, s: &str, size: f32, bold: bool, w: f32, h: f32) -> Option<IDWriteTextLayout> {
        unsafe {
            let key = ((size * 10.0) as u32, bold);
            if !self.formats.contains_key(&key) {
                let f = self.dw.CreateTextFormat(w!("Segoe UI"), None, if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL },
                    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us")).ok()?;
                self.formats.insert(key, f);
            }
            self.dw.CreateTextLayout(&HSTRING::from(s), &self.formats[&key], w.max(0.0), h).ok()
        }
    }
    pub fn width(&mut self, s: &str, size: f32, bold: bool) -> f32 {
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Some(l) = self.layout(s, size, bold, 10_000.0, 100.0) {
            let _ = unsafe { l.GetMetrics(&mut m) };
        }
        m.widthIncludingTrailingWhitespace
    }
    /// One line, vertically centred, cut with an ellipsis when too long.
    pub fn text(&mut self, r: Rect, s: &str, size: f32, bold: bool, c: u32, align: Align) {
        self.text_marked(r, s, size, bold, c, align, None);
    }
    /// Like `text`, with part of it (in UTF-16 units) picked out in the accent colour.
    #[allow(clippy::too_many_arguments)]
    pub fn text_marked(&mut self, r: Rect, s: &str, size: f32, bold: bool, c: u32, align: Align, mark: Option<(u32, u32)>) {
        let Some(l) = self.layout(s, size, bold, r.w, r.h) else { return };
        unsafe {
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = l.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            if let Ok(dots) = self.dw.CreateEllipsisTrimmingSign(&l.cast::<IDWriteTextFormat>().unwrap()) {
                let _ = l.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 }, &dots);
            }
            let (rt, b) = self.paint(c, 1.0);
            if let Some((start, len)) = mark {
                let range = DWRITE_TEXT_RANGE { startPosition: start, length: len };
                if let Ok(m) = rt.CreateSolidColorBrush(&rgb(self.t.accent, 1.0), None) {
                    let _ = l.SetDrawingEffect(&m, range);
                    let _ = l.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range);
                }
            }
            rt.DrawTextLayout(at(r.x, r.y), &l, b, D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        }
    }
    /// Wrapped text from the top of `r`; returns its height.
    pub fn para(&mut self, r: Rect, s: &str, size: f32, c: u32) -> f32 {
        let Some(l) = self.layout(s, size, false, r.w, r.h) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = l.GetMetrics(&mut m);
            let (rt, b) = self.paint(c, 1.0);
            rt.DrawTextLayout(at(r.x, r.y), &l, b, D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
        m.height
    }
    pub fn clip(&self, r: Rect) {
        unsafe { self.rt.as_ref().unwrap().0.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
    }
    pub fn unclip(&self) {
        unsafe { self.rt.as_ref().unwrap().0.PopAxisAlignedClip() };
    }

    // ---- controls ----

    pub fn over(&self, r: Rect) -> bool {
        r.has(self.mouse)
    }
    /// Pressed and released inside `r`.
    pub fn clicked(&self, r: Rect) -> bool {
        self.ev.up && r.has(self.mouse) && r.has(self.press)
    }
    pub fn button(&mut self, r: Rect, label: &str, primary: bool, enabled: bool) -> bool {
        self.icon_button(r, None, label, primary, enabled)
    }
    pub fn icon_button(&mut self, r: Rect, icon: Option<&'static str>, label: &str, primary: bool, enabled: bool) -> bool {
        let t = self.t;
        let hot = enabled && self.over(r);
        let (back, fore) = match (primary, enabled) {
            (true, true) => (t.accent, t.on_accent),
            (_, false) => (t.card, t.muted),
            _ => (if hot { t.hover } else { t.card }, t.text),
        };
        self.fill_a(r, 7.0, back, if primary && hot { 0.88 } else { 1.0 });
        if !primary || !enabled {
            self.frame(r, 7.0, t.line, 1.0);
        }
        let tw = if label.is_empty() { 0.0 } else { self.width(label, 13.0, primary) };
        let iw = if icon.is_some() { 16.0 } else { 0.0 };
        let gap = if tw > 0.0 && iw > 0.0 { 7.0 } else { 0.0 };
        let mut x = r.x + (r.w - tw - iw - gap) / 2.0;
        if let Some(i) = icon {
            self.icon(i, x, r.y + (r.h - 16.0) / 2.0, 16.0, fore);
            x += iw + gap;
        }
        self.text(rect(x, r.y, tw + 2.0, r.h), label, 13.0, primary, fore, Align::Left);
        self.hand |= hot;
        enabled && self.clicked(r)
    }
    /// Natural width for a button with this label.
    pub fn fit(&mut self, label: &str, icon: bool) -> f32 {
        self.width(label, 13.0, true).ceil() + 26.0 + if icon { 22.0 } else { 0.0 }
    }
    /// Draws the switch at the right end of `r`; the whole row reacts.
    pub fn toggle(&mut self, r: Rect, on: bool) -> bool {
        let t = self.t;
        let s = rect(r.x + r.w - 40.0, r.y + (r.h - 22.0) / 2.0, 40.0, 22.0);
        if on {
            self.fill(s, 11.0, t.accent);
        } else {
            self.fill(s, 11.0, t.hover);
            self.frame(s, 11.0, t.muted, 1.2);
        }
        let x = if on { s.x + 29.0 } else { s.x + 11.0 };
        self.dot((x, s.y + 11.0), if on { 7.5 } else { 6.0 }, if on { t.on_accent } else { t.muted });
        self.hand |= self.over(r);
        self.clicked(r)
    }
    /// One choice out of a few; returns a newly chosen one.
    pub fn choice(&mut self, r: Rect, names: &[&str], cur: usize) -> Option<usize> {
        let t = self.t;
        self.fill(r, 8.0, t.card);
        self.frame(r, 8.0, t.line, 1.0);
        let w = r.w / names.len() as f32;
        let mut hit = None;
        for (i, n) in names.iter().enumerate() {
            let c = rect(r.x + w * i as f32, r.y, w, r.h);
            if i == cur {
                self.fill(c.inset(3.0, 3.0), 6.0, t.accent);
            } else if self.over(c) {
                self.fill(c.inset(3.0, 3.0), 6.0, t.hover);
                self.hand = true;
            }
            self.text(c.inset(8.0, 0.0), n, 13.0, i == cur, if i == cur { t.on_accent } else { t.text }, Align::Center);
            if i != cur && self.clicked(c) {
                hit = Some(i);
            }
        }
        hit
    }

    /// Text box; returns what it holds.
    pub fn edit(&mut self, id: u32, r: Rect, hint: &str, size: f32) -> String {
        let t = self.t;
        let px = |v: f32| (v * self.scale).round() as i32;
        let lh = (size * 1.42).ceil();
        let at = RECT { left: px(r.x + 11.0), top: px(r.y + (r.h - lh) / 2.0), right: px(r.w - 22.0), bottom: px(lh) };
        let h = match self.edits.get(&id) {
            Some(e) => e.h,
            None => unsafe {
                let h = CreateWindowExW(0, wide("EDIT").as_ptr(), std::ptr::null(), WS_CHILD | ES_AUTOHSCROLL as u32, 0, 0, 10, 10, self.hwnd, id as usize as _, hinst(), std::ptr::null());
                SendMessageW(h, EM_SETCUEBANNER, 1, wide(hint).as_ptr() as isize);
                self.edits.insert(id, Edit { h, frame: 0, at: std::mem::zeroed(), size: 0.0 });
                h
            },
        };
        let focus = unsafe { GetFocus() } == h;
        self.fill(r, 8.0, t.card);
        self.frame(r, 8.0, if focus { t.accent } else { t.line }, if focus { 1.6 } else { 1.0 });
        let want = size * self.scale;
        let font = *self.fonts.entry((want * 10.0) as u32).or_insert_with(|| unsafe {
            CreateFontW(-(want.round() as i32), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr()) as isize
        });
        let frame = self.frame;
        let e = self.edits.get_mut(&id).unwrap();
        unsafe {
            if e.size != want {
                e.size = want;
                SendMessageW(h, WM_SETFONT, font as usize, 1);
            }
            if (e.at.left, e.at.top, e.at.right, e.at.bottom) != (at.left, at.top, at.right, at.bottom) {
                e.at = at;
                MoveWindow(h, at.left, at.top, at.right, at.bottom, 1);
            }
            if e.frame + 1 != frame || IsWindowVisible(h) == 0 {
                ShowWindow(h, SW_SHOWNA);
            }
        }
        e.frame = frame;
        text_of(h)
    }
    pub fn set_edit(&mut self, id: u32, s: &str) {
        if let Some(e) = self.edits.get(&id) {
            if text_of(e.h) != s {
                set_text(e.h, s);
            }
        }
    }
    pub fn focus(&self, id: u32) {
        if let Some(e) = self.edits.get(&id) {
            unsafe {
                SetFocus(e.h);
                SendMessageW(e.h, 0xB1, 0, -1); // select everything
            }
        }
    }
    pub fn focused(&self, id: u32) -> bool {
        self.edits.get(&id).is_some_and(|e| unsafe { GetFocus() } == e.h)
    }
    /// New scale or theme: text boxes must be painted afresh.
    pub fn rebuild(&mut self) {
        self.rt = None;
        for e in self.edits.values() {
            unsafe { windows_sys::Win32::Graphics::Gdi::InvalidateRect(e.h, std::ptr::null(), 1) };
        }
        self.redraw();
    }
}

// ---- lists ----

#[derive(Default)]
pub struct List {
    pub scroll: f32,
    pub sel: BTreeSet<usize>,
    pub cur: usize,
    dragging_bar: Option<f32>,
}
#[derive(Default)]
pub struct ListOut {
    pub open: Option<usize>,
    pub menu: bool,
    pub visible: std::ops::Range<usize>,
}
impl List {
    pub fn reset(&mut self) {
        *self = List::default();
    }
    /// Handles scrolling and selection, and calls `row` for each visible line.
    pub fn show(&mut self, ui: &mut Ui, r: Rect, n: usize, row_h: f32, multi: bool, keys: bool, mut row: impl FnMut(&mut Ui, usize, Rect, bool)) -> ListOut {
        let mut out = ListOut::default();
        let t = ui.t;
        let max = (n as f32 * row_h - r.h).max(0.0);
        let ev = ui.ev;
        if ui.over(r) {
            self.scroll -= ev.wheel * row_h * 3.0;
        }
        if keys && n > 0 && ev.key != 0 {
            let page = (r.h / row_h) as usize;
            let to = match ev.key {
                VK_DOWN if self.sel.is_empty() => Some(0),
                VK_DOWN => Some(self.cur + 1),
                VK_UP => Some(self.cur.saturating_sub(1)),
                VK_NEXT => Some(self.cur + page),
                VK_PRIOR => Some(self.cur.saturating_sub(page)),
                _ => None,
            };
            if let Some(i) = to {
                self.cur = i.min(n - 1);
                self.sel = [self.cur].into();
                let y = self.cur as f32 * row_h;
                self.scroll = self.scroll.min(y).max(y + row_h - r.h);
            }
            if ev.key == VK_RETURN && !ev.ctrl {
                out.open = self.sel.first().copied();
            }
        }
        // scroll bar
        let bar = rect(r.x + r.w - 12.0, r.y, 12.0, r.h);
        if max > 0.0 {
            let len = (r.h * r.h / (n as f32 * row_h)).max(30.0);
            if ev.down && bar.has(ui.mouse) {
                self.dragging_bar = Some(ui.mouse.1 - self.scroll / max * (r.h - len));
            }
            if let Some(from) = self.dragging_bar {
                self.scroll = (ui.mouse.1 - from) / (r.h - len) * max;
            }
            self.scroll = self.scroll.clamp(0.0, max);
            let y = r.y + self.scroll / max * (r.h - len);
            let hot = self.dragging_bar.is_some() || ui.over(bar);
            let w = if hot { 7.0 } else { 4.0 };
            ui.fill_a(rect(r.x + r.w - w - 3.0, y + 2.0, w, len - 4.0), w / 2.0, t.muted, if hot { 0.8 } else { 0.45 });
        }
        if ev.up || !ui.holding {
            self.dragging_bar = None;
        }
        self.scroll = self.scroll.clamp(0.0, max);
        let first = (self.scroll / row_h) as usize;
        let last = (((self.scroll + r.h) / row_h).ceil() as usize).min(n);
        out.visible = first..last;
        let hit = |ui: &Ui, i: usize| {
            let y = r.y + i as f32 * row_h - self.scroll;
            r.has(ui.mouse) && ui.mouse.0 < bar.x && ui.mouse.1 >= y && ui.mouse.1 < y + row_h
        };
        let at = (first..last).find(|i| hit(ui, *i));
        if (ev.down || ev.right) && r.has(ui.mouse) && ui.mouse.0 < bar.x {
            match at {
                Some(i) if ev.right && self.sel.contains(&i) => {}
                Some(i) if ev.down && multi && ev.ctrl => {
                    if !self.sel.remove(&i) {
                        self.sel.insert(i);
                    }
                    self.cur = i;
                }
                Some(i) if ev.down && multi && ev.shift => self.sel = (self.cur.min(i)..=self.cur.max(i)).collect(),
                // Pressing on a selected row may be the start of dragging all of them.
                Some(i) if ev.down && self.sel.contains(&i) && self.sel.len() > 1 => {}
                Some(i) => {
                    self.sel = [i].into();
                    self.cur = i;
                }
                None => self.sel.clear(),
            }
            out.menu = ev.right && at.is_some();
        }
        if ev.double {
            out.open = at;
        }
        ui.clip(r);
        for i in first..last {
            let rr = rect(r.x, r.y + i as f32 * row_h - self.scroll, r.w - 12.0, row_h);
            let sel = self.sel.contains(&i);
            if sel || at == Some(i) {
                ui.fill(rr.inset(0.0, 1.0), 6.0, if sel { t.select } else { t.hover });
            }
            row(ui, i, rr, sel);
        }
        ui.unclip();
        out
    }
}
