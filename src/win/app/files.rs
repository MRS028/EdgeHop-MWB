// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! The other PC's files.
use super::{ui::*, *};
use crate::files::{Progress, Session};
use crate::proto::*;
use crate::win::drag;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::SystemTime;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Controls::Dialogs::*;

const ADDR: u32 = 200;
const NAME: u32 = 201;
const ROW: f32 = 30.0;
static PROGRESS: Progress = Progress { total: AtomicU64::new(0), done: AtomicU64::new(0), cancel: AtomicBool::new(false) };
/// Folder another page wants to see here.
static WANTED: Mutex<Option<String>> = Mutex::new(None);
pub fn show_folder(p: String) {
    *WANTED.lock().unwrap() = Some(p);
}

enum Job {
    List(String),
    Do(Req, String),
    Get { paths: Vec<String>, into: PathBuf },
    Put { local: Vec<String>, dir: String },
    Edit(String),
}
enum News {
    Listed(String, Vec<Entry>),
    /// Message, and the folder to show again.
    Ok(String, Option<String>),
    Err(String),
    Start(Job),
    Note(String),
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.into() } else { format!("{}\\{name}", dir.trim_end_matches('\\')) }
}
fn parent(p: &str) -> String {
    let t = p.trim_end_matches('\\');
    match t.rfind('\\') {
        None => String::new(),
        Some(2) if t.as_bytes()[1] == b':' => t[..3].into(),
        Some(i) => t[..i].into(),
    }
}

// ---- worker: owns the connection ----

struct Edited {
    remote: String,
    local: PathBuf,
    seen: Option<SystemTime>,
}
fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}
fn connect() -> io::Result<Session> {
    let (mut tx, rx) = agent::dial_peer(&Config::load()?)?;
    tx.send(&Open::Files)?;
    Ok(Session { tx, rx })
}
/// Runs on the open session. After any error the session is dropped, since it may be mid-transfer.
fn run<T>(s: &mut Option<Session>, f: impl FnOnce(&mut Session) -> io::Result<T>) -> io::Result<T> {
    let mut cur = match s.take() {
        Some(s) => s,
        None => connect()?,
    };
    let r = f(&mut cur);
    if r.is_ok() {
        *s = Some(cur);
    }
    r
}
fn save_edits(s: &mut Option<Session>, edits: &mut [Edited], say: &dyn Fn(News)) {
    for e in edits {
        let now = modified(&e.local);
        if now.is_none() || now == e.seen {
            continue;
        }
        std::thread::sleep(Duration::from_millis(300)); // let the editor finish writing
        e.seen = modified(&e.local);
        match run(s, |s| s.put(&[e.local.to_string_lossy().into()], &parent(&e.remote), true, &PROGRESS)) {
            Ok(()) => say(News::Note(format!("Saved to the other PC: {}", e.remote))),
            Err(x) => say(News::Err(format!("{} could not be saved on the other PC: {x}\n\nYour edited copy is here:\n{}\nSaving it again will retry.", e.remote, e.local.display()))),
        }
    }
}
fn work(jobs: Receiver<Job>, news: Sender<News>) {
    let mut s: Option<Session> = None;
    let mut edits: Vec<Edited> = vec![];
    let say = |n: News| {
        let _ = news.send(n);
        wake();
    };
    loop {
        let job = if edits.is_empty() {
            match jobs.recv() {
                Ok(j) => j,
                Err(_) => return,
            }
        } else {
            match jobs.recv_timeout(Duration::from_secs(1)) {
                Ok(j) => j,
                Err(RecvTimeoutError::Disconnected) => return,
                Err(_) => {
                    save_edits(&mut s, &mut edits, &say);
                    continue;
                }
            }
        };
        PROGRESS.reset();
        // An idle connection may have died with a restart of the other PC: listing is safe to try twice.
        let r = match job {
            Job::List(d) => run(&mut s, |s| s.list(&d)).or_else(|_| run(&mut s, |s| s.list(&d))).map(|v| News::Listed(d, v)),
            Job::Do(r, dir) => run(&mut s, |s| s.simple(&r)).map(|_| News::Ok(String::new(), Some(dir))),
            Job::Get { paths, into } => run(&mut s, |s| s.get(paths, &into, false, &PROGRESS)).map(|(_, bad)| {
                if bad.is_empty() { News::Ok(format!("Downloaded to {}", into.display()), None) } else { News::Err(format!("Some files failed:\n{}", bad.join("\n"))) }
            }),
            Job::Put { local, dir } => run(&mut s, |s| s.put(&local, &dir, false, &PROGRESS)).map(|_| News::Ok("Upload finished".into(), Some(dir))),
            Job::Edit(remote) => {
                let into = scratch().join("edit").join(format!("{}-{}", crate::files::now(), edits.len()));
                run(&mut s, |s| s.get(vec![remote.clone()], &into, false, &PROGRESS)).and_then(|(v, bad)| {
                    if !bad.is_empty() {
                        return Err(crate::net::err(bad.join("\n")));
                    }
                    let local = v.into_iter().next().ok_or_else(|| crate::net::err("nothing received"))?;
                    open_normal(&local);
                    edits.push(Edited { remote, seen: modified(&local), local });
                    Ok(News::Ok("Opened. Saving writes it back while EdgeHop stays open.".into(), None))
                })
            }
        };
        say(r.unwrap_or_else(|e| News::Err(e.to_string())));
    }
}

// ---- page ----

pub struct Files {
    jobs: Sender<Job>,
    news: Receiver<News>,
    tell: Sender<News>,
    dir: String,
    rows: Vec<Entry>,
    list: List,
    busy: Option<Instant>,
    listed: bool,
    error: Option<String>,
    renaming: Option<usize>,
    grab_name: bool,
    dragging: bool,
}
impl Default for Files {
    fn default() -> Self {
        let (jobs, r) = channel();
        let (tell, news) = channel();
        let t = tell.clone();
        spawn(move || work(r, t));
        Files { jobs, news, tell, dir: String::new(), rows: vec![], list: List::default(), busy: None, listed: false, error: None, renaming: None, grab_name: false, dragging: false }
    }
}

impl Files {
    fn start(&mut self, sh: &mut Shared, j: Job) {
        if self.busy.is_some() {
            sh.say("Please wait for the current transfer, or cancel it.");
            return;
        }
        self.busy = Some(Instant::now());
        self.error = None;
        let _ = self.jobs.send(j);
    }
    fn picked(&self) -> Vec<(String, Entry)> {
        self.list.sel.iter().filter_map(|i| self.rows.get(*i)).map(|e| (join(&self.dir, &e.name), e.clone())).collect()
    }
    fn open(&mut self, sh: &mut Shared, i: usize) {
        if let Some(e) = self.rows.get(i) {
            let p = join(&self.dir, &e.name);
            let j = if e.dir { Job::List(p) } else { Job::Edit(p) };
            self.start(sh, j);
        }
    }
    fn hear(&mut self, ui: &mut Ui, sh: &mut Shared) {
        while let Ok(n) = self.news.try_recv() {
            if !matches!(n, News::Start(_) | News::Note(_)) {
                self.busy = None;
            }
            match n {
                News::Listed(d, v) => {
                    if d != self.dir {
                        self.list.reset();
                    } else {
                        self.list.sel.clear();
                    }
                    ui.set_edit(ADDR, if d.is_empty() { "This PC" } else { &d });
                    (self.dir, self.rows, self.listed, self.renaming) = (d, v, true, None);
                }
                News::Ok(s, again) => {
                    if !s.is_empty() {
                        sh.say(s);
                    }
                    if let Some(d) = again {
                        self.start(sh, Job::List(d));
                    }
                }
                News::Err(e) if e.contains("cancelled") => sh.say("Cancelled"),
                News::Err(e) if !self.listed => self.error = Some(e),
                News::Err(e) => ui.after.push(Box::new(move |h| {
                    message(h, &e, MB_ICONWARNING);
                })),
                News::Start(j) => self.start(sh, j),
                News::Note(s) => sh.say(s),
            }
        }
    }
    fn command(&mut self, ui: &mut Ui, sh: &mut Shared, what: &str) {
        let sel = self.picked();
        let paths: Vec<String> = sel.iter().map(|s| s.0.clone()).collect();
        let (tell, dir) = (self.tell.clone(), self.dir.clone());
        match what {
            "Open" => {
                if let Some(i) = self.list.sel.first().copied() {
                    self.open(sh, i);
                }
            }
            "Download" => ui.after.push(Box::new(move |h| {
                if let Some(into) = choose_folder(h) {
                    let _ = tell.send(News::Start(Job::Get { paths, into }));
                }
            })),
            "Upload" => ui.after.push(Box::new(move |h| {
                let local = choose_files(h);
                if !local.is_empty() {
                    let _ = tell.send(News::Start(Job::Put { local, dir }));
                }
            })),
            "New folder" => {
                let taken: Vec<String> = self.rows.iter().map(|e| e.name.to_lowercase()).collect();
                let name = (1..).map(|i| if i == 1 { "New folder".to_string() } else { format!("New folder ({i})") })
                    .find(|n| !taken.contains(&n.to_lowercase())).unwrap();
                self.start(sh, Job::Do(Req::Mkdir(join(&dir, &name)), dir));
            }
            "Rename" => {
                self.renaming = self.list.sel.first().copied();
                self.grab_name = true;
                ui.redraw();
            }
            "Delete" => {
                let what = if sel.len() == 1 { sel[0].1.name.clone() } else { format!("{} items", sel.len()) };
                ui.after.push(Box::new(move |h| {
                    if message(h, &format!("Move {what} to the Recycle Bin on the other PC?"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES {
                        let _ = tell.send(News::Start(Job::Do(Req::Delete(paths), dir)));
                    }
                }));
            }
            _ => {}
        }
    }
}

fn choose_folder(h: HWND) -> Option<PathBuf> {
    unsafe {
        let title = wide("Where should the files go on this PC?");
        let mut b: BROWSEINFOW = std::mem::zeroed();
        b.hwndOwner = h;
        b.lpszTitle = title.as_ptr();
        b.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        let id = SHBrowseForFolderW(&b);
        if id.is_null() {
            return None;
        }
        let mut p = [0u16; 260];
        let ok = SHGetPathFromIDListW(id, p.as_mut_ptr());
        CoTaskMemFree(id as _);
        (ok != 0).then(|| from_wide(&p).into())
    }
}
fn choose_files(h: HWND) -> Vec<String> {
    let mut b = vec![0u16; 65536];
    let filter: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
    unsafe {
        let mut o: OPENFILENAMEW = std::mem::zeroed();
        o.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        o.hwndOwner = h;
        o.lpstrFilter = filter.as_ptr();
        o.lpstrFile = b.as_mut_ptr();
        o.nMaxFile = b.len() as u32;
        o.Flags = OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY;
        if GetOpenFileNameW(&mut o) == 0 {
            return vec![];
        }
    }
    let parts: Vec<String> = b.split(|c| *c == 0).take_while(|p| !p.is_empty()).map(String::from_utf16_lossy).collect();
    if parts.len() == 1 { parts } else { parts[1..].iter().map(|n| join(&parts[0], n)).collect() }
}

impl Page for Files {
    fn id(&self) -> &'static str {
        "files"
    }
    fn title(&self) -> &'static str {
        "Files"
    }
    fn icon(&self) -> &'static str {
        icons::FOLDER
    }
    fn busy(&self) -> bool {
        self.busy.is_some()
    }
    fn enter(&mut self, _: &mut Ui, sh: &mut Shared) {
        let want = WANTED.lock().unwrap().take();
        if self.busy.is_none() && (want.is_some() || !self.listed) {
            self.start(sh, Job::List(want.unwrap_or_default()));
        }
    }
    fn dropped(&mut self, sh: &mut Shared, files: Vec<String>) {
        if self.dir.is_empty() {
            sh.say("Open a drive or folder first.");
        } else {
            let dir = self.dir.clone();
            self.start(sh, Job::Put { local: files, dir });
        }
    }
    fn draw(&mut self, ui: &mut Ui, sh: &mut Shared, a: Rect) {
        let t = ui.t;
        self.hear(ui, sh);
        let y = heading(ui, a, &format!("Files on {}", if sh.peer.is_empty() { "the other PC" } else { &sh.peer }), "Drag files in to upload. Drag them out to a folder or the desktop to download.");
        if let Some(e) = self.error.clone().filter(|_| !self.listed) {
            let hh = ui.para(rect(a.x, y, a.w.min(560.0), 120.0), &e, 14.0, t.text);
            if ui.button(rect(a.x, y + hh + 16.0, 110.0, 34.0), "Try again", true, self.busy.is_none()) {
                self.start(sh, Job::List(String::new()));
            }
            return;
        }
        // address
        let typed = ui.edit(ADDR, rect(a.x + 84.0, y, a.w - 84.0, 36.0), "Folder on the other PC", 13.5);
        let addr_focus = ui.focused(ADDR);
        if ui.icon_button(rect(a.x, y, 36.0, 36.0), Some(icons::UP), "", false, !self.dir.is_empty()) {
            let p = parent(&self.dir);
            self.start(sh, Job::List(p));
        }
        if ui.icon_button(rect(a.x + 42.0, y, 36.0, 36.0), Some(icons::REFRESH), "", false, self.listed) || ui.ev.key == VK_F5 {
            let d = self.dir.clone();
            self.start(sh, Job::List(d));
        }
        // actions
        let y = y + 46.0;
        let n = self.list.sel.len();
        let inside = !self.dir.is_empty();
        let mut x = a.x;
        for (label, icon, on) in [("Upload", Some(icons::UPLOAD), inside), ("Download", Some(icons::DOWN), n > 0), ("New folder", None, inside),
            ("Rename", None, n == 1 && inside), ("Delete", None, n > 0 && inside)] {
            let w = ui.fit(label, icon.is_some());
            if ui.icon_button(rect(x, y, w, 32.0), icon, label, false, on) {
                self.command(ui, sh, label);
            }
            x += w + 8.0;
        }
        // list
        let y = y + 42.0;
        let (cs, cd) = (90.0, 140.0);
        let cn = a.w - cs - cd - 24.0;
        for (x, w, s, al) in [(a.x + 38.0, 200.0, "Name", Align::Left), (a.x + cn, cs, "Size", Align::Right), (a.x + cn + cs + 12.0, cd, "Changed", Align::Left)] {
            ui.text(rect(x, y, w, 22.0), s, 12.0, false, t.muted, al);
        }
        let body = rect(a.x, y + 24.0, a.w, a.h - (y + 24.0 - a.y) - 26.0);
        let keys = !addr_focus && self.renaming.is_none();
        let Files { list, rows, dir, renaming, grab_name, .. } = self;
        let mut new_name = None;
        let out = list.show(ui, body, rows.len(), ROW, true, keys, |ui, i, r, _| {
            let e = &rows[i];
            let icon = if dir.is_empty() { icons::DRIVE } else if e.dir { icons::FOLDER } else { icons::FILE };
            ui.icon(icon, r.x + 10.0, r.y + 6.0, 18.0, if e.dir { t.hop } else { t.muted });
            let nr = rect(r.x + 38.0, r.y, cn - 50.0, r.h);
            if *renaming == Some(i) {
                let s = ui.edit(NAME, rect(r.x + 28.0, r.y, cn - 60.0, r.h), "", 13.5);
                if std::mem::take(grab_name) {
                    ui.set_edit(NAME, &e.name);
                    ui.focus(NAME);
                } else {
                    new_name = Some(s);
                }
            } else {
                ui.text(nr, &e.name, 13.5, false, t.text, Align::Left);
            }
            if !e.dir {
                ui.text(rect(r.x + cn, r.y, cs, r.h), &agent::human(e.size), 12.5, false, t.muted, Align::Right);
            }
            ui.text(rect(r.x + cn + cs + 12.0, r.y, cd, r.h), &when(e.mtime), 12.5, false, t.muted, Align::Left);
        });
        if self.listed && self.rows.is_empty() && self.busy.is_none() {
            ui.text(rect(a.x, body.y + 10.0, a.w, 24.0), "This folder is empty.", 13.5, false, t.muted, Align::Left);
        }
        // status line
        let foot = rect(a.x, a.y + a.h - 20.0, a.w, 20.0);
        let total = PROGRESS.total.load(SeqCst);
        match self.busy {
            Some(since) if total > 0 => {
                let done = PROGRESS.done.load(SeqCst);
                let speed = done / since.elapsed().as_secs().max(1);
                let bar = rect(a.x, foot.y + 7.0, 220.0, 6.0);
                ui.fill(bar, 3.0, t.line);
                ui.fill(Rect { w: bar.w * (done as f32 / total as f32).min(1.0), ..bar }, 3.0, t.accent);
                ui.text(rect(a.x + 234.0, foot.y, a.w - 330.0, 20.0), &format!("{} of {}  ·  {}/s", agent::human(done), agent::human(total), agent::human(speed)), 12.0, false, t.muted, Align::Left);
                if ui.button(rect(a.x + a.w - 80.0, foot.y - 6.0, 80.0, 28.0), "Cancel", false, true) {
                    PROGRESS.cancel.store(true, SeqCst);
                }
            }
            Some(_) => ui.text(foot, "Working...", 12.0, false, t.muted, Align::Left),
            None if n > 0 => ui.text(foot, &format!("{n} of {} selected", self.rows.len()), 12.0, false, t.muted, Align::Left),
            None => ui.text(foot, &format!("{} items", self.rows.len()), 12.0, false, t.muted, Align::Left),
        }
        // events
        let ev = ui.ev;
        if let Some(i) = self.renaming {
            if ev.key == VK_ESCAPE || ev.down {
                self.renaming = None;
            } else if let (VK_RETURN, Some(new)) = (ev.key, new_name) {
                self.renaming = None;
                let (new, old) = (new.trim().to_string(), self.rows[i].name.clone());
                if new.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
                    sh.say("A name cannot contain \\ / : * ? \" < > |");
                } else if !new.is_empty() && new != old {
                    let d = self.dir.clone();
                    self.start(sh, Job::Do(Req::Rename { from: join(&d, &old), to: join(&d, &new) }, d));
                }
            }
        } else if addr_focus {
            if ev.key == VK_RETURN {
                let p = typed.trim().replace('/', "\\");
                let p = if p.len() == 2 && p.ends_with(':') { p + "\\" } else { p };
                self.start(sh, Job::List(if p == "This PC" { String::new() } else { p }));
            }
        } else if let Some(i) = out.open {
            self.open(sh, i);
        } else {
            match ev.key {
                VK_BACK if inside => {
                    let p = parent(&self.dir);
                    self.start(sh, Job::List(p));
                }
                VK_F2 if n == 1 && inside => self.command(ui, sh, "Rename"),
                VK_DELETE if n > 0 && inside => self.command(ui, sh, "Delete"),
                0x41 if ev.ctrl => self.list.sel = (0..self.rows.len()).collect(),
                _ => {}
            }
        }
        // dragging out
        if ui.holding && !ev.down && !self.dragging && n > 0 && body.has(ui.press) && ui.press.0 < body.x + body.w - 14.0
            && (ui.mouse.0 - ui.press.0).abs() + (ui.mouse.1 - ui.press.1).abs() > 8.0 {
            self.dragging = true;
        }
        if self.dragging {
            if !rect(0.0, 0.0, ui.w, ui.h).has(ui.mouse) {
                unsafe { SetCursor(LoadCursorW(null_mut(), IDC_HAND)) };
            }
            if ev.up || !ui.holding {
                self.dragging = false;
                if ev.up && !rect(0.0, 0.0, ui.w, ui.h).has(ui.mouse) {
                    let mut p = POINT { x: 0, y: 0 };
                    unsafe { GetCursorPos(&mut p) };
                    let paths = self.picked().into_iter().map(|s| s.0).collect();
                    let tell = self.tell.clone();
                    spawn(move || {
                        let _ = tell.send(match drag::folder_at((p.x, p.y)) {
                            Some(into) => News::Start(Job::Get { paths, into }),
                            None => News::Note("Let go over an open folder window or the desktop to download.".into()),
                        });
                        wake();
                    });
                }
            }
        }
        if out.menu {
            let one_dir = self.picked().first().is_some_and(|p| p.1.dir);
            let first = if one_dir { "Open" } else { "Edit (saves back to the other PC)" };
            let n = self.list.sel.len();
            ui.after.push(Box::new(move |h| {
                let items: &[&str] = if n == 1 { &[first, "Download", "", "Rename", "Delete"] } else { &["Download", "", "Delete"] };
                let Some(c) = popup(h, items).map(|i| items[i]) else { return };
                let cmd = if c == first { "Open" } else { c };
                COMMAND.lock().unwrap().replace(cmd.to_string());
            }));
        }
        let cmd = COMMAND.lock().unwrap().take();
        if let Some(c) = cmd {
            self.command(ui, sh, &c);
        }
    }
}
/// Choice made in the context menu, carried out in the next frame.
static COMMAND: Mutex<Option<String>> = Mutex::new(None);
