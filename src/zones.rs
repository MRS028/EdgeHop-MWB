// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Window layouts: how a screen is divided into zones, and what is remembered about it.
//! Everything here is plain arithmetic on a screen of size 1 x 1; `win::zones` applies it to real windows.
use crate::edge::{Pt, Rect};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

/// No zone gets narrower or lower than this part of the screen.
pub const MIN: f32 = 0.08;
pub const MOST: usize = 48;
pub const COLUMNS: usize = 8;
pub const ROWS: usize = 6;

/// A part of the screen, 0.0 to 1.0.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}
pub const ALL: Part = Part { l: 0.0, t: 0.0, r: 1.0, b: 1.0 };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Top,
    Right,
    Bottom,
}

/// A screen is cut in two again and again. Zones keep their number when others come and go,
/// so the windows in them stay where they are.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Node {
    Zone(u32),
    /// `across`: the halves lie side by side, otherwise one above the other.
    Split { across: bool, at: f32, a: Box<Node>, b: Box<Node> },
}
use Node::{Split, Zone};

/// The line between two halves.
#[derive(Clone, Debug, PartialEq)]
pub struct Divider {
    pub path: Vec<bool>,
    pub across: bool,
    pub pos: f32,
    /// Where the line begins and ends.
    pub from: f32,
    pub to: f32,
}

fn split(across: bool, at: f32, a: Node, b: Node) -> Node {
    Split { across, at, a: Box::new(a), b: Box::new(b) }
}
impl Part {
    fn cut(self, across: bool, at: f32) -> (Part, Part) {
        if across {
            let x = self.l + (self.r - self.l) * at;
            (Part { r: x, ..self }, Part { l: x, ..self })
        } else {
            let y = self.t + (self.b - self.t) * at;
            (Part { b: y, ..self }, Part { t: y, ..self })
        }
    }
    fn span(self, across: bool) -> (f32, f32) {
        if across { (self.l, self.r) } else { (self.t, self.b) }
    }
    pub fn has(self, x: f32, y: f32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
    /// This part of `work` in pixels, `gap` pixels away from neighbours and borders.
    pub fn pixels(self, work: Rect, gap: i32) -> Rect {
        let f = |v: f32, lo: i32, hi: i32| lo + (v * (hi - lo) as f32).round() as i32;
        let low = |v: f32| if v < 0.001 { gap } else { gap / 2 };
        let high = |v: f32| if v > 0.999 { gap } else { gap - gap / 2 };
        Rect {
            l: f(self.l, work.l, work.r) + low(self.l),
            t: f(self.t, work.t, work.b) + low(self.t),
            r: f(self.r, work.l, work.r) - high(self.r),
            b: f(self.b, work.t, work.b) - high(self.b),
        }
    }
    pub fn of(r: Rect, work: Rect) -> Part {
        let f = |v: i32, lo: i32, hi: i32| (v - lo) as f32 / (hi - lo).max(1) as f32;
        Part { l: f(r.l, work.l, work.r), t: f(r.t, work.t, work.b), r: f(r.r, work.l, work.r), b: f(r.b, work.t, work.b) }
    }
}

/// Room a part of the layout needs at least in one direction.
fn need(n: &Node, across: bool) -> f32 {
    match n {
        Zone(_) => MIN,
        Split { across: c, a, b, .. } if *c == across => need(a, across) + need(b, across),
        Split { a, b, .. } => need(a, across).max(need(b, across)),
    }
}
/// The part grew or shrank: lines inside it stay where they were on the screen if they can.
fn refit(n: &mut Node, old: (f32, f32), new: (f32, f32), across: bool) {
    let Split { across: c, at, a, b } = n else { return };
    if *c != across {
        refit(a, old, new, across);
        refit(b, old, new, across);
        return;
    }
    let p = old.0 + (old.1 - old.0) * *at;
    let (lo, hi) = (new.0 + need(a, across), new.1 - need(b, across));
    let q = if lo <= hi { p.clamp(lo, hi) } else { (lo + hi) / 2.0 }; // rounding may leave them a hair apart
    *at = (q - new.0) / (new.1 - new.0).max(0.0001);
    refit(a, (old.0, p), (new.0, q), across);
    refit(b, (p, old.1), (q, new.1), across);
}

pub const PRESETS: usize = 6;

impl Node {
    pub fn preset(i: usize) -> Node {
        let half = || split(true, 0.5, Zone(1), Zone(2));
        match i {
            0 => half(),
            1 => split(true, 1.0 / 3.0, Zone(1), split(true, 0.5, Zone(2), Zone(3))),
            2 => split(true, 0.62, Zone(1), split(false, 0.5, Zone(2), Zone(3))),
            3 => split(true, 0.5, split(false, 0.5, Zone(1), Zone(3)), split(false, 0.5, Zone(2), Zone(4))),
            4 => split(true, 0.25, Zone(1), split(true, 2.0 / 3.0, Zone(2), Zone(3))),
            _ => split(false, 0.5, Zone(1), Zone(2)),
        }
    }
    /// What lies side by side (or one above the other) at the top level, with its share of the room.
    fn parts(&self, across: bool) -> Vec<(f32, Node)> {
        match self {
            Split { across: c, at, a, b } if *c == across => {
                let scale = |v: Vec<(f32, Node)>, k: f32| v.into_iter().map(move |(s, n)| (s * k, n));
                scale(a.parts(across), *at).chain(scale(b.parts(across), 1.0 - *at)).collect()
            }
            _ => vec![(1.0, self.clone())],
        }
    }
    fn of_parts(across: bool, v: &[(f32, Node)]) -> Node {
        let all: f32 = v.iter().map(|p| p.0).sum();
        match v {
            [one] => one.1.clone(),
            [first, rest @ ..] => split(across, first.0 / all, first.1.clone(), Node::of_parts(across, rest)),
            [] => Zone(1),
        }
    }
    /// Columns side by side, and the most rows in one of them.
    pub fn size(&self) -> (usize, usize) {
        let columns = self.parts(true);
        (columns.len(), columns.iter().map(|c| c.1.parts(false).len()).max().unwrap_or(1))
    }
    /// One column or row more, or the last one less. Everything else stays as the user arranged it:
    /// rows change only in the columns that have the most of them.
    pub fn resize(&mut self, across: bool, more: bool) -> bool {
        let (columns, rows) = self.size();
        let new = (1..).find(|n| self.zone(*n).is_none()).unwrap();
        let mut next = new..;
        let used: Vec<u32> = self.zones().iter().map(|z| z.0).collect();
        let mut fresh = || next.find(|n| !used.contains(n)).unwrap();
        let mut change = |v: &mut Vec<(f32, Node)>, mut add: Node| {
            if more {
                if let Zone(id) = &mut add {
                    *id = fresh();
                }
                v.push((1.0 / v.len() as f32, add));
            } else {
                v.pop();
            }
        };
        let mut v = self.parts(true);
        if across {
            if if more { columns >= COLUMNS } else { columns < 2 } {
                return false;
            }
            change(&mut v, Zone(0));
            if more && rows > 1 && v[..columns].iter().all(|c| c.1.parts(false).len() == rows) {
                // a plain grid stays one
                let like = v[0].1.parts(false);
                let mut cells = vec![(like[0].0, v[columns].1.clone())];
                for p in &like[1..] {
                    change(&mut cells, Zone(0));
                    cells.last_mut().unwrap().0 = p.0;
                }
                v[columns].1 = Node::of_parts(false, &cells);
            }
        } else {
            if if more { rows >= ROWS } else { rows < 2 } {
                return false;
            }
            for c in &mut v {
                let mut r = c.1.parts(false);
                if r.len() == rows {
                    change(&mut r, Zone(0));
                    c.1 = Node::of_parts(false, &r);
                }
            }
        }
        let fits = |n: &Node| n.zones().len() <= MOST && n.zones().iter().all(|(_, p)| p.r - p.l > MIN - 0.001 && p.b - p.t > MIN - 0.001);
        let mut n = Node::of_parts(true, &v);
        if !fits(&n) {
            // too narrow somewhere: share the room evenly
            v.iter_mut().for_each(|c| {
                c.0 = 1.0;
                if !across {
                    let mut r = c.1.parts(false);
                    r.iter_mut().for_each(|r| r.0 = 1.0);
                    c.1 = Node::of_parts(false, &r);
                }
            });
            n = Node::of_parts(true, &v);
        }
        if !fits(&n) {
            return false;
        }
        *self = n;
        true
    }
    pub fn zones(&self) -> Vec<(u32, Part)> {
        fn go(n: &Node, p: Part, out: &mut Vec<(u32, Part)>) {
            match n {
                Zone(id) => out.push((*id, p)),
                Split { across, at, a, b } => {
                    let (x, y) = p.cut(*across, *at);
                    go(a, x, out);
                    go(b, y, out);
                }
            }
        }
        let mut v = vec![];
        go(self, ALL, &mut v);
        v
    }
    pub fn zone(&self, id: u32) -> Option<Part> {
        self.zones().into_iter().find(|z| z.0 == id).map(|z| z.1)
    }
    pub fn hit(&self, x: f32, y: f32) -> Option<u32> {
        let (x, y) = (x.clamp(0.0, 0.9999), y.clamp(0.0, 0.9999));
        self.zones().into_iter().find(|z| z.1.has(x, y)).map(|z| z.0)
    }
    pub fn dividers(&self) -> Vec<Divider> {
        fn go(n: &Node, p: Part, path: &mut Vec<bool>, out: &mut Vec<Divider>) {
            let Split { across, at, a, b } = n else { return };
            let (x, y) = p.cut(*across, *at);
            let (from, to) = p.span(!*across);
            out.push(Divider { path: path.clone(), across: *across, pos: y.span(*across).0, from, to });
            for (side, n, p) in [(false, a, x), (true, b, y)] {
                path.push(side);
                go(n, p, path, out);
                path.pop();
            }
        }
        let mut v = vec![];
        go(self, ALL, &mut vec![], &mut v);
        v
    }
    pub fn move_divider(&mut self, path: &[bool], to: f32) {
        let (mut n, mut p) = (self, ALL);
        for side in path {
            let Split { across, at, a, b } = n else { return };
            let (x, y) = p.cut(*across, *at);
            (n, p) = if *side { (b, y) } else { (a, x) };
        }
        let Split { across, at, a, b } = n else { return };
        let (c, (lo, hi)) = (*across, p.span(*across));
        let (min, max) = (lo + need(a, c), hi - need(b, c));
        if min > max {
            return;
        }
        let (old, new) = (lo + (hi - lo) * *at, to.clamp(min, max));
        *at = (new - lo) / (hi - lo);
        refit(a, (lo, old), (lo, new), c);
        refit(b, (old, hi), (new, hi), c);
    }
    /// The line that forms this edge of a zone; none at the border of the screen.
    pub fn divider_at(&self, id: u32, e: Edge) -> Option<Vec<bool>> {
        fn way(n: &Node, id: u32, out: &mut Vec<bool>) -> bool {
            match n {
                Zone(z) => *z == id,
                Split { a, b, .. } => [(false, a), (true, b)].into_iter().any(|(side, n)| {
                    out.push(side);
                    way(n, id, out) || { out.pop(); false }
                }),
            }
        }
        let mut path = vec![];
        if !way(self, id, &mut path) {
            return None;
        }
        let (axis, wanted) = match e {
            Edge::Left => (true, true),
            Edge::Right => (true, false),
            Edge::Top => (false, true),
            Edge::Bottom => (false, false),
        };
        let (mut n, mut found) = (self, None);
        for (i, side) in path.iter().enumerate() {
            let Split { across, a, b, .. } = n else { break };
            if *across == axis && *side == wanted {
                found = Some(i);
            }
            n = if *side { b } else { a };
        }
        found.map(|i| path[..i].to_vec())
    }
    /// Cuts a zone in two; the first half keeps the number.
    pub fn split(&mut self, id: u32, across: bool) -> bool {
        let all = self.zones();
        let Some(p) = self.zone(id) else { return false };
        let (lo, hi) = p.span(across);
        if all.len() >= MOST || hi - lo < 2.0 * MIN {
            return false;
        }
        let new = (1..).find(|n| all.iter().all(|z| z.0 != *n)).unwrap();
        fn go(n: &mut Node, id: u32, with: &Node) {
            match n {
                Zone(z) if *z == id => *n = with.clone(),
                Zone(_) => {}
                Split { a, b, .. } => {
                    go(a, id, with);
                    go(b, id, with);
                }
            }
        }
        go(self, id, &split(across, 0.5, Zone(id), Zone(new)));
        true
    }
    /// Takes a zone away; what lies next to it gets the room.
    pub fn remove(&mut self, id: u32) -> bool {
        fn go(n: &mut Node, p: Part, id: u32) -> bool {
            let Split { across, at, a, b } = n else { return false };
            let (x, y) = p.cut(*across, *at);
            let (stays, old) = match (**a == Zone(id), **b == Zone(id)) {
                (true, _) => (b, y),
                (_, true) => (a, x),
                _ => return go(a, x, id) || go(b, y, id),
            };
            let mut new = (**stays).clone();
            refit(&mut new, old.span(*across), p.span(*across), *across);
            *n = new;
            true
        }
        go(self, ALL, id)
    }
    /// Builds the cuts that lead to these zones; none if they do not fill the screen with straight cuts.
    fn from_zones(z: &[(u32, Part)], p: Part) -> Option<Node> {
        const NEAR: f32 = 0.002;
        if let [(id, only)] = z {
            let fits = [only.l - p.l, only.t - p.t, only.r - p.r, only.b - p.b].iter().all(|d| d.abs() < NEAR);
            return fits.then_some(Zone(*id));
        }
        for across in [true, false] {
            let (lo, hi) = p.span(across);
            let mut cuts: Vec<f32> = z.iter().map(|(_, z)| z.span(across).1).filter(|c| *c < hi - NEAR).collect();
            cuts.sort_by(f32::total_cmp);
            let free = |c: &f32| z.iter().all(|(_, z)| z.span(across).1 < c + NEAR || z.span(across).0 > c - NEAR);
            if let Some(c) = cuts.into_iter().find(free) {
                let at = (c - lo) / (hi - lo);
                let (x, y) = p.cut(across, at);
                let (a, b): (Vec<_>, Vec<_>) = z.iter().copied().partition(|(_, z)| z.span(across).1 < c + NEAR);
                return Some(split(across, at, Node::from_zones(&a, x)?, Node::from_zones(&b, y)?));
            }
        }
        None
    }
    /// The zones that a pull from one zone to another covers; always a full rectangle.
    pub fn covered(&self, from: u32, to: u32) -> Vec<u32> {
        let all = self.zones();
        let (Some(mut r), Some(b)) = (self.zone(from), self.zone(to)) else { return vec![] };
        let grow = |r: Part, b: Part| Part { l: r.l.min(b.l), t: r.t.min(b.t), r: r.r.max(b.r), b: r.b.max(b.b) };
        r = grow(r, b);
        loop {
            let inside: Vec<_> = all.iter().filter(|(_, z)| z.l < r.r - 0.002 && z.r > r.l + 0.002 && z.t < r.b - 0.002 && z.b > r.t + 0.002).collect();
            let new = inside.iter().fold(r, |r, z| grow(r, z.1));
            if new == r {
                return inside.iter().map(|z| z.0).collect();
            }
            r = new;
        }
    }
    /// Makes one zone of all zones from one to the other. It keeps the number of the first.
    pub fn join(&mut self, from: u32, to: u32) -> bool {
        let ids = self.covered(from, to);
        if ids.len() < 2 {
            return false;
        }
        let all = self.zones();
        let (gone, mut rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|z| ids.contains(&z.0));
        let one = gone.iter().fold(gone[0].1, |r, (_, b)| Part { l: r.l.min(b.l), t: r.t.min(b.t), r: r.r.max(b.r), b: r.b.max(b.b) });
        rest.push((from, one));
        match Node::from_zones(&rest, ALL) {
            Some(n) => { *self = n; true }
            None => false,
        }
    }
    /// A file may hold anything; only usable layouts are accepted.
    fn sane(&self, depth: u32) -> bool {
        match self {
            Zone(_) => true,
            Split { at, a, b, .. } => depth < 64 && (0.01..=0.99).contains(at) && a.sane(depth + 1) && b.sane(depth + 1),
        }
    }
}

/// What the user set up. Written by the window, and by the agent when neighbours are resized together.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Setup {
    pub on: bool,
    /// New windows go to the zone their program had last.
    pub remember: bool,
    /// Resizing a window in a zone moves the line, and with it the neighbours.
    pub together: bool,
    pub gap: i32,
    pub screens: BTreeMap<String, Node>,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { on: true, remember: true, together: true, gap: 8, screens: BTreeMap::new() }
    }
}
/// Where one window of a program belongs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Place {
    pub screen: String,
    pub zone: u32,
    pub class: String,
    /// The last title we saw: tells the windows of a program apart.
    pub title: String,
    /// The window that has this place now; 0 for none.
    #[serde(skip)]
    pub window: isize,
}
/// The places of each program's windows.
pub type Homes = BTreeMap<String, Vec<Place>>;
/// More windows of one program than this are not remembered.
pub const PLACES: usize = 24;

/// How much two titles have in common. "main.rs - app - Editor" and "lib.rs - app - Editor" share two parts.
fn likeness(a: &str, b: &str) -> usize {
    if a == b {
        return 100;
    }
    let parts = |s: &str| s.split(['-', '\u{2013}', '\u{2014}', '|']).map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).collect::<Vec<_>>();
    let b = parts(b);
    parts(a).iter().filter(|p| b.contains(p)).count()
}
/// Gives each window (class, title) one of the places: the most similar titles first, otherwise in order.
/// Also tells how well they fit altogether.
pub fn choose(places: &[(String, String)], windows: &[(String, String)]) -> (Vec<Option<usize>>, usize) {
    let mut pairs = vec![];
    for (w, win) in windows.iter().enumerate() {
        for (p, place) in places.iter().enumerate() {
            if place.0.is_empty() || place.0 == win.0 {
                pairs.push((std::cmp::Reverse(likeness(&place.1, &win.1)), w, p));
            }
        }
    }
    pairs.sort();
    let (mut out, mut used, mut sum) = (vec![None; windows.len()], vec![false; places.len()], 0);
    for (fit, w, p) in pairs {
        if out[w].is_none() && !used[p] {
            (out[w], used[p]) = (Some(p), true);
            sum += fit.0;
        }
    }
    (out, sum)
}

/// Windows as they stood when the user saved them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Arrangement {
    pub name: String,
    pub windows: Vec<Saved>,
}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Saved {
    pub program: String,
    pub class: String,
    pub title: String,
    pub screen: String,
    pub part: Part,
    pub maximized: bool,
}

fn file(name: &str) -> PathBuf {
    crate::config::dir().join(name)
}
fn read<T: for<'a> Deserialize<'a>>(name: &str) -> Option<T> {
    serde_json::from_slice(&std::fs::read(file(name)).ok()?).ok()
}
fn write<T: Serialize>(name: &str, v: &T) -> io::Result<()> {
    let tmp = file(&format!("{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    std::fs::rename(tmp, file(name))
}
impl Setup {
    pub fn load() -> Setup {
        let mut s: Setup = read("zones.json").unwrap_or_default();
        s.gap = s.gap.clamp(0, 64);
        s.screens.retain(|_, n| n.sane(0) && n.zones().len() <= MOST);
        s
    }
    pub fn save(&self) -> io::Result<()> {
        write("zones.json", self)
    }
    /// The layout of a screen; halves until the user chooses something else.
    pub fn layout(&self, screen: &str, work: Rect) -> Node {
        self.screens.get(screen).cloned().unwrap_or_else(|| Node::preset(if work.b - work.t > work.r - work.l { 5 } else { 0 }))
    }
}
pub fn homes() -> Homes {
    // Until version 1.3.1 there was one zone per program.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Any {
        Places(Vec<Place>),
        One((String, u32)),
    }
    let all: BTreeMap<String, Any> = read("zones-programs.json").unwrap_or_default();
    all.into_iter().map(|(k, v)| (k, match v {
        Any::Places(p) => p,
        Any::One((screen, zone)) => vec![Place { screen, zone, ..Place::default() }],
    })).collect()
}
pub fn save_homes(h: &Homes) -> io::Result<()> {
    write("zones-programs.json", h)
}
pub fn arrangements() -> Vec<Arrangement> {
    read("zones-saved.json").unwrap_or_default()
}
pub fn save_arrangements(v: &[Arrangement]) -> io::Result<()> {
    write("zones-saved.json", &v)
}

/// Pairs saved windows with open ones: same program, best with the same title, then the same kind of window.
pub fn pair(saved: &[Saved], open: &[(String, String, String)]) -> Vec<Option<usize>> {
    let mut out = vec![None; saved.len()];
    let mut used = vec![false; open.len()];
    for round in 0..3 {
        for (i, s) in saved.iter().enumerate().filter(|(i, _)| out[*i].is_none()).collect::<Vec<_>>() {
            let fits = |o: &(String, String, String)| o.0 == s.program && match round {
                0 => o.1 == s.class && o.2 == s.title,
                1 => o.1 == s.class,
                _ => true,
            };
            if let Some(j) = (0..open.len()).find(|j| !used[*j] && fits(&open[*j])) {
                used[j] = true;
                out[i] = Some(j);
            }
        }
    }
    out
}

pub fn inside(r: Rect, p: Pt) -> bool {
    p.0 >= r.l && p.0 < r.r && p.1 >= r.t && p.1 < r.b
}

#[cfg(test)]
mod tests {
    use super::*;
    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.001
    }
    /// Zones must cover the screen exactly, without overlap.
    fn whole(n: &Node) {
        let z = n.zones();
        let area: f32 = z.iter().map(|(_, p)| (p.r - p.l) * (p.b - p.t)).sum();
        assert!(close(area, 1.0), "{area} {n:?}");
        for (id, p) in &z {
            assert!(p.r - p.l > MIN - 0.001 && p.b - p.t > MIN - 0.001, "{id} {p:?}");
            assert_eq!(n.hit((p.l + p.r) / 2.0, (p.t + p.b) / 2.0), Some(*id));
        }
        let mut ids: Vec<_> = z.iter().map(|z| z.0).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), z.len());
    }

    #[test]
    fn presets_are_whole() {
        (0..PRESETS).for_each(|i| whole(&Node::preset(i)));
    }
    /// Built the way the window does it, one click at a time.
    fn grid(columns: usize, rows: usize) -> Node {
        let mut n = Zone(1);
        (1..columns).for_each(|_| assert!(n.resize(true, true)));
        (1..rows).for_each(|_| assert!(n.resize(false, true)));
        n
    }
    #[test]
    fn grids() {
        for c in 1..=COLUMNS {
            for r in 1..=ROWS {
                let mut n = grid(c, r);
                whole(&n);
                assert_eq!((n.zones().len(), n.size()), (c * r, (c, r)));
                assert!(n.sane(0));
                for (_, p) in n.zones() {
                    assert!(close(p.r - p.l, 1.0 / c as f32) && close(p.b - p.t, 1.0 / r as f32));
                }
                // rows first gives the same picture
                let mut m = Zone(1);
                (1..r).for_each(|_| assert!(m.resize(false, true)));
                (1..c).for_each(|_| assert!(m.resize(true, true)));
                whole(&m);
                assert!(n.zones().iter().zip(m.zones()).all(|(a, b)| close(a.1.l, b.1.l) && close(a.1.b, b.1.b)));
                for d in n.dividers() {
                    n.move_divider(&d.path, d.pos + 0.03);
                }
                whole(&n);
                assert_eq!(n.size(), (c, r));
            }
        }
        assert!(!grid(COLUMNS, 1).resize(true, true) && !grid(1, ROWS).resize(false, true));
        assert!(!Zone(1).resize(true, false) && !Zone(1).resize(false, false));
    }
    #[test]
    fn more_columns_keep_what_was_arranged() {
        let mut n = Node::preset(2); // a wide one, and two above each other
        let d = n.dividers();
        n.move_divider(&d[1].path, 0.7);
        let before = n.clone();
        assert!(n.resize(true, true));
        whole(&n);
        assert_eq!(n.size(), (3, 2));
        let z = n.zones();
        assert!(close(z[0].1.r, 0.62 * 2.0 / 3.0) && close(z[1].1.b, 0.7) && z[3].1.t == 0.0 && z[3].1.b == 1.0, "{z:?}");
        assert!(n.resize(true, false));
        assert!(n.zones().iter().zip(before.zones()).all(|(a, b)| a.0 == b.0 && close(a.1.r, b.1.r) && close(a.1.b, b.1.b)));
        assert!(n.resize(false, true)); // the tall one stays in one piece
        whole(&n);
        assert_eq!((n.size(), n.zones().len(), n.zone(1).unwrap().b), ((2, 3), 4, 1.0));
    }
    #[test]
    fn moving_a_line_leaves_the_others() {
        let mut n = Node::preset(1);
        let d = n.dividers();
        n.move_divider(&d[0].path, 0.5);
        let z = n.zones();
        assert!(close(z[0].1.r, 0.5) && close(z[1].1.r, 2.0 / 3.0), "{z:?}");
        n.move_divider(&d[0].path, 5.0); // pushes the other line ahead, leaves everyone some room
        whole(&n);
        n.move_divider(&d[0].path, -5.0);
        assert!(close(n.zones()[0].1.r, MIN));
        whole(&n);
    }
    #[test]
    fn splitting_and_removing() {
        let mut n = Node::preset(0);
        assert!(n.split(2, false) && n.split(1, true));
        whole(&n);
        assert_eq!(n.zones().iter().map(|z| z.0).collect::<Vec<_>>(), [1, 4, 2, 3]);
        assert!(n.remove(1) && n.remove(2));
        whole(&n);
        assert!(n.remove(4));
        assert_eq!(n, Zone(3));
        assert!(!n.remove(3));
        while n.zones().iter().any(|z| n.clone().split(z.0, true)) {
            let id = n.zones().iter().map(|z| z.0).find(|z| n.clone().split(*z, true)).unwrap();
            n.split(id, true);
        }
        whole(&n);
        // random editing never breaks the layout
        let mut n = Node::preset(3);
        let mut x = 7u32;
        for _ in 0..3000 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let (z, d, v) = (n.zones(), n.dividers(), (x >> 8 & 1023) as f32 / 1023.0);
            let pick = (x >> 18) as usize;
            match x >> 29 {
                0 | 1 => drop(n.split(z[pick % z.len()].0, x & 0x80 == 0)),
                2 => drop(n.remove(z[pick % z.len()].0)),
                4 if x & 0x40 == 0 => drop(n.resize(x & 0x100 == 0, x & 0x200 == 0)),
                3 if z.len() > 6 => drop(n.join(z[pick % z.len()].0, z[(pick / 64) % z.len()].0)),
                _ if !d.is_empty() => n.move_divider(&d[pick % d.len()].path, v),
                _ => {}
            }
            whole(&n);
        }
    }
    #[test]
    fn joining() {
        // the zone in this column and row
        let at = |n: &Node, c: usize, r: usize| n.hit((c as f32 - 0.5) / 3.0, (r as f32 - 0.5) / 3.0).unwrap();
        let mut n = grid(3, 3);
        let (a, b) = (at(&n, 1, 1), at(&n, 2, 2));
        assert!(n.join(a, b)); // the four cells at the top left
        whole(&n);
        assert_eq!(n.zones().len(), 6);
        let p = n.zone(a).unwrap();
        assert!(close(p.r, 2.0 / 3.0) && close(p.b, 2.0 / 3.0));
        assert_eq!(n.covered(a, at(&n, 3, 1)).len(), 3); // what sticks out is taken along
        let mut n = grid(8, 6);
        let last = n.hit(0.99, 0.99).unwrap();
        assert!(n.join(1, last) && n == Zone(1));
        assert!(!n.join(1, 1));
        // around a middle cell there is no straight cut: the last one is refused, nothing changes
        let mut n = grid(3, 3);
        for (from, to) in [((1, 1), (2, 1)), ((3, 1), (3, 2)), ((2, 3), (3, 3))] {
            let (a, b) = (at(&n, from.0, from.1), at(&n, to.0, to.1));
            assert!(n.join(a, b));
        }
        let before = n.clone();
        let (a, b) = (at(&n, 1, 2), at(&n, 1, 3));
        assert!(!n.join(a, b));
        assert_eq!(n, before);
    }
    #[test]
    fn edges_know_their_line() {
        let n = Node::preset(2); // 1 | 2 over 3
        assert_eq!(n.divider_at(1, Edge::Right), Some(vec![]));
        assert_eq!(n.divider_at(3, Edge::Left), Some(vec![]));
        assert_eq!(n.divider_at(3, Edge::Top), Some(vec![true]));
        assert_eq!(n.divider_at(3, Edge::Bottom), None);
        assert_eq!(n.divider_at(1, Edge::Left), None);
        assert_eq!(n.divider_at(9, Edge::Left), None);
    }
    #[test]
    fn pixels_meet_with_an_even_gap() {
        let work = Rect { l: -1920, t: 0, r: 0, b: 1040 };
        let z = Node::preset(0).zones();
        let (a, b) = (z[0].1.pixels(work, 9), z[1].1.pixels(work, 9));
        assert_eq!((a.l, a.t, a.b, b.r), (-1911, 9, 1031, -9));
        assert_eq!(b.l - a.r, 9);
        assert_eq!(z[0].1.pixels(work, 0), Rect { l: -1920, t: 0, r: -960, b: 1040 });
    }
    #[test]
    fn several_windows_of_a_program() {
        let v = |s: &[&str]| s.iter().map(|t| ("W".to_string(), t.to_string())).collect::<Vec<_>>();
        let places = v(&["main.rs - shop - Editor", "a.py - brain - Editor", "Welcome - Editor"]);
        // opened in another order, with other files: the project decides
        assert_eq!(choose(&places, &v(&["b.py - brain - Editor", "x - Editor", "lib.rs - shop - Editor"])).0, [Some(1), Some(2), Some(0)]);
        // nothing to go by: first come, first served
        assert_eq!(choose(&places, &v(&["", "", "", ""])).0, [Some(0), Some(1), Some(2), None]);
        assert_eq!(choose(&places, &v(&["Welcome - Editor"])), (vec![Some(2)], 100));
        // another kind of window of the same program has no claim
        assert_eq!(choose(&places, &[("Dialog".into(), "Welcome - Editor".into())]).0, [None]);
        assert_eq!(choose(&[(String::new(), String::new())], &v(&["any"])).0, [Some(0)]);
    }
    #[test]
    fn windows_find_their_place_again() {
        let s = |p: &str, t: &str| Saved { program: p.into(), class: "W".into(), title: t.into(), screen: String::new(), part: ALL, maximized: false };
        let o = |p: &str, t: &str| (p.to_string(), "W".to_string(), t.to_string());
        let saved = [s("a", "one"), s("a", "two"), s("b", "x"), s("c", "gone")];
        let open = [o("a", "two"), o("b", "renamed"), o("a", "three")];
        assert_eq!(pair(&saved, &open), [Some(2), Some(0), Some(1), None]);
    }
}
