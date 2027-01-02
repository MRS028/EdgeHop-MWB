// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Fills the index from Windows: the NTFS file table in one go, then only what changed since.
use super::util::*;
use crate::index::{self, Mark, Query, Vol, ROOT};
use crate::net::err;
use crate::proto::{Answer, Hit};
use std::io::{self, Read, Write};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::DeviceIoControl;

const QUERY_JOURNAL: u32 = 0x0009_00F4;
const CREATE_JOURNAL: u32 = 0x0009_00E7;
const ENUM_USN: u32 = 0x0009_00B3;
const READ_JOURNAL: u32 = 0x0009_00BB;
const NOT_ACTIVE: i32 = 1179;
const MAGIC: &[u8; 8] = b"EHINDEX1";
const MAX_HITS: usize = 1000;

struct Drive(HANDLE);
impl Drop for Drive {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
impl Drive {
    fn open(letter: u8) -> io::Result<Drive> {
        let h = unsafe {
            CreateFileW(wide(format!("\\\\.\\{}:", letter as char)).as_ptr(), GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, null(), OPEN_EXISTING, 0, null_mut())
        };
        if h == INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) } else { Ok(Drive(h)) }
    }
    fn ask(&self, code: u32, input: &[u8], out: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        let ok = unsafe {
            DeviceIoControl(self.0, code, if input.is_empty() { null() } else { input.as_ptr() as _ }, input.len() as u32,
                if out.is_empty() { null_mut() } else { out.as_mut_ptr() as _ }, out.len() as u32, &mut n, null_mut())
        };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
    }
    /// (journal id, oldest position still available, next position)
    fn journal(&self) -> io::Result<(u64, i64, i64)> {
        let mut b = [0u8; 80];
        if let Err(e) = self.ask(QUERY_JOURNAL, &[], &mut b) {
            if e.raw_os_error() != Some(NOT_ACTIVE) {
                return Err(e);
            }
            // Drives without a change log get one (32 MB), as other instant search tools do too.
            let mut c = [0u8; 16];
            c[..8].copy_from_slice(&(32u64 << 20).to_le_bytes());
            c[8..].copy_from_slice(&(4u64 << 20).to_le_bytes());
            self.ask(CREATE_JOURNAL, &c, &mut [])?;
            self.ask(QUERY_JOURNAL, &[], &mut b)?;
        }
        let q = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        Ok((q(0), q(8) as i64, q(16) as i64))
    }
}

/// (serial number, file system)
fn volume_info(letter: u8) -> Option<(u32, String)> {
    let (mut serial, mut fs) = (0, [0u16; 32]);
    let ok = unsafe {
        GetVolumeInformationW(wide(format!("{}:\\", letter as char)).as_ptr(), null_mut(), 0, &mut serial, null_mut(), null_mut(), fs.as_mut_ptr(), 32)
    };
    (ok != 0).then(|| (serial, from_wide(&fs)))
}

fn read_table(letter: u8, serial: u32) -> io::Result<Vol> {
    let d = Drive::open(letter)?;
    let (journal, _, next) = d.journal()?;
    let mut v = Vol::new(letter, Mark { serial, journal, usn: next });
    let mut out = vec![0u8; 1 << 20];
    let mut from = 0u64;
    loop {
        let mut q = [0u8; 24]; // MFT_ENUM_DATA_V0
        q[..8].copy_from_slice(&from.to_le_bytes());
        q[16..].copy_from_slice(&next.to_le_bytes());
        match d.ask(ENUM_USN, &q, &mut out) {
            Ok(n) if n > 8 => {
                for c in index::changes(&out[8..n]) {
                    if c.rec != ROOT {
                        v.upsert(c.rec, c.parent, &c.name, c.dir);
                    }
                }
                from = u64::from_le_bytes(out[..8].try_into().unwrap());
            }
            Ok(_) => break,
            Err(e) if e.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) => break,
            Err(e) => return Err(e),
        }
    }
    v.shrink();
    Ok(v)
}

/// Applies everything that happened since `v.mark`. Err means the volume must be read anew.
fn catch_up(v: &mut Vol) -> io::Result<bool> {
    if v.mark.journal == 0 {
        return Ok(false);
    }
    let d = Drive::open(v.letter)?;
    let (id, first, next) = d.journal()?;
    if id != v.mark.journal || v.mark.usn < first || v.mark.usn > next {
        return Err(err("the change log was restarted"));
    }
    let mut out = vec![0u8; 256 * 1024];
    let mut changed = false;
    while v.mark.usn < next {
        let mut q = [0u8; 40]; // READ_USN_JOURNAL_DATA_V0
        q[..8].copy_from_slice(&v.mark.usn.to_le_bytes());
        q[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        q[32..].copy_from_slice(&id.to_le_bytes());
        let n = d.ask(READ_JOURNAL, &q, &mut out)?;
        if n < 8 {
            break;
        }
        for c in index::changes(&out[8..n]) {
            changed |= index::apply(v, &c);
        }
        let to = i64::from_le_bytes(out[..8].try_into().unwrap());
        if to <= v.mark.usn {
            break;
        }
        v.mark.usn = to;
    }
    Ok(changed)
}

/// For drives that are not NTFS (exFAT, ReFS): visit every folder.
fn walk(letter: u8) -> Vol {
    let mut v = Vol::new(letter, Mark::default());
    let mut todo = vec![(std::path::PathBuf::from(format!("{}:\\", letter as char)), ROOT)];
    let mut rec = 100;
    while let Some((dir, parent)) = todo.pop() {
        let Ok(list) = std::fs::read_dir(&dir) else { continue };
        for e in list.flatten() {
            let (Ok(t), Ok(name)) = (e.file_type(), e.file_name().into_string()) else { continue };
            v.upsert(rec, parent, &name, t.is_dir());
            if t.is_dir() && !t.is_symlink() {
                todo.push((e.path(), rec));
            }
            rec += 1;
        }
    }
    v.shrink();
    v
}

fn drives() -> Vec<u8> {
    let mask = unsafe { GetLogicalDrives() };
    let only = if cfg!(feature = "testhooks") { std::env::var("EDGEHOP_DRIVES").ok() } else { None };
    (0..26u8).filter(|i| mask >> i & 1 == 1).map(|i| b'A' + i)
        .filter(|l| only.as_ref().map_or_else(
            || unsafe { GetDriveTypeW(wide(format!("{}:\\", *l as char)).as_ptr()) } == 3, // fixed disks
            |o| o.as_bytes().contains(l)))
        .collect()
}

fn cache() -> std::path::PathBuf {
    crate::config::dir().join("index.bin")
}

pub struct Index {
    vols: Vec<Vol>,
    fresh: Instant,
    dirty: bool,
}

/// One index per process, loaded on first use.
static SHARED: Mutex<Option<Index>> = Mutex::new(None);

impl Index {
    fn open() -> Index {
        let saved: Vec<Vol> = (|| {
            let mut r = io::BufReader::with_capacity(1 << 20, std::fs::File::open(cache())?);
            let mut m = [0u8; 9];
            r.read_exact(&mut m)?;
            if &m[..8] != MAGIC {
                return Err(err("unknown index file"));
            }
            (0..m[8]).map(|_| Vol::load(&mut r)).collect::<io::Result<Vec<_>>>()
        })().unwrap_or_default();
        let mut saved: Vec<Option<Vol>> = saved.into_iter().map(Some).collect();
        let mut i = Index { vols: vec![], fresh: Instant::now(), dirty: false };
        for l in drives() {
            let Some((serial, fs)) = volume_info(l) else { continue };
            let old = saved.iter_mut().find(|v| v.as_ref().is_some_and(|v| v.letter == l && v.mark.serial == serial)).and_then(Option::take);
            if let Some(mut v) = old {
                if v.mark.journal != 0 && catch_up(&mut v).is_ok() {
                    i.vols.push(v);
                    continue;
                }
            }
            let t = Instant::now();
            let v = if fs == "NTFS" { read_table(l, serial) } else { Err(err(format!("{fs} drive"))) };
            let v = v.unwrap_or_else(|e| {
                log(format!("search: visiting every folder of {}: ({e})", l as char));
                walk(l)
            });
            log(format!("search: {}: has {} files, read in {} ms", l as char, v.len(), t.elapsed().as_millis()));
            i.vols.push(v);
            i.dirty = true;
        }
        i
    }
    /// Returns true if anything changed.
    pub fn refresh(&mut self) -> bool {
        self.fresh = Instant::now();
        let mut any = false;
        for v in &mut self.vols {
            match catch_up(v) {
                Ok(c) => any |= c,
                Err(e) => {
                    log(format!("search: reading {}: again ({e})", v.letter as char));
                    if let Ok(n) = read_table(v.letter, v.mark.serial) {
                        *v = n;
                        any = true;
                    }
                }
            }
        }
        self.dirty |= any;
        any
    }
    pub fn answer(&mut self, text: &str) -> Answer {
        if self.fresh.elapsed().as_millis() > 300 {
            self.refresh();
        }
        let files = self.vols.iter().map(|v| v.len() as u64).sum();
        let Some(q) = Query::parse(text) else { return Answer { files, ..Default::default() } };
        let t = Instant::now();
        let (found, total) = index::search(&self.vols, &q, MAX_HITS);
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        let hits = found.into_iter().map(|f| Hit { name: f.name, folder: f.folder, dir: f.dir, size: 0, mtime: 0 }).collect();
        Answer { hits, total: total as u64, files, ms, error: None }
    }
    fn save(&mut self) {
        if !self.dirty {
            return;
        }
        let r = (|| -> io::Result<()> {
            let tmp = cache().with_extension(format!("{}.tmp", std::process::id()));
            let mut w = io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
            // Drives without a change log are visited again anyway; saving them would only show old names.
            let keep: Vec<&Vol> = self.vols.iter().filter(|v| v.mark.journal != 0).collect();
            w.write_all(MAGIC)?;
            w.write_all(&[keep.len() as u8])?;
            for v in keep {
                v.save(&mut w)?;
            }
            w.flush()?;
            drop(w);
            std::fs::rename(&tmp, cache())
        })();
        match r {
            Ok(()) => self.dirty = false,
            Err(e) => log(format!("search: could not save the index: {e}")),
        }
    }
}

pub struct Guard(MutexGuard<'static, Option<Index>>);
impl std::ops::Deref for Guard {
    type Target = Index;
    fn deref(&self) -> &Index {
        self.0.as_ref().unwrap()
    }
}
impl std::ops::DerefMut for Guard {
    fn deref_mut(&mut self) -> &mut Index {
        self.0.as_mut().unwrap()
    }
}
/// The shared index. The first call reads the disk and may take a few seconds.
pub fn shared() -> Guard {
    let mut g = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        let mut i = Index::open();
        i.save();
        *g = Some(i);
    }
    Guard(g)
}
/// Saves the index and gives its memory back.
pub fn release() {
    if let Some(mut i) = SHARED.lock().unwrap_or_else(|e| e.into_inner()).take() {
        i.save();
    }
}

pub fn details(h: &mut Hit) {
    let p = std::path::Path::new(&h.folder).join(&h.name);
    if let Ok(m) = std::fs::symlink_metadata(p) {
        h.size = if h.dir { 0 } else { m.len() };
        h.mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    }
}
