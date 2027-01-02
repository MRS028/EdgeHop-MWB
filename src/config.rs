// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
use crate::proto::{Side, PORT};
use blake2::{Blake2s256, Digest};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::PathBuf;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const KEY_LEN: usize = 20;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub id: String,
    pub name: String,
    pub key: String,
    pub side: Side,
    pub side_ts: u64,
    /// Fixed address of the other PC; empty means find it automatically.
    pub peer_ip: String,
    pub port: u16,
    pub allow_shell: bool,
    pub allow_files: bool,
    pub sync_clipboard: bool,
    /// Copied files up to this size cross over by themselves; larger ones wait for the hotkey.
    pub auto_files_mb: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            id: random_text(16),
            name: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into()),
            key: String::new(),
            side: Side::Right,
            side_ts: 0,
            peer_ip: String::new(),
            port: PORT,
            allow_shell: true,
            allow_files: true,
            sync_clipboard: true,
            auto_files_mb: 200,
        }
    }
}

fn random_text(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("system random source");
    b.iter().map(|x| ALPHABET[(x & 31) as usize] as char).collect()
}

pub fn new_key() -> String {
    pretty_key(&random_text(KEY_LEN))
}
pub fn pretty_key(k: &str) -> String {
    let c: Vec<char> = k.chars().collect();
    c.chunks(4).map(|p| p.iter().collect::<String>()).collect::<Vec<_>>().join("-")
}
/// Accepts any case, spaces and dashes, and the usual look-alikes.
pub fn normalize_key(k: &str) -> Option<String> {
    let mut out = String::new();
    for c in k.chars() {
        let c = match c.to_ascii_uppercase() {
            '-' | ' ' | '\t' | '\r' | '\n' => continue,
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        if !c.is_ascii() || !ALPHABET.contains(&(c as u8)) {
            return None;
        }
        out.push(c);
    }
    (out.len() == KEY_LEN).then_some(out)
}

pub fn dir() -> PathBuf {
    #[cfg(any(feature = "testhooks", not(windows)))]
    if let Some(d) = std::env::var_os("EDGEHOP_HOME") {
        return d.into();
    }
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into())).join("EdgeHop")
}

impl Config {
    pub fn load() -> io::Result<Config> {
        serde_json::from_slice(&std::fs::read(dir().join("config.json"))?).map_err(crate::net::err)
    }
    pub fn save(&self) -> io::Result<()> {
        std::fs::create_dir_all(dir())?;
        let tmp = dir().join("config.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, dir().join("config.json"))
    }
    pub fn psk(&self) -> io::Result<[u8; 32]> {
        let k = normalize_key(&self.key).ok_or_else(|| crate::net::err("pairing code is missing or invalid"))?;
        let mut h = Blake2s256::new();
        h.update(b"edgehop pairing v1");
        h.update(k.as_bytes());
        Ok(h.finalize().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys() {
        let k = new_key();
        assert_eq!(k.len(), 24);
        let n = normalize_key(&k).unwrap();
        assert_eq!(normalize_key(&k.to_lowercase().replace('-', " ")).unwrap(), n);
        assert_eq!(normalize_key("OOOO-IIII-LLLL-0000-1111").unwrap(), "00001111111100001111");
        assert!(normalize_key("short").is_none());
        assert!(normalize_key("কখগ").is_none());
    }
}
