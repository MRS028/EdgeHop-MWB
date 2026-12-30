#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use edgehop::win::{agent, install, ui_files, ui_setup, util};
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("--agent") => {
            if let Err(e) = agent::run() {
                util::log(format!("agent: {e}"));
                std::process::exit(1);
            }
        }
        Some("--files") => ui_files::run_window(),
        Some("--uninstall") if install::elevated() => install::uninstall(),
        Some("--uninstall") => {
            install::relaunch("--uninstall");
        }
        // The signed-in user is passed along, because elevation may switch to another account.
        Some("--setup") if install::elevated() => ui_setup::run(a.get(1).cloned().unwrap_or_else(install::who)),
        _ if install::elevated() => ui_setup::run(install::who()),
        _ => {
            install::relaunch(&format!("--setup \"{}\"", install::who()));
        }
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("EdgeHop runs on Windows only.");
}
