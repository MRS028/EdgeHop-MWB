// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(windows)]
const HELP: &str = "EdgeHop command line. Run it from an administrator terminal.

  edgehop-cli shell [cmd | powershell | pwsh | wsl]   terminal on the other PC
  edgehop-cli run <command...>                        run one command, print its output
  edgehop-cli ls [folder]                             list a folder (or the drives)
  edgehop-cli get <remote path>... <local folder>     copy from the other PC
  edgehop-cli put <local path>... <remote folder>     copy to the other PC";

#[cfg(windows)]
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match go(&a) {
        Ok(c) => std::process::exit(c),
        Err(e) => {
            eprintln!("edgehop-cli: {e}");
            if a.first().is_some_and(|x| x == "shell") {
                // Usually opened from the tray menu: keep the reason readable.
                std::thread::sleep(std::time::Duration::from_secs(5));
            }
            std::process::exit(1);
        }
    }
}

#[cfg(windows)]
fn go(a: &[String]) -> std::io::Result<i32> {
    use edgehop::{config::Config, files, net::err, proto::Open, win::{agent, shell}};
    let Some(cmd) = a.first() else {
        println!("{HELP}");
        return Ok(0);
    };
    if !["shell", "run", "ls", "get", "put"].contains(&cmd.as_str()) {
        println!("{HELP}");
        return Ok(2);
    }
    let c = Config::load().map_err(|e| err(format!("cannot read the settings: {e}\nUse an administrator terminal, and set up EdgeHop first.")))?;
    let (mut tx, rx) = agent::dial_peer(&c)?;
    let rest = &a[1..];
    match cmd.as_str() {
        "shell" => return shell::client(tx, rx, rest.first().map_or("powershell", |s| s)),
        "run" if !rest.is_empty() => return shell::client_run(tx, rx, &rest.join(" ")),
        _ => {}
    }
    tx.send(&Open::Files)?;
    let mut s = files::Session { tx, rx };
    let p = files::Progress::default();
    match (cmd.as_str(), rest) {
        ("ls", r) => {
            for e in s.list(r.first().map_or("", |x| x))? {
                println!("{:>12}  {}{}", if e.dir { "<DIR>".into() } else { agent::human(e.size) }, e.name, if e.dir { "\\" } else { "" });
            }
        }
        ("get", [paths @ .., into]) if !paths.is_empty() => {
            let (v, bad) = s.get(paths.to_vec(), into.as_ref(), false, &p)?;
            v.iter().for_each(|x| println!("{}", x.display()));
            bad.iter().for_each(|b| eprintln!("failed: {b}"));
            return Ok(!bad.is_empty() as i32);
        }
        ("put", [paths @ .., dir]) if !paths.is_empty() => s.put(paths, dir, false, &p)?,
        _ => {
            println!("{HELP}");
            return Ok(2);
        }
    }
    Ok(0)
}
#[cfg(not(windows))]
fn main() {
    eprintln!("EdgeHop runs on Windows only.");
}
