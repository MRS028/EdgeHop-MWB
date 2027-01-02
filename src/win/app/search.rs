// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds files by name while you type, on this PC or the other one.
use super::{ui::*, *};
use crate::proto::{Answer, Ask, Hit, Open};
use crate::win::{clip, usn};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};

const BOX: u32 = 100;
const ROW: f32 = 30.0;

enum Job {
    Find { remote: bool, text: String },
    /// Size and date of these rows (this PC only).
    Details(Vec<(usize, Hit)>),
}
enum News {
    Answer { remote: bool, text: String, a: Answer },
    Details(Vec<(usize, Hit)>),
}

pub struct Search {
    jobs: Sender<Job>,
    news: Receiver<News>,
    remote: bool,
    asked: Option<(bool, String)>,
    answer: Answer,
    shown: String,
    waiting: bool,
    list: List,
    grab: bool,
}
impl Default for Search {
    fn default() -> Self {
        let (jobs, r) = channel();
        let (s, news) = channel();
        spawn(move || work(r, s));
        Search { jobs, news, remote: false, asked: None, answer: Answer::default(), shown: String::new(), waiting: false, list: List::default(), grab: false }
    }
}

fn ask_other(link: &mut Option<(crate::net::Tx, crate::net::Rx)>, text: &str) -> std::io::Result<Answer> {
    if link.is_none() {
        let (mut tx, rx) = agent::dial_peer(&Config::load()?)?;
        tx.send(&Open::Search)?;
        *link = Some((tx, rx));
    }
    let (tx, rx) = link.as_mut().unwrap();
    tx.send(&Ask { text: text.into() })?;
    rx.recv()
}

fn work(jobs: Receiver<Job>, news: Sender<News>) {
    let mut link = None;
    let mut last: Option<String> = None;
    loop {
        let mut job = match jobs.recv_timeout(Duration::from_secs(2)) {
            Ok(j) => j,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(_) => {
                // Keep the shown results true while files come and go.
                if let Some(text) = last.clone().filter(|t| !t.is_empty()) {
                    let mut i = usn::shared();
                    if i.refresh() {
                        let a = i.answer(&text);
                        let _ = news.send(News::Answer { remote: false, text, a });
                        wake();
                    }
                }
                continue;
            }
        };
        // Only the newest question matters when typing is faster than searching.
        while let Ok(j) = jobs.try_recv() {
            job = j;
        }
        let n = match job {
            Job::Find { remote, text } => {
                let a = if remote {
                    let r = ask_other(&mut link, &text);
                    r.unwrap_or_else(|e| {
                        link = None;
                        Answer { error: Some(e.to_string()), ..Default::default() }
                    })
                } else {
                    usn::shared().answer(&text)
                };
                last = (!remote).then(|| text.clone());
                News::Answer { remote, text, a }
            }
            Job::Details(mut v) => {
                v.iter_mut().for_each(|(_, h)| usn::details(h));
                News::Details(v)
            }
        };
        let _ = news.send(n);
        wake();
    }
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            o.push(',');
        }
        o.push(c);
    }
    o
}
/// Where the first search word sits in the name, in UTF-16 units.
fn mark(name: &str, text: &str) -> Option<(u32, u32)> {
    let low = name.to_lowercase();
    if low.len() != name.len() {
        return None;
    }
    let w = text.split_whitespace().map(|w| w.trim_matches(['*', '"']).to_lowercase()).find(|w| !w.is_empty() && !w.contains([':', '\\']))?;
    let i = low.find(&w)?;
    let units = |s: &str| s.encode_utf16().count() as u32;
    Some((units(name.get(..i)?), units(name.get(i..i + w.len())?)))
}

impl Search {
    fn path(&self, i: usize) -> Option<String> {
        self.answer.hits.get(i).map(|h| format!("{}\\{}", h.folder.trim_end_matches('\\'), h.name))
    }
    fn open(&self, sh: &mut Shared, i: usize, folder: bool) {
        let (Some(p), Some(h)) = (self.path(i), self.answer.hits.get(i)) else { return };
        if self.remote {
            files::show_folder(if h.dir && !folder { p } else { h.folder.clone() });
            sh.goto = Some("files");
        } else if folder {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{p}\"")).spawn();
        } else {
            open_normal(std::path::Path::new(&p));
        }
    }
}

impl Page for Search {
    fn id(&self) -> &'static str {
        "search"
    }
    fn title(&self) -> &'static str {
        "Search"
    }
    fn icon(&self) -> &'static str {
        icons::SEARCH
    }
    fn enter(&mut self, _: &mut Ui, _: &mut Shared) {
        self.grab = true;
        if self.asked.is_none() {
            // Load the file list now, so the first letter already answers at once.
            self.asked = Some((false, String::new()));
            self.waiting = true;
            let _ = self.jobs.send(Job::Find { remote: false, text: String::new() });
        }
    }
    fn draw(&mut self, ui: &mut Ui, sh: &mut Shared, a: Rect) {
        let t = ui.t;
        let other = if sh.peer.is_empty() { "Other PC".to_string() } else { sh.peer.clone() };
        let sw = 250.0;
        let text = ui.edit(BOX, rect(a.x, a.y, a.w - sw - 12.0, 42.0), "Type part of a file name", 16.0);
        if let Some(i) = ui.choice(rect(a.x + a.w - sw, a.y, sw, 42.0), &["This PC", &other], self.remote as usize) {
            self.remote = i == 1;
            self.grab = true;
        }
        if std::mem::take(&mut self.grab) {
            ui.focus(BOX);
        }
        let text = text.trim().to_string();
        if self.asked.as_ref().is_none_or(|q| *q != (self.remote, text.clone())) {
            self.asked = Some((self.remote, text.clone()));
            self.waiting = true;
            let _ = self.jobs.send(Job::Find { remote: self.remote, text: text.clone() });
        }
        while let Ok(n) = self.news.try_recv() {
            match n {
                News::Answer { remote, text, a } => {
                    // An older answer is still worth showing until the newest one is there.
                    if remote == self.remote {
                        if self.shown != text {
                            self.list.reset();
                        }
                        self.waiting = self.asked != Some((remote, text.clone()));
                        self.shown = text;
                        self.answer = a;
                    }
                }
                News::Details(v) => {
                    for (i, h) in v {
                        if let Some(x) = self.answer.hits.get_mut(i).filter(|x| x.name == h.name && x.folder == h.folder) {
                            *x = h;
                        }
                    }
                }
            }
        }
        let y = a.y + 54.0;
        let body = rect(a.x, y + 26.0, a.w, a.h - 80.0 - 26.0);
        if let Some(e) = self.answer.error.clone().filter(|_| self.remote) {
            ui.para(rect(a.x, y + 20.0, a.w, 60.0), &format!("{other} could not be searched: {e}"), 14.0, t.text);
            return;
        }
        if text.is_empty() {
            let n = self.answer.files;
            let first = if self.waiting && n == 0 { "Reading the list of files. The first time takes a few seconds.".to_string() } else { format!("{} files and folders are ready to search.", thousands(n)) };
            ui.text(rect(a.x, y + 14.0, a.w, 24.0), &first, 14.5, true, t.text, Align::Left);
            for (i, (k, d)) in [("report 2026", "names with both words"), ("*.pdf", "one kind of file, also ext:jpg;png"), ("folder: photos", "only folders, or file: for only files"),
                ("projects\\", "everything below a folder")].iter().enumerate() {
                let ry = y + 52.0 + i as f32 * 28.0;
                ui.text(rect(a.x, ry, 150.0, 24.0), k, 13.5, true, t.accent, Align::Left);
                ui.text(rect(a.x + 156.0, ry, a.w - 156.0, 24.0), d, 13.5, false, t.muted, Align::Left);
            }
            return;
        }
        // columns
        let (cs, cd) = (84.0, 134.0);
        let rest = a.w - cs - cd - 24.0;
        let cn = rest * 0.45;
        let xs = [a.x + 38.0, a.x + cn + 8.0, a.x + rest, a.x + rest + cs + 12.0];
        for (x, w, s, al) in [(xs[0], 100.0, "Name", Align::Left), (xs[1], 100.0, "Folder", Align::Left), (xs[2], cs, "Size", Align::Right), (xs[3], cd, "Changed", Align::Left)] {
            ui.text(rect(x, y, w, 22.0), s, 12.0, false, t.muted, al);
        }
        let Search { list, answer, shown, .. } = self;
        let out = list.show(ui, body, answer.hits.len(), ROW, false, true, |ui, i, r, _| {
            let h = &answer.hits[i];
            ui.icon(if h.dir { icons::FOLDER } else { icons::FILE }, r.x + 10.0, r.y + 6.0, 18.0, if h.dir { t.hop } else { t.muted });
            ui.text_marked(rect(xs[0], r.y, cn - 40.0, r.h), &h.name, 13.5, false, t.text, Align::Left, mark(&h.name, shown));
            ui.text(rect(xs[1], r.y, rest - cn - 16.0, r.h), &h.folder, 12.5, false, t.muted, Align::Left);
            if h.mtime > 0 {
                if !h.dir {
                    ui.text(rect(xs[2], r.y, cs, r.h), &agent::human(h.size), 12.5, false, t.muted, Align::Right);
                }
                ui.text(rect(xs[3], r.y, cd, r.h), &when(h.mtime), 12.5, false, t.muted, Align::Left);
            }
        });
        if !self.remote {
            let need: Vec<(usize, Hit)> = out.visible.clone().filter(|i| self.answer.hits[*i].mtime == 0).map(|i| (i, self.answer.hits[i].clone())).collect();
            if !need.is_empty() && !self.waiting {
                // A file without a readable date must not be asked for again and again.
                need.iter().for_each(|(i, _)| self.answer.hits[*i].mtime = -1);
                let _ = self.jobs.send(Job::Details(need));
            }
        }
        let foot = if self.waiting && self.answer.files == 0 { "Reading the list of files...".to_string() } else {
            let n = self.answer.total;
            let some = if n as usize > self.answer.hits.len() { format!(", showing the best {}", thousands(self.answer.hits.len() as u64)) } else { String::new() };
            format!("{} found{some}  ·  {:.0} ms  ·  {} files searched", thousands(n), self.answer.ms.max(1.0), thousands(self.answer.files))
        };
        ui.text(rect(a.x, a.y + a.h - 20.0, a.w, 20.0), &foot, 12.0, false, t.muted, Align::Left);
        if let Some(i) = out.open {
            self.open(sh, i, false);
        } else if ui.ev.key == VK_RETURN {
            let i = self.list.sel.first().copied().unwrap_or(0);
            self.open(sh, i, ui.ev.ctrl);
        }
        if ui.ev.key == VK_ESCAPE {
            ui.set_edit(BOX, "");
            ui.redraw();
        }
        if out.menu {
            let Some((i, p)) = self.list.sel.first().and_then(|i| Some((*i, self.path(*i)?))) else { return };
            let h = self.answer.hits[i].clone();
            let remote = self.remote;
            ui.after.push(Box::new(move |w| {
                let items: &[&str] = if remote { &["Show in Files", "Copy path"] } else { &["Open", "Show in folder", "", "Copy file", "Copy path"] };
                let choice = popup(w, items).map(|i| items[i]);
                let set = |s: clip::Set| { clip::write(w, &s); };
                match choice {
                    Some("Open") => open_normal(std::path::Path::new(&p)),
                    Some("Show in folder") => {
                        use std::os::windows::process::CommandExt;
                        let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{p}\"")).spawn();
                    }
                    Some("Copy file") => set(clip::Set::Files(vec![p.into()])),
                    Some("Copy path") => set(clip::Set::Data(crate::proto::Clip::Text { text: p, html: vec![], rtf: vec![] })),
                    Some(_) => {
                        files::show_folder(h.folder);
                        with(|a| a.go("files"));
                    }
                    None => {}
                }
            }));
        }
    }
}
