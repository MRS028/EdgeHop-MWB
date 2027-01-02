// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Plays the second PC against a real agent (test build, under Wine). See tests/wine.sh.
use edgehop::{files, net, proto::*};
use std::net::{SocketAddr, TcpListener};
use std::process::Command;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

fn sh(c: &str) -> String {
    String::from_utf8_lossy(&Command::new("sh").args(["-c", c]).output().unwrap().stdout).trim().into()
}
fn nap(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn main() {
    let psk = edgehop::config::Config { key: std::env::args().nth(1).unwrap(), ..Default::default() }.psk().unwrap();
    let agent: SocketAddr = "127.0.0.1:47820".parse().unwrap();
    let run_dir = std::path::PathBuf::from(std::env::args().nth(2).unwrap());
    // What Windows reported right after the last injected move (Wine does not move the X11 pointer).
    let at = || std::fs::read_to_string(run_dir.join("cursor.txt")).unwrap_or_default();
    let x11 = || sh("xdotool getmouselocation");
    let mut failed = 0;
    let mut check = |name: &str, ok: bool, info: String| {
        println!("{} {name} {}", if ok { "PASS" } else { "FAIL" }, if ok { String::new() } else { info });
        failed += !ok as i32;
    };
    // Our own listener: clipboard and file requests from the agent.
    let clips: Arc<Mutex<Vec<Clip>>> = Default::default();
    let c2 = clips.clone();
    let l = TcpListener::bind("127.0.0.1:47821").unwrap();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let c2 = c2.clone();
            std::thread::spawn(move || {
                let Ok((mut tx, mut rx)) = net::accept(s.unwrap(), &psk) else { return };
                match rx.recv::<Open>() {
                    Ok(Open::Clip) => c2.lock().unwrap().push(rx.recv().unwrap()),
                    Ok(Open::Files) => files::serve(&mut tx, &mut rx, true, |_| true).unwrap(),
                    _ => {}
                }
            });
        }
    });

    let mut wrong = psk;
    wrong[0] ^= 1;
    check("wrong key refused", net::connect(agent, &wrong).is_err(), String::new());

    let (mut tx, mut rx) = net::connect(agent, &psk).unwrap();
    tx.send(&Open::Control(Hello { id: "FAKE".into(), name: "Fake PC".into(), side: Side::Left, side_ts: 1 })).unwrap();
    let h: Ctl = rx.recv().unwrap();
    check("hello", matches!(h, Ctl::Hello2 { .. }), format!("{h:?}"));
    let (s, inbox) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(m) = rx.recv::<Ctl>() {
            if m != Ctl::Ping {
                s.send(m).unwrap()
            }
        }
    });
    let tx = Arc::new(Mutex::new(tx));
    let t2 = tx.clone();
    std::thread::spawn(move || loop {
        nap(1000);
        let _ = t2.lock().unwrap().send(&Ctl::Ping);
    });
    let say = |m: Ctl| tx.lock().unwrap().send(&m).unwrap();
    let wait = |want: fn(&Ctl) -> bool| {
        let t = Instant::now();
        let mut all = vec![];
        while t.elapsed() < Duration::from_secs(3) {
            if let Ok(m) = inbox.recv_timeout(Duration::from_millis(100)) {
                let hit = want(&m);
                all.push(m);
                if hit {
                    return (true, all);
                }
            }
        }
        (false, all)
    };
    nap(500);

    // --- being driven ---
    say(Ctl::Enter { at: 32768 });
    for _ in 0..50 {
        say(Ctl::Move { dx: -7, dy: 2 });
    }
    nap(500);
    let p = at();
    check("enters at the edge; 50 fast moves add up exactly", p == "(926, 499)", p);
    say(Ctl::Move { dx: -5000, dy: 0 });
    nap(500);
    check("stops at the far edge", at().starts_with("(0, "), at());
    say(Ctl::Button { button: 0, down: true });
    say(Ctl::Move { dx: 5000, dy: 0 });
    let (hit, all) = wait(|m| matches!(m, Ctl::Leave { .. }));
    check("no crossing while dragging", !hit, format!("{all:?}"));
    say(Ctl::Button { button: 0, down: false });
    say(Ctl::Move { dx: 50, dy: 0 });
    let (hit, all) = wait(|m| matches!(m, Ctl::Leave { blocked: false, .. }));
    check("pushing past the edge returns control", hit, format!("{all:?}"));

    // --- driving ---
    sh("xdotool mousemove 600 400");
    nap(200);
    sh("xdotool mousemove 1279 200");
    let (hit, all) = wait(|m| matches!(m, Ctl::Enter { .. }));
    check("touching the edge crosses over", hit, format!("{all:?}"));
    nap(300);
    sh("xdotool mousemove_relative -- 11 -4");
    let (hit, all) = wait(|m| matches!(m, Ctl::Move { .. }));
    check("movement is forwarded", hit && all.contains(&Ctl::Move { dx: 11, dy: -4 }), format!("{all:?}"));
    sh("xdotool click 1; xdotool click 4; xdotool key a");
    let (hit, all) = wait(|m| matches!(m, Ctl::Key { up: true, .. }));
    check(
        "click, wheel and key are forwarded",
        hit && all.contains(&Ctl::Button { button: 0, down: true })
            && all.contains(&Ctl::Wheel { delta: 120, horizontal: false })
            && all.iter().any(|m| matches!(m, Ctl::Key { vk: 0x41, up: false, .. })),
        format!("{all:?}"),
    );
    say(Ctl::Leave { at: 0, blocked: false, carry: vec![] });
    nap(400);
    let p = x11();
    check("cursor comes back near the edge", p.starts_with("x:1276 y:0 "), p);
    sh("xdotool mousemove 600 400");
    nap(200);
    while inbox.try_recv().is_ok() {}
    let combo = "xdotool keydown ctrl keydown alt key Home keyup alt keyup ctrl";
    sh(combo);
    let (hit, all) = wait(|m| matches!(m, Ctl::Enter { .. }));
    check("hotkey switches over", hit, format!("{all:?}"));
    nap(300);
    sh(combo);
    let (hit, all) = wait(|m| matches!(m, Ctl::Release));
    check("hotkey switches back", hit, format!("{all:?}"));

    // --- clipboard ---
    let text = "বাংলা লেখা 😀 text";
    let clip = |c: Clip| {
        let (mut tx, _rx) = net::connect(agent, &psk).unwrap();
        tx.send(&Open::Clip).unwrap();
        tx.send(&c).unwrap();
        nap(900);
    };
    clip(Clip::Text { text: text.into(), html: vec![], rtf: vec![] });
    let got = sh("timeout 3 xclip -selection clipboard -o -t UTF8_STRING");
    check("text arrives on the clipboard", got == text, got);
    check("received text is not echoed back", clips.lock().unwrap().is_empty(), String::new());
    sh("printf 'থেকে পাঠানো' | xclip -selection clipboard -i >/dev/null 2>&1");
    nap(2500);
    let sent = matches!(clips.lock().unwrap().last(), Some(Clip::Text { text, .. }) if text == "থেকে পাঠানো");
    check("copied text is sent", sent, format!("{:?}", clips.lock().unwrap()));

    // --- terminal ---
    let run = |o: Open, input: &str, until: &str| {
        let (mut tx, mut rx) = net::connect(agent, &psk).unwrap();
        tx.send(&o).unwrap();
        rx.timeout(Some(Duration::from_secs(15))).unwrap();
        let mut out = String::new();
        let mut code = None;
        let mut sent = input.is_empty();
        while let Ok(m) = rx.recv::<Term>() {
            match m {
                Term::Out(b) | Term::Err(b) => out += &String::from_utf8_lossy(&b),
                Term::Exit(c) => {
                    code = Some(c);
                    break;
                }
                _ => {}
            }
            if !sent && out.contains('>') {
                sent = true;
                tx.send(&Term::Resize { cols: 100, rows: 40 }).unwrap();
                nap(300);
                tx.send(&Term::In(input.into())).unwrap();
            }
        }
        (out.contains(until), out, code)
    };
    let (ok, out, code) = run(Open::Run { command: "echo \"a b\" & exit 3".into() }, "", "\"a b\"");
    check("run returns output and exit code", ok && code == Some(3), format!("{out:?} {code:?}"));
    let (ok, out, code) = run(Open::Shell { program: std::env::args().nth(3).unwrap(), cols: 80, rows: 25 }, "hello\r", "got[hello]");
    check("interactive terminal", ok && code == Some(7), format!("{out:?} {code:?}"));

    // --- files ---
    let (mut tx, rx) = net::connect(agent, &psk).unwrap();
    tx.send(&Open::Files).unwrap();
    let mut f = files::Session { tx, rx };
    let p = files::Progress::default();
    let v = f.list("").unwrap();
    check("drives listed", v.iter().any(|e| e.name == "C:\\"), format!("{v:?}"));
    let base = std::env::temp_dir().join(format!("fakepeer-{}", std::process::id()));
    std::fs::create_dir_all(base.join("ছবি/sub")).unwrap();
    let data: Vec<u8> = (0..60_000_000u32).map(|i| (i ^ (i >> 9)) as u8).collect();
    std::fs::write(base.join("ছবি/sub/big.bin"), &data).unwrap();
    let src = base.join("ছবি").to_string_lossy().to_string();
    let dir = format!("C:\\in{}", std::process::id());
    let r = f.simple(&Req::Mkdir(dir.clone()));
    check("new folder", r.is_ok(), format!("{r:?}"));
    let t = Instant::now();
    let r1 = f.put(&[src], &dir, false, &p);
    println!("     upload speed {:.0} MB/s", 60.0 / t.elapsed().as_secs_f64());
    check("folder upload", r1.is_ok(), format!("{r1:?}"));
    let r2 = f.get(vec![format!("{dir}\\ছবি")], &base.join("back"), false, &p);
    let same = r2.is_ok() && std::fs::read(base.join("back/ছবি/sub/big.bin")).unwrap() == data;
    check("folder download is identical", same, format!("{r2:?}"));
    let r = f.simple(&Req::Rename { from: format!("{dir}\\ছবি"), to: format!("{dir}\\new") });
    check("rename", r.is_ok(), format!("{r:?}"));
    let d = f.simple(&Req::Delete(vec![format!("{dir}\\new")]));
    check("delete", d.is_ok() && f.list(&dir).unwrap().is_empty(), format!("{d:?}"));

    // --- searching this PC from the other one ---
    std::fs::create_dir_all(base.join("Quarterly Plans")).unwrap();
    std::fs::write(base.join("Quarterly Plans/বাজেট Report.xlsx"), "12345").unwrap();
    f.put(&[base.join("Quarterly Plans").to_string_lossy().into()], &dir, false, &p).unwrap();
    let (mut tx, mut rx) = net::connect(agent, &psk).unwrap();
    rx.timeout(Some(Duration::from_secs(20))).unwrap();
    tx.send(&Open::Search).unwrap();
    let mut find = |q: &str| -> Answer {
        tx.send(&Ask { text: q.into() }).unwrap();
        rx.recv().unwrap()
    };
    let a = find("বাজেট rep");
    check("search finds a file by name", a.hits.iter().any(|h| h.folder == format!("{dir}\\Quarterly Plans") && h.size == 5 && h.mtime > 0), format!("{a:?}"));
    let a = find("folder:quarterly");
    check("search can look for folders only", a.total >= 1 && a.hits.iter().all(|h| h.dir), format!("{a:?}"));
    check("a name that does not exist", find("zz-no-such-name").total == 0, String::new());
    drop((tx, rx));

    // --- files through the clipboard ---
    let one = base.join("one.txt");
    std::fs::write(&one, "copied file").unwrap();
    clip(Clip::Files { paths: vec![one.to_string_lossy().into()], bytes: 11, count: 1 });
    nap(1500);
    let got = sh("timeout 3 xclip -selection clipboard -o -t text/uri-list");
    let name: String = "/one.txt".bytes().map(|b| format!("%{b:02x}")).collect();
    check("copied file lands on the clipboard", got.ends_with(&name), got);
    // --- dragging files across, both ways (tests/drag.c plays Explorer) ---
    let dragged = |v: &Vec<String>| v.len() == 1 && v[0].ends_with("console.exe");
    let exe = std::env::args().nth(3).unwrap();
    let (mut tx2, _rx2) = net::connect(agent, &psk).unwrap();
    tx2.send(&Open::Run { command: format!("{} {exe}", exe.replace("console", "drag")) }).unwrap();
    nap(2500);
    while inbox.try_recv().is_ok() {}
    sh("xdotool mousemove 400 400"); nap(200);
    sh("xdotool mousedown 1; xdotool mousemove 900 400"); nap(200);
    sh("xdotool mousemove 1279 400");
    let (hit, all) = wait(|m| matches!(m, Ctl::Carry { count: 1 }));
    check("a dragged file crosses the edge", hit && matches!(all[0], Ctl::Enter { .. }), format!("{all:?}"));
    sh("xdotool mousemove_relative -- 9 0"); nap(200);
    sh("xdotool mouseup 1");
    let (hit, all) = wait(|m| matches!(m, Ctl::Drop { .. }));
    check("letting go drops it on the other PC", hit && matches!(all.last(), Some(Ctl::Drop { paths }) if dragged(paths)), format!("{all:?}"));
    say(Ctl::Leave { at: 30000, blocked: false, carry: vec![] }); nap(300);

    say(Ctl::Enter { at: 32768 });
    say(Ctl::Move { dx: 400 - 1276, dy: 0 }); nap(120);
    say(Ctl::Button { button: 0, down: true }); nap(120);
    say(Ctl::Move { dx: 500, dy: 0 }); nap(60);
    say(Ctl::Move { dx: 500, dy: 0 });
    let (hit, all) = wait(|m| matches!(m, Ctl::Leave { .. }));
    check("a file dragged on the driven PC comes back along", hit && matches!(all.last(), Some(Ctl::Leave { carry, .. }) if dragged(carry)), format!("{all:?}"));

    // our file dropped on the agent: no Explorer window there, so it must land in Downloads\\EdgeHop
    let two = base.join("dropped.txt");
    std::fs::write(&two, "by mouse").unwrap();
    say(Ctl::Enter { at: 32768 });
    say(Ctl::Carry { count: 1 });
    say(Ctl::Move { dx: -30, dy: 200 }); nap(200);
    say(Ctl::Drop { paths: vec![two.to_string_lossy().into()] }); nap(1500);
    let found = sh("find /tmp/wp/drive_c/users /root/Downloads -path '*EdgeHop/dropped*' -newermt '-10 seconds' 2>/dev/null");
    check("a dropped file is copied", !found.is_empty(), found);

    // --- a desktop that refuses input (UAC prompt, lock screen) ---
    let refuse = run_dir.join("refuse-desktop");
    let push = |ms: u64| for i in 0..ms / 50 {
        say(Ctl::Move { dx: if i % 2 == 0 { -9 } else { 9 }, dy: 0 });
        nap(50);
    };
    let refused = || {
        let mut n = 0;
        while let Ok(m) = inbox.try_recv() {
            n += matches!(m, Ctl::Leave { blocked: true, .. }) as u32;
        }
        n
    };
    say(Ctl::Enter { at: 32768 });
    push(500);
    refused();
    std::fs::write(&refuse, "").unwrap();
    push(350);
    std::fs::remove_file(&refuse).unwrap();
    push(1500);
    check("a short refusal does not interrupt", refused() == 0, String::new());
    std::fs::write(&refuse, "").unwrap();
    let three = base.join("behind-prompt.txt");
    std::fs::write(&three, "by mouse").unwrap();
    say(Ctl::Enter { at: 32768 });
    say(Ctl::Move { dx: -30, dy: 200 });
    say(Ctl::Carry { count: 1 });
    push(2500);
    check("files being dragged are not sent back", refused() == 0, String::new());
    say(Ctl::Drop { paths: vec![three.to_string_lossy().into()] });
    nap(1500);
    let found = sh("find /tmp/wp/drive_c/users /root/Downloads -path '*EdgeHop/behind-prompt*' -newermt '-10 seconds' 2>/dev/null");
    check("they arrive although the desktop is closed", !found.is_empty(), found);
    push(2000);
    check("a real prompt returns control once", refused() == 1, String::new());
    std::fs::remove_file(&refuse).unwrap();

    // --- and the other way round: we refuse, the agent tells its user only once ---
    let notes = || std::fs::read_to_string(run_dir.join("edgehop.log")).unwrap_or_default();
    let count = |s: &str| notes().matches(s).count();
    for blocked in [true, true, true, false, true] {
        sh(combo);
        nap(300);
        say(Ctl::Leave { at: 32768, blocked, carry: vec![] });
        nap(300);
    }
    let (got, shown) = (count("the other PC refused our input"), count("told: The other PC is showing"));
    check("the user is told once, and again after it worked", got == 4 && shown == 2, format!("{got} {shown}"));
    println!("{failed} failed");
    std::process::exit((failed > 0) as i32);
}
