// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
use super::{ui::*, *};
use crate::config;
use crate::proto::{Clip, Side};
use std::sync::mpsc::{channel, Receiver, Sender};

const KEY: u32 = 300;
const MB: u32 = 301;
const IP: u32 = 302;
const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

pub struct Settings {
    /// What the page shows; becomes real with Save.
    draft: Option<Config>,
    fill: bool,
    scroll: f32,
    working: bool,
    done: (Sender<Result<(), String>>, Receiver<Result<(), String>>),
    problem: Option<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Settings { draft: None, fill: false, scroll: 0.0, working: false, done: channel(), problem: None }
    }
}

/// Puts new settings to work. Needs a restart of the agent unless only simple options changed.
fn apply(c: Config, old: Config, user: String, installed: bool) -> std::io::Result<()> {
    let same_link = config::normalize_key(&c.key) == config::normalize_key(&old.key) && c.peer_ip == old.peer_ip && c.port == old.port;
    if installed && same_link && agent::status_bits().is_some() {
        c.save()?;
        agent::reload();
        return Ok(());
    }
    // Stop first: a running agent may save its own copy of the settings.
    install::stop_agent();
    c.save()?;
    if installed { install::start_agent() } else { install::install(&user) }
}

impl Page for Settings {
    fn id(&self) -> &'static str {
        "settings"
    }
    fn title(&self) -> &'static str {
        "Settings"
    }
    fn icon(&self) -> &'static str {
        icons::SETTINGS
    }
    fn busy(&self) -> bool {
        self.working
    }
    fn enter(&mut self, _: &mut Ui, sh: &mut Shared) {
        if !self.working {
            sh.reload_if_saved();
            self.draft = Some(sh.cfg.clone());
            self.fill = true;
            self.problem = None;
        }
    }
    fn draw(&mut self, ui: &mut Ui, sh: &mut Shared, a: Rect) {
        let t = ui.t;
        while let Ok(r) = self.done.1.try_recv() {
            self.working = false;
            match r {
                Ok(()) => {
                    let first = !sh.paired;
                    sh.installed = true;
                    sh.reload();
                    sh.say(if first { "EdgeHop is running. Now do the same on the other PC, with the same code." } else { "Saved" });
                    sh.goto = Some("home");
                }
                Err(e) => self.problem = Some(e),
            }
        }
        let Some(mut c) = self.draft.take() else { return };
        const HEIGHT: f32 = 560.0;
        let max = (HEIGHT - a.h).max(0.0);
        if ui.over(a) {
            self.scroll -= ui.ev.wheel * 60.0;
        }
        self.scroll = self.scroll.clamp(0.0, max);
        let x = a.x;
        let w = a.w.min(680.0);
        let mut y = heading(ui, rect(a.x, a.y - self.scroll, a.w, 60.0), "Settings", if sh.paired { "Pairing, position and permissions" } else { "Set up both PCs once; after that they find each other." });
        let label = |ui: &mut Ui, y: f32, s: &str| ui.text(rect(x, y, w, 22.0), s, 13.5, true, t.text, Align::Left);
        // Text boxes are real windows and cannot be clipped by us: leave out those that scrolled away.
        let seen = |y: f32| y > a.y - 30.0 && y < a.y + a.h - 10.0;

        label(ui, y, "Pairing code");
        let mut code = c.key.clone();
        if seen(y) {
            code = ui.edit(KEY, rect(x, y + 26.0, 330.0, 38.0), "XXXX-XXXX-XXXX-XXXX-XXXX", 15.0);
        }
        if ui.button(rect(x + 342.0, y + 26.0, 130.0, 38.0), "Create new code", !sh.paired, true) {
            code = config::new_key();
            ui.set_edit(KEY, &code);
        }
        if ui.button(rect(x + 482.0, y + 26.0, 70.0, 38.0), "Copy", false, !code.trim().is_empty()) {
            let text = code.clone();
            ui.after.push(Box::new(move |h| {
                super::super::clip::write(h, &super::super::clip::Set::Data(Clip::Text { text, html: vec![], rtf: vec![] }));
            }));
            sh.say("Copied. Keep it as secret as a password.");
        }
        ui.text(rect(x, y + 66.0, w, 20.0), "Create it on the first PC, then type the same code on the second.", 12.5, false, t.muted, Align::Left);
        y += 104.0;

        label(ui, y, "Where is the other PC?");
        let cur = SIDES.iter().position(|s| *s == c.side).unwrap_or(1);
        if let Some(i) = ui.choice(rect(x, y + 26.0, 400.0, 38.0), &["Left", "Right", "Above", "Below"], cur) {
            c.side = SIDES[i];
            c.side_ts = crate::files::now();
        }
        y += 84.0;

        label(ui, y, "What the other PC may do here");
        let mut row = |i: f32, s: &str, on: bool| {
            let r = rect(x, y + 26.0 + i * 34.0, w, 32.0);
            ui.text(r, s, 13.5, false, t.text, Align::Left);
            ui.toggle(r, on)
        };
        c.sync_clipboard ^= row(0.0, "Share the clipboard: text, pictures and copied files", c.sync_clipboard);
        c.allow_files ^= row(1.0, "Browse, search, read and change files", c.allow_files);
        c.allow_shell ^= row(2.0, "Open a terminal with administrator rights", c.allow_shell);
        y += 146.0;

        if seen(y) {
            ui.text(rect(x, y, w - 130.0, 34.0), "Bring copied files over by themselves up to (MB)", 13.5, false, t.text, Align::Left);
            let mb = ui.edit(MB, rect(x + w - 120.0, y, 120.0, 34.0), "200", 13.5);
            if !self.fill {
                c.auto_files_mb = mb.trim().parse().unwrap_or(c.auto_files_mb);
            }
        }
        let mut ip = c.peer_ip.clone();
        if seen(y + 42.0) {
            ui.text(rect(x, y + 42.0, w - 170.0, 34.0), "Address of the other PC, only if it is not found", 13.5, false, t.text, Align::Left);
            ip = ui.edit(IP, rect(x + w - 160.0, y + 42.0, 160.0, 34.0), "192.168.0.12", 13.5);
        }
        y += 92.0;
        if std::mem::take(&mut self.fill) {
            ui.set_edit(KEY, &config::pretty_key(&config::normalize_key(&c.key).unwrap_or_default()));
            ui.set_edit(MB, &c.auto_files_mb.to_string());
            ui.set_edit(IP, &c.peer_ip);
            ui.redraw();
        } else {
            c.key = code;
            c.peer_ip = ip.trim().into();
        }

        let name = if self.working { "Setting up..." } else if !sh.installed { "Save and start" } else { "Save changes" };
        let bw = ui.fit(name, false) + 16.0;
        if ui.button(rect(x, y, bw, 38.0), name, true, !self.working) {
            self.problem = None;
            if config::normalize_key(&c.key).is_none() {
                self.problem = Some("The pairing code needs 20 letters and digits. Create one here, or type the one from the other PC.".into());
            } else if !c.peer_ip.is_empty() && c.peer_ip.parse::<std::net::Ipv4Addr>().is_err() {
                self.problem = Some("The address should look like 192.168.0.12, or be empty.".into());
            } else {
                self.working = true;
                let mut n = c.clone();
                n.key = config::normalize_key(&c.key).unwrap();
                if n.side_ts == 0 {
                    n.side_ts = crate::files::now();
                }
                let (old, user, installed, tx) = (sh.cfg.clone(), sh.user.clone(), sh.installed, self.done.0.clone());
                spawn(move || {
                    let _ = tx.send(apply(n, old, user, installed).map_err(|e| e.to_string()));
                    wake();
                });
            }
            ui.redraw();
        }
        if let Some(p) = self.problem.clone() {
            ui.para(rect(x + bw + 16.0, y + 1.0, (a.w - bw - 16.0).max(200.0), 60.0), &p, 13.0, t.hop);
        } else {
            ui.text(rect(x + bw + 16.0, y, 440.0, 38.0), concat!("EdgeHop ", env!("CARGO_PKG_VERSION"), "  \u{b7}  \u{a9} 2026-2027 Md. Rifat Sheikh"), 12.5, false, t.muted, Align::Left);
        }
        self.draft = Some(c);
    }
}
