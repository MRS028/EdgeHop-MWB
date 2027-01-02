// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! File name index behind the Search page: every name in memory, matched by brute force.
//! One volume is a flat text buffer plus 12 bytes per file; a file is addressed by its NTFS record number.
use std::collections::HashMap;
use std::io::{self, Read, Write};

const NONE: u32 = u32::MAX;
/// NTFS always keeps the root folder in this record.
pub const ROOT: u32 = 5;
const DIR: u8 = 1;
const DEAD: u8 = 2;

#[derive(Clone, Copy)]
struct Ent {
    parent: u32,
    off: u32,
    len: u16,
    flags: u8,
}

/// Where the live update log was last read. All zero for drives without one.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Mark {
    pub serial: u32,
    pub journal: u64,
    pub usn: i64,
}

pub struct Vol {
    pub letter: u8,
    pub mark: Mark,
    names: Vec<u8>,
    ents: Vec<Ent>,
    /// record number -> position in `ents`
    slot: Vec<u32>,
    live: usize,
}

impl Vol {
    pub fn new(letter: u8, mark: Mark) -> Vol {
        Vol { letter, mark, names: vec![], ents: vec![], slot: vec![], live: 0 }
    }
    pub fn len(&self) -> usize {
        self.live
    }
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }
    fn at(&self, rec: u32) -> Option<&Ent> {
        self.slot.get(rec as usize).filter(|s| **s != NONE).map(|s| &self.ents[*s as usize])
    }
    /// Adds a file, or gives an existing one a new name or folder.
    pub fn upsert(&mut self, rec: u32, parent: u32, name: &str, dir: bool) {
        let n = name.as_bytes();
        // Record numbers are dense on a real disk; refuse values that could only come from damaged data.
        if n.is_empty() || n.len() > u16::MAX as usize || rec == NONE || rec as usize > self.slot.len() + 200_000_000
            || self.names.len() + n.len() >= NONE as usize {
            return;
        }
        if rec as usize >= self.slot.len() {
            self.slot.resize(rec as usize + 1, NONE);
        }
        let mut e = Ent { parent, off: self.names.len() as u32, len: n.len() as u16, flags: dir as u8 * DIR };
        let s = self.slot[rec as usize];
        if s != NONE {
            let old = self.ents[s as usize];
            if &self.names[old.off as usize..old.off as usize + old.len as usize] == n {
                e.off = old.off;
            } else {
                self.names.extend_from_slice(n);
            }
            self.ents[s as usize] = e;
        } else {
            self.names.extend_from_slice(n);
            self.slot[rec as usize] = self.ents.len() as u32;
            self.ents.push(e);
            self.live += 1;
        }
    }
    pub fn remove(&mut self, rec: u32) {
        if let Some(s) = self.slot.get_mut(rec as usize).filter(|s| **s != NONE) {
            self.ents[*s as usize].flags |= DEAD;
            *s = NONE;
            self.live -= 1;
        }
    }
    fn name(&self, e: &Ent) -> &[u8] {
        &self.names[e.off as usize..e.off as usize + e.len as usize]
    }
    /// Full path of the folder holding `e`; None when a parent is unknown.
    fn folder(&self, e: &Ent) -> Option<String> {
        let mut parts = vec![];
        let mut p = e.parent;
        while p != ROOT {
            let d = self.at(p)?;
            parts.push(self.name(d));
            p = d.parent;
            if parts.len() > 512 {
                return None;
            }
        }
        let mut s = format!("{}:\\", self.letter as char);
        for (i, n) in parts.iter().rev().enumerate() {
            if i > 0 {
                s.push('\\');
            }
            s.push_str(&String::from_utf8_lossy(n));
        }
        Some(s)
    }
    pub fn shrink(&mut self) {
        self.names.shrink_to_fit();
        self.ents.shrink_to_fit();
        self.slot.shrink_to_fit();
    }
    pub fn bytes(&self) -> usize {
        self.names.capacity() + self.ents.capacity() * std::mem::size_of::<Ent>() + self.slot.capacity() * 4
    }

    /// Writes only what is still alive, so the saved copy is also the compacted one.
    pub fn save(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(&[self.letter])?;
        w.write_all(&self.mark.serial.to_le_bytes())?;
        w.write_all(&self.mark.journal.to_le_bytes())?;
        w.write_all(&self.mark.usn.to_le_bytes())?;
        w.write_all(&(self.live as u32).to_le_bytes())?;
        for (rec, s) in self.slot.iter().enumerate().filter(|s| *s.1 != NONE) {
            let e = &self.ents[*s as usize];
            w.write_all(&(rec as u32).to_le_bytes())?;
            w.write_all(&e.parent.to_le_bytes())?;
            w.write_all(&[e.flags])?;
            w.write_all(&e.len.to_le_bytes())?;
            w.write_all(self.name(e))?;
        }
        Ok(())
    }
    pub fn load(r: &mut impl Read) -> io::Result<Vol> {
        fn n<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
            let mut b = [0u8; N];
            r.read_exact(&mut b)?;
            Ok(b)
        }
        let letter = n::<1>(r)?[0];
        let mark = Mark { serial: u32::from_le_bytes(n(r)?), journal: u64::from_le_bytes(n(r)?), usn: i64::from_le_bytes(n(r)?) };
        let mut v = Vol::new(letter, mark);
        let mut name = vec![];
        for _ in 0..u32::from_le_bytes(n(r)?) {
            let h: [u8; 11] = n(r)?;
            let w = |i: usize| u32::from_le_bytes(h[i..i + 4].try_into().unwrap());
            name.resize(u16::from_le_bytes([h[9], h[10]]) as usize, 0);
            r.read_exact(&mut name)?;
            v.upsert(w(0), w(4), &String::from_utf8_lossy(&name), h[8] & DIR != 0);
        }
        v.shrink();
        Ok(v)
    }
}

// ---- queries ----

enum Term {
    /// Part of the name, already lower case.
    Has(Vec<u8>),
    /// Contains letters such as É or Я, whose case a byte comparison cannot ignore.
    HasUnicode(String),
    /// With `*` or `?`: the whole name must fit.
    Glob(Vec<char>),
    /// `*.pdf` and the like, without the star.
    Ends(Vec<u8>),
    /// `work\\rep`: name starts with `rep`, its folder ends with `work\\`. `work\\`: anything below such a folder.
    Path { under: String, name: String },
}
pub struct Query {
    terms: Vec<Term>,
    ext: Vec<Vec<u8>>,
    dir: Option<bool>,
}

impl Query {
    /// Words must all match. `"two words"`, `*.pdf`, `ext:jpg;png`, `folder:`, `file:`, `projects\2027`.
    pub fn parse(s: &str) -> Option<Query> {
        let mut q = Query { terms: vec![], ext: vec![], dir: None };
        let low = s.to_lowercase().replace('/', "\\");
        let mut words = vec![];
        for (i, part) in low.split('"').enumerate() {
            if i % 2 == 1 { words.push(part.to_string()) } else { words.extend(part.split_whitespace().map(String::from)) }
        }
        for w in words {
            let mut w = w.as_str();
            if let Some(e) = w.strip_prefix("ext:") {
                q.ext.extend(e.split([';', ',']).filter(|e| !e.is_empty()).map(|e| e.trim_start_matches('.').as_bytes().to_vec()));
                continue;
            }
            for (p, d) in [("folder:", true), ("file:", false)] {
                if let Some(r) = w.strip_prefix(p) {
                    q.dir = Some(d);
                    w = r;
                }
            }
            if w.is_empty() {
                continue;
            }
            q.terms.push(if w.contains('\\') {
                let (a, b) = w.rsplit_once('\\').unwrap();
                Term::Path { under: format!("{a}\\"), name: b.into() }
            } else if w.strip_prefix('*').is_some_and(|r| r.len() > 1 && r.is_ascii() && !r.contains(['*', '?'])) {
                Term::Ends(w.as_bytes()[1..].to_vec())
            } else if w.contains(['*', '?']) {
                Term::Glob(w.chars().collect())
            } else if w.chars().any(|c| !c.is_ascii() && (c.is_lowercase() || c.is_uppercase())) {
                Term::HasUnicode(w.into())
            } else {
                Term::Has(w.as_bytes().to_vec())
            });
        }
        (!q.terms.is_empty() || !q.ext.is_empty() || q.dir.is_some()).then_some(q)
    }

    /// None if it does not match, else how good the match is (0 is best).
    fn rank(&self, v: &Vol, e: &Ent, seen: &mut HashMap<(usize, u32), bool>) -> Option<u32> {
        let n = v.name(e);
        if self.dir.is_some_and(|d| d != (e.flags & DIR != 0)) {
            return None;
        }
        if !self.ext.is_empty() {
            let dot = n.iter().rposition(|c| *c == b'.').filter(|_| e.flags & DIR == 0)?;
            if !self.ext.iter().any(|x| x.eq_ignore_ascii_case(&n[dot + 1..])) {
                return None;
            }
        }
        let mut worst = 0;
        for (ti, t) in self.terms.iter().enumerate() {
            let r = match t {
                Term::Ends(w) => {
                    if n.len() < w.len() || !n[n.len() - w.len()..].eq_ignore_ascii_case(w) {
                        return None;
                    }
                    1
                }
                Term::Has(w) => {
                    let i = find(n, w)?;
                    if i == 0 {
                        let rest = &n[w.len()..];
                        if rest.is_empty() || (rest[0] == b'.' && !rest[1..].contains(&b'.')) { 0 } else { 1 }
                    } else if !n[i - 1].is_ascii_alphanumeric() && n[i - 1] < 128 || n[i - 1].is_ascii_lowercase() && n[i].is_ascii_uppercase() {
                        2
                    } else {
                        3
                    }
                }
                Term::HasUnicode(w) => {
                    if String::from_utf8_lossy(n).to_lowercase().find(w.as_str())? == 0 { 1 } else { 3 }
                }
                Term::Glob(g) => {
                    if !glob(g, &String::from_utf8_lossy(n).to_lowercase().chars().collect::<Vec<_>>()) {
                        return None;
                    }
                    1
                }
                Term::Path { under, name } => {
                    if !name.is_empty() && !String::from_utf8_lossy(n).to_lowercase().starts_with(name.as_str()) {
                        return None;
                    }
                    // Files share folders, so each folder is judged once.
                    let ok = *seen.entry((ti, e.parent)).or_insert_with(|| v.folder(e).is_some_and(|f| {
                        let f = format!("{}\\", f.trim_end_matches('\\')).to_lowercase();
                        if name.is_empty() { f.contains(under.as_str()) } else { f.ends_with(under.as_str()) }
                    }));
                    if !ok {
                        return None;
                    }
                    2
                }
            };
            worst = worst.max(r);
        }
        Some(worst)
    }
}

/// Finds lower-case `w` in `n`, ignoring ASCII case.
fn find(n: &[u8], w: &[u8]) -> Option<usize> {
    let (lo, up) = (w[0], w[0].to_ascii_uppercase());
    let last = n.len().checked_sub(w.len())?;
    let mut i = 0;
    while i <= last {
        i += n[i..=last].iter().position(|c| *c == lo || *c == up)?;
        if n[i + 1..i + w.len()].iter().zip(&w[1..]).all(|(a, b)| a.to_ascii_lowercase() == *b) {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn glob(g: &[char], s: &[char]) -> bool {
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < s.len() {
        if i < g.len() && (g[i] == '?' || (g[i] == s[j] && g[i] != '*')) {
            i += 1;
            j += 1;
        } else if i < g.len() && g[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if let Some((a, b)) = star {
            i = a + 1;
            j = b + 1;
            star = Some((a, b + 1));
        } else {
            return false;
        }
    }
    g[i..].iter().all(|c| *c == '*')
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub folder: String,
    pub dir: bool,
}
impl Found {
    pub fn path(&self) -> String {
        format!("{}\\{}", self.folder.trim_end_matches('\\'), self.name)
    }
}

/// Best `max` matches over all volumes, and how many matched altogether.
pub fn search(vols: &[Vol], q: &Query, max: usize) -> (Vec<Found>, usize) {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).min(8);
    // (rank, name length, volume, entry): the natural order is the display order
    let mut all: Vec<(u32, u16, u16, u32)> = std::thread::scope(|s| {
        let mut jobs = vec![];
        for (vi, v) in vols.iter().enumerate() {
            let size = (v.ents.len() / threads + 1).max(20_000);
            for (ci, chunk) in v.ents.chunks(size).enumerate() {
                jobs.push(s.spawn(move || {
                    let mut out = vec![];
                    let mut seen = HashMap::new();
                    for (i, e) in chunk.iter().enumerate() {
                        if e.flags & DEAD == 0 {
                            if let Some(r) = q.rank(v, e, &mut seen) {
                                out.push((r, e.len, vi as u16, (ci * size + i) as u32));
                            }
                        }
                    }
                    out
                }));
            }
        }
        jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
    });
    let total = all.len();
    // A few extra, because entries whose folder is unknown are dropped below.
    let take = (max + 200).min(total);
    if take < total {
        all.select_nth_unstable(take);
        all.truncate(take);
    }
    all.sort_unstable();
    let found = all.iter().filter_map(|(_, _, v, i)| {
        let (v, e) = (&vols[*v as usize], &vols[*v as usize].ents[*i as usize]);
        Some(Found { name: String::from_utf8_lossy(v.name(e)).into_owned(), folder: v.folder(e)?, dir: e.flags & DIR != 0 })
    }).take(max).collect();
    (found, total)
}

// ---- change records as Windows delivers them (USN_RECORD_V2) ----

pub struct Change {
    pub rec: u32,
    pub parent: u32,
    pub reason: u32,
    pub usn: i64,
    pub dir: bool,
    pub name: String,
}
/// Splits a buffer of USN_RECORD_V2 entries. Stops at anything malformed.
pub fn changes(mut b: &[u8]) -> Vec<Change> {
    let mut v = vec![];
    while b.len() >= 60 {
        let u16_ = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32_ = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let u64_ = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        let len = u32_(0) as usize;
        let (nl, no) = (u16_(56) as usize, u16_(58) as usize);
        if len < 60 || len > b.len() || no + nl > len {
            break;
        }
        // The low 48 bits are the record number, the rest counts reuse.
        let rec = |x: u64| u32::try_from(x & 0xFFFF_FFFF_FFFF).unwrap_or(NONE);
        if u16_(4) == 2 {
            let w: Vec<u16> = b[no..no + nl].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            v.push(Change { rec: rec(u64_(8)), parent: rec(u64_(16)), usn: u64_(24) as i64, reason: u32_(40),
                dir: u32_(52) & 0x10 != 0, name: String::from_utf16_lossy(&w) });
        }
        b = &b[len..];
    }
    v
}
/// Applies one entry of the live log.
pub fn apply(v: &mut Vol, c: &Change) -> bool {
    const CREATED: u32 = 0x100;
    const DELETED: u32 = 0x200;
    const NEW_NAME: u32 = 0x2000;
    if c.reason & DELETED != 0 {
        v.remove(c.rec);
    } else if c.reason & (CREATED | NEW_NAME) != 0 {
        v.upsert(c.rec, c.parent, &c.name, c.dir);
    } else {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vol {
        let mut v = Vol::new(b'C', Mark { serial: 7, journal: 9, usn: 100 });
        // children before their folder, as happens on real disks
        v.upsert(40, 30, "Annual Report 2026.PDF", false);
        v.upsert(30, 20, "Work", true);
        v.upsert(20, ROOT, "Users", true);
        v.upsert(41, 30, "report.txt", false);
        v.upsert(42, 30, "myReport.docx", false);
        v.upsert(43, 20, "ছবি অ্যালবাম.jpg", false);
        v.upsert(44, 20, "ÉTÉ.png", false);
        v.upsert(45, 999, "report orphan", false);
        v
    }
    fn names(v: &Vol, q: &str) -> Vec<String> {
        search(std::slice::from_ref(v), &Query::parse(q).unwrap(), 50).0.into_iter().map(|f| f.name).collect()
    }

    #[test]
    fn finds_and_ranks() {
        let v = sample();
        assert_eq!(names(&v, "report"), ["report.txt", "myReport.docx", "Annual Report 2026.PDF"]);
        assert_eq!(names(&v, "REPORT annual"), ["Annual Report 2026.PDF"]);
        assert_eq!(names(&v, "*.pdf"), ["Annual Report 2026.PDF"]);
        assert_eq!(names(&v, "ext:txt;docx"), ["report.txt", "myReport.docx"]);
        assert_eq!(names(&v, "folder: w"), ["Work"]);
        assert_eq!(names(&v, "file:work"), Vec::<String>::new());
        assert_eq!(names(&v, "ছবি"), ["ছবি অ্যালবাম.jpg"]);
        assert_eq!(names(&v, "été"), ["ÉTÉ.png"]);
        assert_eq!(names(&v, "work\\rep"), ["report.txt"]);
        assert_eq!(names(&v, "users\\work\\ rep"), ["report.txt", "myReport.docx", "Annual Report 2026.PDF"]);
        assert_eq!(names(&v, "\"report 2026\""), ["Annual Report 2026.PDF"]);
        assert!(Query::parse("  ").is_none());
        let f = &search(std::slice::from_ref(&v), &Query::parse("report.txt").unwrap(), 5).0[0];
        assert_eq!(f.path(), "C:\\Users\\Work\\report.txt");
        let top = &search(std::slice::from_ref(&v), &Query::parse("users").unwrap(), 5).0[0];
        assert_eq!(top.path(), "C:\\Users");
    }
    #[test]
    fn follows_changes() {
        let mut v = sample();
        v.upsert(30, 20, "Archive", true); // renaming a folder moves everything below it
        assert_eq!(search(std::slice::from_ref(&v), &Query::parse("report.txt").unwrap(), 5).0[0].folder, "C:\\Users\\Archive");
        v.remove(41);
        assert_eq!(names(&v, "report.txt"), Vec::<String>::new());
        v.upsert(41, 20, "reused.txt", false);
        assert_eq!(names(&v, "reused"), ["reused.txt"]);
        assert_eq!(v.len(), 8);
    }
    #[test]
    fn survives_saving() {
        let mut v = sample();
        v.upsert(30, 20, "Archive", true);
        v.remove(42);
        let mut b = vec![];
        v.save(&mut b).unwrap();
        let w = Vol::load(&mut &b[..]).unwrap();
        assert_eq!((w.mark, w.len(), w.letter), (v.mark, v.len(), v.letter));
        assert_eq!(names(&w, "report"), names(&v, "report"));
        assert!(Vol::load(&mut &b[..b.len() - 3]).is_err());
    }
    #[test]
    fn reads_windows_records() {
        let rec = |frn: u64, parent: u64, reason: u32, attr: u32, name: &str| {
            let n: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let len = (60 + n.len()).div_ceil(8) * 8;
            let mut b = vec![0u8; len];
            b[0..4].copy_from_slice(&(len as u32).to_le_bytes());
            b[4] = 2;
            b[8..16].copy_from_slice(&frn.to_le_bytes());
            b[16..24].copy_from_slice(&parent.to_le_bytes());
            b[40..44].copy_from_slice(&reason.to_le_bytes());
            b[52..56].copy_from_slice(&attr.to_le_bytes());
            b[56..58].copy_from_slice(&(n.len() as u16).to_le_bytes());
            b[58..60].copy_from_slice(&60u16.to_le_bytes());
            b[60..60 + n.len()].copy_from_slice(&n);
            b
        };
        let mut b = rec(0x0007_0000_0000_0064, 0x0005_0000_0000_0005, 0x100, 0x10, "নতুন");
        b.extend(rec(0x0001_0000_0000_0065, 0x0007_0000_0000_0064, 0x2000, 0x20, "a.txt"));
        b.extend([1, 2, 3]); // trailing garbage
        let c = changes(&b);
        let mut v = Vol::new(b'D', Mark::default());
        assert_eq!(c.iter().filter(|c| apply(&mut v, c)).count(), 2);
        assert_eq!(search(&[v], &Query::parse("a.txt").unwrap(), 5).0[0].path(), "D:\\নতুন\\a.txt");
    }
    #[test]
    #[ignore = "speed measurement: cargo test --release -- --ignored --nocapture"]
    fn speed() {
        let words = ["report", "Invoice", "photo", "index", "main", "backup", "ছবি", "Project", "data", "test", "module", "config"];
        let exts = ["txt", "js", "png", "dll", "rs", "pdf", "json", "py"];
        let mut v = Vol::new(b'C', Mark::default());
        let mut x = 1u32;
        for i in 0..1_000_000u32 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let a = words[(x >> 8) as usize % words.len()];
            let b = words[(x >> 16) as usize % words.len()];
            let dir = i % 10 == 0;
            let parent = if i < 100 { ROOT } else { 100 + (x % (i / 10 + 1)) * 10 % i.max(1) / 10 * 10 };
            let name = if dir { format!("{a}_{i}") } else { format!("{a}-{b}{i}.{}", exts[(x >> 24) as usize % 8]) };
            v.upsert(100 + i, if parent >= 100 + i { ROOT } else { parent }, &name, dir);
        }
        v.shrink();
        println!("1,000,000 files use {} MB", v.bytes() >> 20);
        for q in ["e", "re", "report", "zzzz", "photo 99", "*.pdf", "ext:pdf invoice", "config\\data"] {
            let q2 = Query::parse(q).unwrap();
            let t = std::time::Instant::now();
            let (_, n) = search(std::slice::from_ref(&v), &q2, 1000);
            println!("{q:>16}: {n:>7} matches in {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
        }
        let mut b = vec![];
        v.save(&mut b).unwrap();
        let t = std::time::Instant::now();
        Vol::load(&mut &b[..]).unwrap();
        println!("reopening the saved index: {:.0} ms ({} MB)", t.elapsed().as_secs_f64() * 1000.0, b.len() >> 20);
    }
}
