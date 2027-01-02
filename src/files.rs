// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! File browsing and transfer, both ends.
use crate::net::{err, Rx, Tx};
use crate::proto::{Entry, Item, Req, Resp};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CHUNK: usize = 256 * 1024;

#[derive(Default)]
pub struct Progress {
    pub total: AtomicU64,
    pub done: AtomicU64,
    pub cancel: AtomicBool,
}
impl Progress {
    pub fn reset(&self) {
        self.total.store(0, Relaxed);
        self.done.store(0, Relaxed);
        self.cancel.store(false, Relaxed);
    }
    fn step(&self, n: usize) -> io::Result<()> {
        self.done.fetch_add(n as u64, Relaxed);
        if self.cancel.load(Relaxed) { Err(err("cancelled")) } else { Ok(()) }
    }
}

struct Node {
    path: PathBuf,
    rel: String,
    dir: bool,
    size: u64,
}

fn mtime(m: &fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

fn walk(path: &Path, rel: String, out: &mut Vec<Node>) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if m.is_symlink() {
        return Ok(()); // links and junctions could loop or point elsewhere
    }
    out.push(Node { path: path.into(), rel: rel.clone(), dir: m.is_dir(), size: if m.is_dir() { 0 } else { m.len() } });
    if m.is_dir() {
        for e in fs::read_dir(path)? {
            let e = e?;
            let name = e.file_name().into_string().map_err(|_| err("file name is not valid Unicode"))?;
            walk(&e.path(), format!("{rel}/{name}"), out)?;
        }
    }
    Ok(())
}

fn collect(roots: &[String]) -> io::Result<Vec<Node>> {
    let mut v = vec![];
    for r in roots {
        let p = Path::new(r);
        let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| err(format!("cannot copy a whole drive: {r}")))?;
        walk(p, name.to_string(), &mut v).map_err(|e| err(format!("{r}: {e}")))?;
    }
    Ok(v)
}

/// (bytes, files) below these paths.
pub fn measure(roots: &[String]) -> io::Result<(u64, u64)> {
    let v = collect(roots)?;
    Ok((v.iter().map(|n| n.size).sum(), v.iter().filter(|n| !n.dir).count() as u64))
}

fn send_nodes(tx: &mut Tx, nodes: &[Node], p: &Progress) -> io::Result<()> {
    let bytes = nodes.iter().map(|n| n.size).sum();
    p.total.store(bytes, Relaxed);
    tx.send(&Item::Begin { bytes, files: nodes.iter().filter(|n| !n.dir).count() as u64 })?;
    let mut buf = vec![0u8; CHUNK];
    for n in nodes {
        if n.dir {
            tx.send(&Item::Dir(n.rel.clone()))?;
            continue;
        }
        let mt = fs::metadata(&n.path).map(|m| mtime(&m)).unwrap_or(0);
        tx.send(&Item::File { rel: n.rel.clone(), size: n.size, mtime: mt })?;
        let mut error = None;
        match File::open(&n.path) {
            Err(e) => error = Some(e.to_string()),
            Ok(mut f) => {
                let mut left = n.size;
                while left > 0 {
                    let want = left.min(CHUNK as u64) as usize;
                    match f.read(&mut buf[..want]) {
                        Ok(0) => {
                            error = Some("file became shorter while copying".into());
                            break;
                        }
                        Ok(k) => {
                            tx.send(&Item::Data(buf[..k].to_vec()))?;
                            left -= k as u64;
                            p.step(k)?;
                        }
                        Err(e) => {
                            error = Some(e.to_string());
                            break;
                        }
                    }
                }
            }
        }
        tx.send(&Item::FileEnd { error })?;
    }
    tx.send(&Item::End)
}

/// Turns a name from the network into a path that cannot leave `dir`.
fn safe_parts(rel: &str) -> io::Result<Vec<&str>> {
    let v: Vec<&str> = rel.split('/').collect();
    if v.iter().any(|c| c.is_empty() || *c == "." || *c == ".." || c.contains(['\\', ':', '\0'])) {
        return Err(err(format!("refused unsafe file name: {rel}")));
    }
    Ok(v)
}

fn unique(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if fs::symlink_metadata(&p).is_err() {
        return p;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    (2..).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| fs::symlink_metadata(p).is_err()).unwrap()
}

/// Receives a tree into `dir`; returns the top-level paths created and any per-file problems.
fn recv_tree(rx: &mut Rx, dir: &Path, overwrite: bool, p: &Progress) -> io::Result<(Vec<PathBuf>, Vec<String>)> {
    let Item::Begin { bytes, .. } = rx.recv()? else { return Err(err("unexpected data")) };
    p.total.store(bytes, Relaxed);
    let mut early: Option<io::Error> = None;
    if let Err(e) = fs::create_dir_all(dir) {
        early = Some(e);
    } else if free_space(dir).is_some_and(|f| f < bytes) {
        early = Some(err("not enough free disk space"));
    }
    if let Some(e) = early {
        return Err(e);
    }
    let mut roots: Vec<(String, PathBuf)> = vec![];
    let mut problems = vec![];
    let mut place = |rel: &str| -> io::Result<PathBuf> {
        let parts = safe_parts(rel)?;
        let root = match roots.iter().find(|r| r.0 == parts[0]) {
            Some(r) => r.1.clone(),
            None => {
                let r = if overwrite { dir.join(parts[0]) } else { unique(dir, parts[0]) };
                roots.push((parts[0].into(), r.clone()));
                r
            }
        };
        Ok(parts[1..].iter().fold(root, |a, c| a.join(c)))
    };
    loop {
        match rx.recv()? {
            Item::Dir(rel) => fs::create_dir_all(place(&rel)?)?,
            Item::File { rel, size, mtime } => {
                let dst = place(&rel)?;
                let mut tmp = dst.clone().into_os_string();
                tmp.push(".edgehop-part");
                let tmp = PathBuf::from(tmp);
                let r = (|| -> io::Result<Option<String>> {
                    let mut f = File::create(&tmp)?;
                    let mut got = 0u64;
                    let error = loop {
                        match rx.recv()? {
                            Item::Data(b) => {
                                f.write_all(&b)?;
                                got += b.len() as u64;
                                p.step(b.len())?;
                            }
                            Item::FileEnd { error } => break error,
                            _ => return Err(err("unexpected data")),
                        }
                    };
                    if error.is_some() {
                        return Ok(error);
                    }
                    if got != size {
                        return Err(err("size mismatch"));
                    }
                    if mtime > 0 {
                        let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(mtime as u64));
                    }
                    drop(f);
                    fs::rename(&tmp, &dst)?;
                    Ok(None)
                })();
                match r {
                    Ok(None) => {}
                    Ok(Some(e)) => {
                        let _ = fs::remove_file(&tmp);
                        problems.push(format!("{rel}: {e}"));
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&tmp);
                        return Err(err(format!("{rel}: {e}")));
                    }
                }
            }
            Item::End => break,
            _ => return Err(err("unexpected data")),
        }
    }
    Ok((roots.into_iter().map(|r| r.1).collect(), problems))
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (ok != 0).then_some(free)
}
#[cfg(not(windows))]
fn free_space(_: &Path) -> Option<u64> {
    None
}

fn list(path: &str) -> io::Result<Vec<Entry>> {
    #[cfg(windows)]
    if path.is_empty() {
        let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        return Ok((0..26u8).filter(|i| mask >> i & 1 == 1)
            .map(|i| Entry { name: format!("{}:\\", (b'A' + i) as char), dir: true, size: 0, mtime: 0 }).collect());
    }
    let mut v = vec![];
    for e in fs::read_dir(path)? {
        let Ok(e) = e else { continue };
        let Ok(name) = e.file_name().into_string() else { continue };
        // metadata() of the target, so a linked folder can still be opened
        let Ok(m) = fs::metadata(e.path()).or_else(|_| e.metadata()) else { continue };
        v.push(Entry { name, dir: m.is_dir(), size: if m.is_dir() { 0 } else { m.len() }, mtime: mtime(&m) });
    }
    v.sort_by_key(|e| (!e.dir, e.name.to_lowercase()));
    Ok(v)
}

#[cfg(windows)]
fn delete(paths: &[String]) -> io::Result<()> {
    crate::win::util::recycle(paths)
}
#[cfg(not(windows))]
fn delete(paths: &[String]) -> io::Result<()> {
    for p in paths {
        if fs::metadata(p)?.is_dir() { fs::remove_dir_all(p)? } else { fs::remove_file(p)? }
    }
    Ok(())
}

fn rename(from: &str, to: &str) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() && !from.eq_ignore_ascii_case(to) {
        return Err(err("a file with that name already exists"));
    }
    fs::rename(from, to)
}

/// Serves one file session. `may_get` decides whether a set of paths may be read at all.
pub fn serve(tx: &mut Tx, rx: &mut Rx, full: bool, may_get: impl Fn(&[String]) -> bool) -> io::Result<()> {
    let p = Progress::default();
    loop {
        let req: Req = match rx.recv() {
            Ok(r) => r,
            Err(_) => return Ok(()),
        };
        let allowed = full || matches!(&req, Req::Get(v) if may_get(v));
        if !allowed {
            tx.send(&Resp::Err("file access is turned off on the other PC".into()))?;
            continue;
        }
        let r = match req {
            Req::List(d) => match list(&d) {
                Ok(v) => {
                    tx.send(&Resp::List(v))?;
                    continue;
                }
                Err(e) => Err(e),
            },
            Req::Mkdir(d) => fs::create_dir(d),
            Req::Rename { from, to } => rename(&from, &to),
            Req::Delete(v) => delete(&v),
            Req::Get(v) => match collect(&v) {
                Ok(n) => {
                    tx.send(&Resp::Ok)?;
                    send_nodes(tx, &n, &p)?;
                    continue;
                }
                Err(e) => Err(e),
            },
            Req::Put { dir, overwrite } => {
                tx.send(&Resp::Ok)?;
                match recv_tree(rx, Path::new(&dir), overwrite, &p) {
                    Ok((_, bad)) if bad.is_empty() => Ok(()),
                    Ok((_, bad)) => Err(err(bad.join("\n"))),
                    Err(e) => {
                        // The sender is still streaming: tell it why, then drain so the reason gets through.
                        tx.send(&Resp::Err(e.to_string()))?;
                        while !matches!(rx.recv::<Item>()?, Item::End) {}
                        return Ok(());
                    }
                }
            }
        };
        tx.send(&match r {
            Ok(()) => Resp::Ok,
            Err(e) => Resp::Err(e.to_string()),
        })?;
    }
}

/// Client side of a file session.
pub struct Session {
    pub tx: Tx,
    pub rx: Rx,
}
impl Session {
    fn ask(&mut self, r: &Req) -> io::Result<Resp> {
        self.tx.send(r)?;
        match self.rx.recv()? {
            Resp::Err(e) => Err(err(e)),
            r => Ok(r),
        }
    }
    pub fn simple(&mut self, r: &Req) -> io::Result<()> {
        self.ask(r).map(|_| ())
    }
    pub fn list(&mut self, d: &str) -> io::Result<Vec<Entry>> {
        match self.ask(&Req::List(d.into()))? {
            Resp::List(v) => Ok(v),
            _ => Err(err("unexpected reply")),
        }
    }
    pub fn get(&mut self, remote: Vec<String>, into: &Path, overwrite: bool, p: &Progress) -> io::Result<(Vec<PathBuf>, Vec<String>)> {
        p.reset();
        self.simple(&Req::Get(remote))?;
        recv_tree(&mut self.rx, into, overwrite, p)
    }
    pub fn put(&mut self, local: &[String], dir: &str, overwrite: bool, p: &Progress) -> io::Result<()> {
        p.reset();
        let nodes = collect(local)?;
        self.simple(&Req::Put { dir: dir.into(), overwrite })?;
        send_nodes(&mut self.tx, &nodes, p)?;
        match self.rx.recv()? {
            Resp::Err(e) => Err(err(e)),
            _ => Ok(()),
        }
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsafe_names() {
        for bad in ["../x", "a/../../x", "/etc", "C:/x", "a\\..\\b", "a//b", ".", ""] {
            assert!(safe_parts(bad).is_err(), "{bad}");
        }
        assert!(safe_parts("ছবি/a b.txt").is_ok());
    }
}
