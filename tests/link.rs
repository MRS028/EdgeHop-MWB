// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
use edgehop::{files, net, proto::*};
use std::{fs, net::TcpListener, thread, time::Duration};

fn pair(k1: [u8; 32], k2: [u8; 32]) -> (std::io::Result<(net::Tx, net::Rx)>, std::io::Result<(net::Tx, net::Rx)>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let a = l.local_addr().unwrap();
    let t = thread::spawn(move || net::accept(l.accept().unwrap().0, &k2));
    (net::connect(a, &k1), t.join().unwrap())
}

#[test]
fn wrong_key_is_refused() {
    let (c, s) = pair([1; 32], [2; 32]);
    assert!(c.is_err() && s.is_err());
}

#[test]
fn big_message_and_tamper_free_roundtrip() {
    let (c, s) = pair([1; 32], [1; 32]);
    let (mut tx, _r) = c.unwrap();
    let (_t, mut rx) = s.unwrap();
    let big: Vec<u8> = (0..5_000_000u32).map(|i| (i * 7) as u8).collect();
    let b2 = big.clone();
    let h = thread::spawn(move || { tx.send(&Clip::Dib(b2)).unwrap(); tx.send(&Ctl::Move { dx: -5, dy: 9 }).unwrap(); });
    let Clip::Dib(got) = rx.recv().unwrap() else { panic!() };
    assert!(got == big);
    assert_eq!(rx.recv::<Ctl>().unwrap(), Ctl::Move { dx: -5, dy: 9 });
    h.join().unwrap();
}

fn session(full: bool, offered: Vec<String>) -> files::Session {
    let (c, s) = pair([3; 32], [3; 32]);
    let (mut tx, mut rx) = s.unwrap();
    thread::spawn(move || files::serve(&mut tx, &mut rx, full, |v| v.iter().all(|p| offered.contains(p))));
    let (tx, rx) = c.unwrap();
    rx.timeout(Some(Duration::from_secs(20))).unwrap();
    files::Session { tx, rx }
}

#[test]
fn trees_both_ways() {
    let base = std::env::temp_dir().join(format!("edgehop-t-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let src = base.join("src/ফোল্ডার");
    fs::create_dir_all(src.join("empty")).unwrap();
    fs::create_dir_all(src.join("sub")).unwrap();
    let big: Vec<u8> = (0..3_000_001u32).map(|i| (i ^ (i >> 7)) as u8).collect();
    fs::write(src.join("sub/big.bin"), &big).unwrap();
    fs::write(src.join("zero"), b"").unwrap();
    let s = |p: &std::path::Path| p.to_str().unwrap().to_string();
    let p = files::Progress::default();
    let mut f = session(true, vec![]);

    let (roots, bad) = f.get(vec![s(&src)], &base.join("down"), false, &p).unwrap();
    assert!(bad.is_empty());
    assert!(fs::read(roots[0].join("sub/big.bin")).unwrap() == big);
    assert!(roots[0].join("empty").is_dir() && roots[0].join("zero").is_file());
    // a second copy must not overwrite the first
    let (roots2, _) = f.get(vec![s(&src)], &base.join("down"), false, &p).unwrap();
    assert!(roots2[0].ends_with("ফোল্ডার (2)"));

    f.put(&[s(&src)], &s(&base.join("up")), false, &p).unwrap();
    assert!(fs::read(base.join("up/ফোল্ডার/sub/big.bin")).unwrap() == big);
    fs::write(src.join("zero"), b"v2").unwrap();
    f.put(&[s(&src.join("zero"))], &s(&base.join("up/ফোল্ডার")), true, &p).unwrap();
    assert_eq!(fs::read(base.join("up/ফোল্ডার/zero")).unwrap(), b"v2");

    let l = f.list(&s(&base.join("up/ফোল্ডার"))).unwrap();
    assert_eq!(l.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["empty", "sub", "zero"]);
    // a failed request must leave the session usable
    assert!(f.list("/no/such/place").is_err());
    let clash = Req::Rename { from: s(&base.join("up/ফোল্ডার/zero")), to: s(&base.join("up/ফোল্ডার/sub")) };
    assert!(f.simple(&clash).is_err());
    // upload into a place that cannot exist reports the reason instead of hanging
    assert!(f.put(&[s(&src)], &s(&src.join("zero/x")), false, &p).is_err());
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn offered_files_only_when_access_is_off() {
    let f1 = std::env::temp_dir().join(format!("edgehop-offer-{}", std::process::id()));
    fs::write(&f1, b"x").unwrap();
    let ok = f1.to_str().unwrap().to_string();
    let mut f = session(false, vec![ok.clone()]);
    let d = std::env::temp_dir().join(format!("edgehop-offer-d-{}", std::process::id()));
    let p = files::Progress::default();
    assert!(f.list("/").is_err());
    assert!(f.get(vec!["/etc/passwd".into()], &d, false, &p).is_err());
    assert!(f.get(vec![ok], &d, false, &p).is_ok());
    let _ = (fs::remove_file(f1), fs::remove_dir_all(d));
}
