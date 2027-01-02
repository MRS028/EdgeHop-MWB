// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! What GitHub says about the newest release, and whether a download really is that release.
use crate::net::err;
use sha2::{Digest, Sha256};
use std::io;

pub const PROGRAMS: [&str; 2] = ["edgehop.exe", "edgehop-cli.exe"];
pub const MAX_SIZE: u64 = 64 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: &'static str,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// Without the leading "v".
    pub version: String,
    pub assets: Vec<Asset>,
}

fn numbers(v: &str) -> Option<[u64; 3]> {
    let mut n = [0; 3];
    let mut parts = v.trim().trim_start_matches(['v', 'V']).split('.');
    for slot in &mut n {
        match parts.next() {
            Some(p) => *slot = p.parse().ok()?,
            None => break,
        }
    }
    parts.next().is_none().then_some(n)
}
pub fn newer(candidate: &str, current: &str) -> bool {
    matches!((numbers(candidate), numbers(current)), (Some(a), Some(b)) if a > b)
}

/// Reads GitHub's answer. `base` is where the programs must come from.
/// Ok(None): there is nothing newer than `current`.
pub fn parse(json: &[u8], current: &str, base: &str) -> io::Result<Option<Release>> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(err)?;
    let tag = v["tag_name"].as_str().ok_or_else(|| err("the answer names no version"))?;
    if v["draft"] == true || v["prerelease"] == true || !newer(tag, current) {
        return Ok(None);
    }
    let mut assets = vec![];
    for name in PROGRAMS {
        let a = v["assets"].as_array().into_iter().flatten().find(|a| a["name"] == name)
            .ok_or_else(|| err(format!("release {tag} has no {name}")))?;
        let url = a["browser_download_url"].as_str().filter(|u| u.starts_with(base)).ok_or_else(|| err(format!("unexpected address for {name}")))?;
        let size = a["size"].as_u64().filter(|s| (1..=MAX_SIZE).contains(s)).ok_or_else(|| err(format!("unexpected size of {name}")))?;
        let sha256 = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).filter(|h| h.len() == 64)
            .ok_or_else(|| err(format!("no checksum for {name}")))?.to_ascii_lowercase();
        assets.push(Asset { name, url: url.into(), size, sha256 });
    }
    Ok(Some(Release { version: tag.trim_start_matches(['v', 'V']).into(), assets }))
}

impl Asset {
    pub fn verify(&self, data: &[u8]) -> io::Result<()> {
        let sum: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
        if data.len() as u64 == self.size && data.starts_with(b"MZ") && sum == self.sha256 {
            Ok(())
        } else {
            Err(err(format!("{} arrived damaged", self.name)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const BASE: &str = "https://github.com/x/y/releases/download/";

    fn answer(tag: &str, url: &str, digest: &str) -> Vec<u8> {
        let a = |n: &str| serde_json::json!({"name": n, "browser_download_url": format!("{url}{tag}/{n}"), "size": 5, "digest": digest});
        serde_json::to_vec(&serde_json::json!({"tag_name": tag, "draft": false, "prerelease": false, "assets": [a("edgehop-cli.exe"), a("edgehop.exe")]})).unwrap()
    }
    #[test]
    fn versions() {
        assert!(newer("v1.10.0", "1.9.9"));
        assert!(newer("v2", "1.9.9"));
        assert!(!newer("v1.1.0", "1.1.0"));
        assert!(!newer("v1.0.9", "1.1.0"));
        assert!(!newer("nightly", "1.1.0"));
        assert!(!newer("v1.2.0-beta", "1.1.0"));
    }
    #[test]
    fn answers() {
        let sum = format!("sha256:{:x<64}", "");
        let r = parse(&answer("v1.2.0", BASE, &sum), "1.1.0", BASE).unwrap().unwrap();
        assert_eq!((r.version.as_str(), r.assets[0].name, r.assets.len()), ("1.2.0", "edgehop.exe", 2));
        assert_eq!(parse(&answer("v1.1.0", BASE, &sum), "1.1.0", BASE).unwrap(), None);
        assert!(parse(&answer("v1.2.0", "https://evil.example/", &sum), "1.1.0", BASE).is_err());
        assert!(parse(&answer("v1.2.0", BASE, ""), "1.1.0", BASE).is_err());
        assert!(parse(b"<html>", "1.1.0", BASE).is_err());
    }
    #[test]
    fn downloads() {
        let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"; // "abc"
        let a = Asset { name: "edgehop.exe", url: String::new(), size: 3, sha256: sha256.into() };
        assert!(a.verify(b"abc").is_err()); // right checksum, but not a program
        let data = b"MZ123";
        let sum: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
        let a = Asset { size: 5, sha256: sum, ..a };
        assert!(a.verify(data).is_ok());
        assert!(a.verify(b"MZ124").is_err());
    }
}
