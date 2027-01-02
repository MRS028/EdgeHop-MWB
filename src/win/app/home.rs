// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
use super::{ui::*, *};
use crate::proto::Side;

pub struct Home;

impl Page for Home {
    fn id(&self) -> &'static str {
        "home"
    }
    fn title(&self) -> &'static str {
        "Home"
    }
    fn icon(&self) -> &'static str {
        icons::HOME
    }
    fn draw(&mut self, ui: &mut Ui, sh: &mut Shared, a: Rect) {
        let t = ui.t;
        // --- connection ---
        let hero = rect(a.x, a.y, a.w, 176.0);
        ui.fill(hero, 14.0, t.card);
        ui.frame(hero, 14.0, t.line, 1.0);
        let (title, sub) = if sh.linked {
            (format!("Connected to {}", sh.peer), "Move the mouse over the edge, or drag files across.".to_string())
        } else if !sh.paired {
            ("Not paired yet".into(), "Both PCs need the same pairing code.".into())
        } else if sh.agent {
            ("Looking for your other PC".into(), "Turn it on and check that it is on the same router.".into())
        } else {
            ("EdgeHop is not running".into(), "Start it from Settings.".into())
        };
        let tw = hero.w - 340.0;
        ui.text(rect(hero.x + 24.0, hero.y + 28.0, tw, 32.0), &title, 21.0, true, t.text, Align::Left);
        ui.para(rect(hero.x + 24.0, hero.y + 64.0, tw, 44.0), &sub, 13.5, t.muted);
        let b = rect(hero.x + 24.0, hero.y + 118.0, 0.0, 34.0);
        if sh.linked {
            let w = ui.fit("Switch mouse there", false);
            if ui.button(Rect { w, ..b }, "Switch mouse there", true, true) {
                agent::act(9);
            }
        } else {
            let label = if sh.paired { "Open settings" } else { "Pair the PCs" };
            let w = ui.fit(label, false);
            if ui.button(Rect { w, ..b }, label, !sh.paired, true) {
                sh.goto = Some("settings");
            }
        }
        picture(ui, sh, rect(hero.x + hero.w - 300.0, hero.y, 280.0, hero.h));

        // --- features ---
        let top = hero.y + hero.h + 18.0;
        let cols = if a.w > 900.0 { 3 } else { 2 };
        let gap = 14.0;
        let w = (a.w - gap * (cols - 1) as f32) / cols as f32;
        let h = ((a.y + a.h - top - gap * 2.0) / (6 / cols) as f32 - gap / 2.0).clamp(84.0, 104.0);
        let cell = |i: usize| rect(a.x + (i % cols) as f32 * (w + gap), top + (i / cols) as f32 * (h + gap), w, h);
        let other = if sh.peer.is_empty() { "the other PC".to_string() } else { sh.peer.clone() };

        if card(ui, cell(0), icons::SEARCH, "Search", "Find any file by its name", "Ctrl+Alt+Shift+S", true) {
            sh.goto = Some("search");
        }
        if card(ui, cell(1), icons::FOLDER, "Files", &format!("Browse and copy files on {other}"), "Ctrl+Alt+Shift+F", true) {
            sh.goto = Some("files");
        }
        let c = cell(2);
        card(ui, c, icons::TERMINAL, "Terminal", &format!("Administrator, on {other}"), "", false);
        let y = c.y + c.h - 38.0;
        let pw = ui.fit("PowerShell", false);
        let cw = ui.fit("CMD", false);
        if ui.button(rect(c.x + c.w - pw - cw - 20.0, y, pw, 28.0), "PowerShell", false, sh.linked) {
            agent::act(2);
        }
        if ui.button(rect(c.x + c.w - cw - 12.0, y, cw, 28.0), "CMD", false, sh.linked) {
            agent::act(3);
        }
        let c = cell(3);
        card(ui, c, icons::CLIPBOARD, "Shared clipboard", "Copy here, paste there", "", false);
        if ui.toggle(toggle_at(c), sh.cfg.sync_clipboard) {
            sh.cfg.sync_clipboard ^= true;
            match sh.cfg.save() {
                Ok(()) => agent::reload(),
                Err(e) => sh.say(format!("Could not save: {e}")),
            }
        }
        let c = cell(4);
        card(ui, c, icons::PIN, "Keep the cursor here", "For games and full-screen work", "", false);
        if sh.agent && ui.toggle(toggle_at(c), sh.pinned) {
            agent::act(6);
            sh.pinned ^= true;
        }
        if card(ui, cell(5), icons::LOCK, "Lock both PCs", "Before you step away", "Ctrl+Alt+Shift+L", true) {
            agent::act(5);
        }
    }
}

fn toggle_at(c: Rect) -> Rect {
    rect(c.x + c.w - 58.0, c.y + 14.0, 44.0, 28.0)
}

fn card(ui: &mut Ui, r: Rect, icon: &'static str, title: &str, sub: &str, keys: &str, active: bool) -> bool {
    let t = ui.t;
    let hot = active && ui.over(r);
    ui.fill(r, 12.0, if hot { t.hover } else { t.card });
    ui.frame(r, 12.0, if hot { t.accent } else { t.line }, 1.0);
    ui.icon(icon, r.x + 16.0, r.y + 16.0, 22.0, t.accent);
    ui.text(rect(r.x + 50.0, r.y + 13.0, r.w - 112.0, 24.0), title, 14.5, true, t.text, Align::Left);
    ui.text(rect(r.x + 50.0, r.y + 37.0, r.w - 62.0, 20.0), sub, 12.5, false, t.muted, Align::Left);
    if !keys.is_empty() {
        ui.text(rect(r.x + 50.0, r.y + r.h - 28.0, r.w - 62.0, 18.0), keys, 11.5, false, t.muted, Align::Left);
    }
    ui.hand |= hot;
    active && ui.clicked(r)
}

/// The two screens as they stand on the desk.
fn picture(ui: &mut Ui, sh: &Shared, a: Rect) {
    let t = ui.t;
    let (w, h) = (96.0, 60.0);
    let (cx, cy) = (a.x + a.w / 2.0, a.y + a.h / 2.0 + 6.0);
    let place = |x: f32, y: f32| rect(x - w / 2.0, y - h / 2.0, w, h);
    let (me, other) = match sh.cfg.side {
        Side::Right => (place(cx - 68.0, cy + 8.0), place(cx + 68.0, cy + 8.0)),
        Side::Left => (place(cx + 68.0, cy + 8.0), place(cx - 68.0, cy + 8.0)),
        Side::Top => (place(cx, cy + 36.0), place(cx, cy - 42.0)),
        Side::Bottom => (place(cx, cy - 42.0), place(cx, cy + 36.0)),
    };
    for (r, on, name) in [(me, true, "This PC"), (other, sh.linked, if sh.peer.is_empty() { "Other PC" } else { sh.peer.as_str() })] {
        ui.fill(r, 7.0, if on { t.select } else { t.bg });
        ui.frame(r, 7.0, if on { t.accent } else { t.line }, 1.8);
        ui.text(r.inset(6.0, 0.0), name, 12.0, on, if on { t.text } else { t.muted }, Align::Center);
    }
    let c = if sh.linked { t.hop } else { t.line };
    let (from, via, to) = if me.y == other.y {
        let k = if me.x < other.x { 1.0 } else { -1.0 };
        ((cx - 46.0 * k, me.y - 8.0), (cx, me.y - 62.0), (cx + 46.0 * k, me.y - 8.0))
    } else {
        let k = if me.y > other.y { 1.0 } else { -1.0 };
        ((cx + w / 2.0 + 8.0, cy - 3.0 + 30.0 * k), (cx + w / 2.0 + 56.0, cy - 3.0), (cx + w / 2.0 + 8.0, cy - 3.0 - 30.0 * k))
    };
    ui.curve(from, via, to, c, 3.0);
    ui.dot(to, 5.0, c);
}
