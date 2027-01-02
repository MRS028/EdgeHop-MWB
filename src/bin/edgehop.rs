// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use edgehop::win::{agent, app, install, update, util};
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("--agent") => {
            if let Err(e) = agent::run() {
                util::log(format!("agent: {e}"));
                std::process::exit(1);
            }
        }
        Some("--uninstall") if install::elevated() => install::uninstall(),
        Some("--uninstall") => {
            install::relaunch("--uninstall");
        }
        // Started by the version before this one, which has administrator rights.
        Some("--update") if install::elevated() => update::replace(&a.get(1).cloned().unwrap_or_else(install::who)),
        // The signed-in user is passed along, because elevation may switch to another account.
        Some("--app") => {
            let page = a.get(1).map_or("home", |s| s);
            let user = a.get(2).cloned().unwrap_or_else(install::who);
            if install::elevated() {
                app::run(page, user);
            } else {
                install::relaunch(&format!("--app {page} \"{user}\""));
            }
        }
        // Started by hand. The installed copy asks the running agent, which needs no confirmation by Windows.
        _ if install::is_installed() && agent::open_window() => {}
        _ if install::elevated() => app::run("home", install::who()),
        _ => {
            install::relaunch(&format!("--app home \"{}\"", install::who()));
        }
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("EdgeHop runs on Windows only.");
}
