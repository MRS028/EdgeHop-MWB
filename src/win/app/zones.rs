// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
use super::{ui::*, *};
use crate::win::zones as place;
use crate::zones::{self, Arrangement, Node, Part, Setup, COLUMNS, PRESETS, ROWS};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::SystemTime;

const NAME: u32 = 400;
const KEEP: usize = 6;
const GAPS: [i32; 4] = [0, 4, 8, 16];

pub struct Zones {
    setup: Setup,
    /// State of the file `setup` came from; the agent writes it too.
    stamp: Option<SystemTime>,
    saved: Vec<Arrangement>,
    screens: Vec<place::Screen>,
    screen: usize,
    /// The line being dragged.
    drag: Option<Vec<bool>>,
    /// The zone a pull across zones began in.
    join: Option<u32>,
    scroll: f32,
    news: (Sender<String>, Receiver<String>),
}
impl Default for Zones {
    fn default() -> Self {
        Zones { setup: Setup::default(), stamp: None, saved: vec![], screens: vec![], screen: 0, drag: None, join: None, scroll: 0.0, news: channel() }
    }
}

fn stamp() -> Option<SystemTime> {
    std::fs::metadata(crate::config::dir().join("zones.json")).ok()?.modified().ok()
}
/// Halves, thirds and quarters are easy to hit.
fn even(v: f32) -> f32 {
    [0.25, 1.0 / 3.0, 0.5, 2.0 / 3.0, 0.75].into_iter().find(|e| (e - v).abs() < 0.012).unwrap_or(v)
}
fn within(a: Rect, p: Part, gap: f32) -> Rect {
    rect(a.x + p.l * a.w + gap / 2.0, a.y + p.t * a.h + gap / 2.0, (p.r - p.l) * a.w - gap, (p.b - p.t) * a.h - gap)
}

impl Zones {
    fn store(&mut self, sh: &mut Shared) {
        match self.setup.save() {
            Ok(()) => agent::reload(),
            Err(e) => sh.say(format!("Could not save: {e}")),
        }
        self.stamp = stamp();
    }
    fn store_saved(&mut self, sh: &mut Shared, done: String) {
        sh.say(zones::save_arrangements(&self.saved).map_or_else(|e| format!("Could not save: {e}"), |_| done));
    }
    /// The screen with its zones; true if the layout changed.
    fn editor(&mut self, ui: &mut Ui, a: Rect, n: &mut Node) -> bool {
        let t = ui.t;
        ui.fill(a.inset(-6.0, -6.0), 10.0, t.side);
        ui.frame(a.inset(-6.0, -6.0), 10.0, t.line, 1.4);
        let (x, y) = ((ui.mouse.0 - a.x) / a.w, (ui.mouse.1 - a.y) / a.h);
        let lines = n.dividers();
        let over = lines.iter().find(|d| {
            let (along, off) = if d.across { (y, (x - d.pos) * a.w) } else { (x, (y - d.pos) * a.h) };
            off.abs() < 7.0 && along >= d.from && along <= d.to
        });
        if ui.ev.down {
            self.drag = over.map(|d| d.path.clone());
            self.join = if self.drag.is_none() && ui.over(a) { n.hit(x, y) } else { None };
        }
        let mut changed = false;
        if let Some(path) = self.drag.clone() {
            if let Some(d) = lines.iter().find(|d| d.path == path) {
                n.move_divider(&path, even(if d.across { x } else { y }));
            }
            if ui.ev.up || !ui.holding {
                self.drag = None;
                changed = true;
            }
        }
        // pulled from one zone to others: they become one
        let mut joined = vec![];
        if let (Some(from), Some(to)) = (self.join, n.hit(x, y)) {
            if from != to && n.clone().join(from, to) {
                joined = n.covered(from, to);
            }
            if ui.ev.up || !ui.holding {
                self.join = None;
                if !joined.is_empty() && ui.over(a) {
                    changed |= n.join(from, to);
                }
                joined.clear();
            }
        }
        let busy = self.drag.is_some() || over.is_some() || !joined.is_empty();
        let held = self.drag.as_ref().and_then(|p| lines.iter().find(|d| d.path == *p));
        ui.pull = if joined.is_empty() { held.or(over).map(|d| d.across) } else { None };
        let active = held.or(over).map(|d| d.path.clone());
        let list = n.zones();
        for (i, (id, p)) in list.iter().enumerate() {
            let r = within(a, *p, 6.0);
            let taken = joined.contains(id);
            let hot = taken || !busy && ui.over(r);
            ui.fill(r, 7.0, if hot { t.select } else { t.card });
            ui.frame(r, 7.0, if hot { t.accent } else { t.line }, 1.2);
            // split side by side, split one above the other, remove
            let b = if r.w.max(r.h) >= 98.0 && r.w.min(r.h) >= 28.0 { 28.0 } else { 20.0 };
            let room = if r.w >= 3.0 * b + 10.0 && r.h >= b { Some(true) } else if r.h >= 3.0 * b + 10.0 && r.w >= b { Some(false) } else { None };
            let (Some(flat), true) = (room, hot && !taken) else {
                ui.text(r, &(i + 1).to_string(), 17.0, true, if hot { t.text } else { t.muted }, Align::Center);
                continue;
            };
            let at = |k: f32| {
                let d = (k - 1.0) * (b + 4.0);
                let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                if flat { rect(cx + d - b / 2.0, cy - b / 2.0, b, b) } else { rect(cx - b / 2.0, cy + d - b / 2.0, b, b) }
            };
            if ui.icon_button(at(0.0), Some(icons::ASIDE), "", false, true) {
                changed |= n.split(*id, true);
            }
            if ui.icon_button(at(1.0), Some(icons::STACK), "", false, true) {
                changed |= n.split(*id, false);
            }
            if ui.icon_button(at(2.0), Some(icons::CLOSE), "", false, list.len() > 1) {
                changed |= n.remove(*id);
            }
        }
        // a grip on every line
        for d in n.dividers() {
            let (mid, on) = ((d.from + d.to) / 2.0, active.as_ref() == Some(&d.path));
            let long = ((d.to - d.from) * if d.across { a.h } else { a.w } * if on { 0.96 } else { 0.3 }).min(if on { 9999.0 } else { 34.0 });
            let wide = if on { 4.0 } else { 3.0 };
            let (cx, cy) = if d.across { (a.x + d.pos * a.w, a.y + mid * a.h) } else { (a.x + mid * a.w, a.y + d.pos * a.h) };
            let r = if d.across { rect(cx - wide / 2.0, cy - long / 2.0, wide, long) } else { rect(cx - long / 2.0, cy - wide / 2.0, long, wide) };
            ui.fill(r, wide / 2.0, if on { t.accent } else { t.muted });
        }
        if changed {
            ui.redraw();
        }
        changed
    }
}

impl Page for Zones {
    fn id(&self) -> &'static str {
        "zones"
    }
    fn title(&self) -> &'static str {
        "Window layout"
    }
    fn icon(&self) -> &'static str {
        icons::LAYOUT
    }
    fn enter(&mut self, _: &mut Ui, _: &mut Shared) {
        self.setup = Setup::load();
        self.stamp = stamp();
        self.saved = zones::arrangements();
        self.screens = place::screens();
        (self.drag, self.join) = (None, None);
    }
    fn draw(&mut self, ui: &mut Ui, sh: &mut Shared, a: Rect) {
        let t = ui.t;
        while let Ok(s) = self.news.1.try_recv() {
            sh.say(s);
        }
        if self.drag.is_none() && stamp() != self.stamp {
            self.setup = Setup::load();
            self.stamp = stamp();
        }
        let many = self.screens.len() > 1;
        let height = 550.0 + if many { 46.0 } else { 0.0 } + self.saved.len() as f32 * 42.0;
        if ui.over(a) {
            self.scroll -= ui.ev.wheel * 60.0;
        }
        self.scroll = self.scroll.clamp(0.0, (height - a.h).max(0.0));
        let sub = if sh.agent { "Hold Shift while dragging a window, and let it go over a zone." } else { "Works while EdgeHop is running. Start it from Settings." };
        let mut y = heading(ui, rect(a.x, a.y - self.scroll, a.w, 60.0), "Window layout", sub);

        if many {
            let names: Vec<String> = (1..=self.screens.len()).map(|i| format!("Screen {i}")).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            if let Some(i) = ui.choice(rect(a.x, y, (names.len() as f32 * 110.0).min(a.w), 34.0), &names, self.screen) {
                self.screen = i;
                self.drag = None;
            }
            y += 46.0;
        }
        self.screen = self.screen.min(self.screens.len().saturating_sub(1));
        let Some(screen) = self.screens.get(self.screen).cloned() else { return };
        let mut n = self.setup.layout(&screen.key, screen.work);
        let mut changed = false;

        // --- ready-made layouts ---
        for i in 0..PRESETS {
            let p = Node::preset(i);
            let r = rect(a.x + i as f32 * 76.0, y, 66.0, 42.0);
            let (on, hot) = (p == n, ui.over(r));
            ui.fill(r, 7.0, if on { t.select } else if hot { t.hover } else { t.card });
            ui.frame(r, 7.0, if on || hot { t.accent } else { t.line }, 1.2);
            for (_, z) in p.zones() {
                ui.fill(within(r.inset(7.0, 7.0), z, 2.5), 2.0, if on { t.accent } else { t.muted });
            }
            ui.hand |= hot;
            if ui.clicked(r) && !on {
                n = p;
                changed = true;
            }
        }
        y += 54.0;

        // --- any number of columns and rows ---
        let (columns, rows) = n.size();
        let mut x = a.x;
        for (name, across, count, most) in [("Columns", true, columns, COLUMNS), ("Rows", false, rows, ROWS)] {
            let w = ui.width(name, 13.5, false) + 12.0;
            ui.text(rect(x, y, w, 32.0), name, 13.5, false, t.text, Align::Left);
            x += w;
            if ui.icon_button(rect(x, y, 32.0, 32.0), Some(icons::MINUS), "", false, count > 1) {
                changed |= n.resize(across, false);
            }
            ui.text(rect(x + 32.0, y, 36.0, 32.0), &count.to_string(), 15.0, true, t.text, Align::Center);
            if ui.icon_button(rect(x + 68.0, y, 32.0, 32.0), Some(icons::PLUS), "", false, count < most) && !n.resize(across, true) {
                sh.say("There is no room for another one. Make or join some space first.");
            } else if (n.size().0, n.size().1) != (columns, rows) {
                changed = true;
            }
            x += 128.0;
        }
        y += 48.0;

        // --- editor, and the switches beside it ---
        let (sw, sh_) = ((screen.work.r - screen.work.l).max(1) as f32, (screen.work.b - screen.work.t).max(1) as f32);
        let max = (a.w * 0.56, 232.0);
        let k = (max.0 / sw).min(max.1 / sh_);
        let canvas = rect(a.x + 6.0, y + 6.0, sw * k, sh_ * k);
        changed |= self.editor(ui, canvas, &mut n);
        if changed || self.drag.is_some() {
            self.setup.screens.insert(screen.key.clone(), n);
        }
        let x = canvas.x + canvas.w + 28.0;
        let w = (a.x + a.w - x).min(360.0);
        let row = |i: f32| rect(x, y + i * 38.0, w, 34.0);
        let mut flip = |i: f32, s: &str, on: &mut bool| {
            ui.text(rect(x, y + i * 38.0, w - 48.0, 34.0), s, 13.0, false, t.text, Align::Left);
            if ui.toggle(row(i), *on) {
                *on ^= true;
                changed = true;
            }
        };
        flip(0.0, "Place windows with Shift + drag", &mut self.setup.on);
        flip(1.0, "Windows return to their zones", &mut self.setup.remember);
        flip(2.0, "Resize neighbours together", &mut self.setup.together);
        ui.text(row(3.0), "Space between windows", 13.0, false, t.text, Align::Left);
        let cur = GAPS.iter().position(|g| *g >= self.setup.gap).unwrap_or(3);
        if let Some(i) = ui.choice(rect(x, y + 4.0 * 38.0 - 4.0, w.min(280.0), 34.0), &["None", "Small", "Medium", "Large"], cur) {
            self.setup.gap = GAPS[i];
            changed = true;
        }
        if changed && self.drag.is_none() {
            self.store(sh);
        }
        ui.text(rect(a.x, y + canvas.h + 16.0, a.w, 20.0), "Drag a line to resize. Drag from one zone to another to join them. Point at a zone to split or remove it.", 12.5, false, t.muted, Align::Left);
        y += canvas.h.max(190.0) + 52.0;

        // --- arrangements ---
        ui.text(rect(a.x, y, a.w, 24.0), "Saved arrangements", 15.0, true, t.text, Align::Left);
        let hint = "Where all your windows are now, to bring back later. Ctrl+Alt+Shift+Z restores the first one.";
        ui.text(rect(a.x, y + 22.0, a.w, 20.0), hint, 12.5, false, t.muted, Align::Left);
        y += 50.0;
        // Text boxes are real windows and cannot be clipped by us: leave it out when it scrolled away.
        let seen = y > a.y - 20.0 && y < a.y + a.h - 20.0;
        let name = if seen { ui.edit(NAME, rect(a.x, y, 240.0, 36.0), "Name, for example Work", 13.5) } else { String::new() };
        let label = "Save current windows";
        let bw = ui.fit(label, false);
        if ui.button(rect(a.x + 250.0, y, bw, 36.0), label, true, seen) {
            let name = match name.trim() {
                "" => (1..).map(|i| format!("Arrangement {i}")).find(|n| self.saved.iter().all(|s| s.name != *n)).unwrap(),
                n => n.chars().take(40).collect(),
            };
            let new = place::capture(&name);
            if new.windows.is_empty() {
                sh.say("There are no open windows to save.");
            } else {
                let done = format!("{name}: {} saved.", place::count(new.windows.len()));
                self.saved.retain(|s| s.name != name);
                self.saved.insert(0, new);
                self.saved.truncate(KEEP);
                ui.set_edit(NAME, "");
                self.store_saved(sh, done);
            }
            ui.redraw();
        }
        y += 46.0;
        let mut drop = None;
        for (i, s) in self.saved.iter().enumerate() {
            let r = rect(a.x, y + i as f32 * 42.0, a.w.min(680.0), 38.0);
            ui.fill(r, 8.0, t.card);
            ui.frame(r, 8.0, t.line, 1.0);
            ui.text(rect(r.x + 14.0, r.y, r.w - 320.0, r.h), &s.name, 13.5, true, t.text, Align::Left);
            ui.text(rect(r.x + r.w - 300.0, r.y, 100.0, r.h), &place::count(s.windows.len()), 12.5, false, t.muted, Align::Right);
            if ui.button(rect(r.x + r.w - 184.0, r.y + 5.0, 86.0, 28.0), "Restore", false, true) {
                let (s, tx) = (s.clone(), self.news.0.clone());
                spawn(move || {
                    let _ = tx.send(place::report(&s));
                    agent::reload();
                    wake();
                });
            }
            if ui.button(rect(r.x + r.w - 90.0, r.y + 5.0, 78.0, 28.0), "Delete", false, true) {
                drop = Some(i);
            }
        }
        if let Some(i) = drop {
            let gone = self.saved.remove(i);
            self.store_saved(sh, format!("{} deleted", gone.name));
            ui.redraw();
        }
    }
}
