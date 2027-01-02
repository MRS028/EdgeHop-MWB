// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Copies the program to Program Files and starts it, elevated, at every logon.
use super::{agent, util::*};
use crate::net::err;
use std::io;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const UNINSTALL: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\EdgeHop";

pub fn elevated() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}
pub fn who() -> String {
    let v = |n| std::env::var(n).unwrap_or_default();
    format!("{}\\{}", v("USERDOMAIN"), v("USERNAME"))
}
/// Starts this program again with administrator rights (Windows asks the user).
pub fn relaunch(args: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let r = unsafe { ShellExecuteW(null_mut(), wide("runas").as_ptr(), wide(exe).as_ptr(), wide(args).as_ptr(), null(), SW_SHOWNORMAL) };
    r as isize > 32
}

pub fn program_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| "C:\\Program Files".into())).join("EdgeHop")
}

/// The settings hold the pairing key: only administrators may read them, otherwise any
/// program on this PC could use the key to gain administrator rights on either PC.
pub fn secure_config_dir() -> io::Result<()> {
    let d = crate::config::dir();
    std::fs::create_dir_all(&d)?;
    let d = d.to_string_lossy().into_owned();
    // Take ownership first: a folder prepared earlier by someone else must not keep its owner's rights.
    hidden("icacls", &[&d, "/setowner", "*S-1-5-32-544", "/T", "/C", "/Q"])?;
    hidden("icacls", &[&d, "/reset", "/T", "/C", "/Q"])?;
    hidden("icacls", &[&d, "/inheritance:r", "/grant:r", "*S-1-5-32-544:(OI)(CI)F", "*S-1-5-18:(OI)(CI)F", "/Q"])
}

pub fn stop_agent() {
    unsafe {
        for _ in 0..30 {
            let h = FindWindowW(wide(agent::CLASS).as_ptr(), null());
            if h.is_null() {
                return;
            }
            PostMessageW(h, WM_CLOSE, 0, 0);
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The first version was called Setu: take over its pairing and remove it.
pub fn adopt_old_settings() -> Option<crate::config::Config> {
    let f = crate::config::dir().with_file_name("Setu").join("config.json");
    serde_json::from_slice(&std::fs::read(f).ok()?).ok()
}
fn remove_old_version() {
    let old_program = program_dir().with_file_name("Setu");
    if !old_program.join("setu.exe").exists() {
        return;
    }
    unsafe {
        let h = FindWindowW(wide("SetuAgent").as_ptr(), null());
        if !h.is_null() {
            PostMessageW(h, WM_CLOSE, 0, 0);
            std::thread::sleep(Duration::from_millis(1500));
        }
    }
    let _ = hidden("schtasks", &["/Delete", "/F", "/TN", "Setu"]);
    let _ = hidden("netsh", &["advfirewall", "firewall", "delete", "rule", "name=Setu"]);
    let _ = hidden("reg", &["delete", r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\Setu", "/f"]);
    let _ = std::fs::remove_dir_all(old_program);
    let _ = std::fs::remove_dir_all(crate::config::dir().with_file_name("Setu"));
}

pub fn install(user: &str) -> io::Result<()> {
    let dir = program_dir();
    std::fs::create_dir_all(&dir)?;
    stop_agent();
    let from = std::env::current_exe()?;
    for f in ["edgehop.exe", "edgehop-cli.exe"] {
        let (src, dst) = (from.with_file_name(f), dir.join(f));
        if src.to_string_lossy().eq_ignore_ascii_case(&dst.to_string_lossy()) {
            continue;
        }
        if !src.exists() {
            return Err(err(format!("{f} must be in the same folder as edgehop.exe")));
        }
        // An open window may still use the old file: a running program can be renamed, not overwritten.
        let old = dir.join(format!("{f}.old"));
        let _ = std::fs::remove_file(&old);
        if dst.exists() && std::fs::copy(&src, &dst).is_err() {
            std::fs::rename(&dst, &old)?;
        }
        std::fs::copy(&src, &dst)?;
    }
    remove_old_version();
    let exe = dir.join("edgehop.exe").to_string_lossy().into_owned();
    let task = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{u}</UserId></LogonTrigger></Triggers>
<Principals><Principal id="A"><UserId>{u}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>true</StartWhenAvailable><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><RestartOnFailure><Interval>PT1M</Interval><Count>10</Count></RestartOnFailure><Priority>4</Priority></Settings>
<Actions Context="A"><Exec><Command>{e}</Command><Arguments>--agent</Arguments></Exec></Actions>
</Task>"#,
        u = xml(user), e = xml(&exe)
    );
    let f = crate::config::dir().join("task.xml");
    let b: Vec<u8> = [0xFEFFu16].into_iter().chain(task.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    std::fs::write(&f, b)?;
    let r = hidden("schtasks", &["/Create", "/F", "/TN", "EdgeHop", "/XML", &f.to_string_lossy()]);
    let _ = std::fs::remove_file(&f);
    r?;
    let _ = hidden("netsh", &["advfirewall", "firewall", "delete", "rule", "name=EdgeHop"]);
    hidden("netsh", &["advfirewall", "firewall", "add", "rule", "name=EdgeHop", "dir=in", "action=allow", "profile=any",
        "remoteip=localsubnet", &format!("program={exe}")])?;
    for (n, v) in [("DisplayName", "EdgeHop"), ("DisplayVersion", env!("CARGO_PKG_VERSION")), ("DisplayIcon", exe.as_str()),
        ("Publisher", "Md. Rifat Sheikh"),
        ("UninstallString", &format!("\"{exe}\" --uninstall"))] {
        hidden("reg", &["add", UNINSTALL, "/v", n, "/d", v, "/f"])?;
    }
    if let Err(e) = shortcut(&exe) {
        log(format!("start menu entry: {e}"));
    }
    start_agent()
}

pub fn is_installed() -> bool {
    cfg!(feature = "testhooks") && std::env::var_os("EDGEHOP_FIRST_RUN").is_none() || std::env::current_exe().is_ok_and(|e| e.parent().is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&program_dir().to_string_lossy())))
}
fn start_menu() -> PathBuf {
    crate::config::dir().with_file_name("Microsoft").join("Windows\\Start Menu\\Programs\\EdgeHop.lnk")
}
fn shortcut(exe: &str) -> windows::core::Result<()> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = (|| {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL)?;
            l.SetPath(&HSTRING::from(exe))?;
            l.SetDescription(&HSTRING::from("One mouse, keyboard and clipboard for two PCs"))?;
            l.cast::<IPersistFile>()?.Save(&HSTRING::from(start_menu().as_os_str()), true)
        })();
        if init.is_ok() {
            CoUninitialize();
        }
        r
    }
}

/// Starts the agent the same way Windows will after a restart, and makes sure that really works.
pub fn start_agent() -> io::Result<()> {
    hidden("schtasks", &["/Run", "/TN", "EdgeHop"])?;
    for _ in 0..50 {
        if unsafe { !FindWindowW(wide(agent::CLASS).as_ptr(), null()).is_null() } {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(err(format!("the startup task was created, but EdgeHop did not start.\nSee {}", crate::config::dir().join("edgehop.log").display())))
}

pub fn uninstall() {
    if message(null_mut(), "Remove EdgeHop from this PC?", MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    stop_agent();
    let _ = hidden("schtasks", &["/Delete", "/F", "/TN", "EdgeHop"]);
    let _ = hidden("netsh", &["advfirewall", "firewall", "delete", "rule", "name=EdgeHop"]);
    let _ = hidden("reg", &["delete", UNINSTALL, "/f"]);
    let _ = std::fs::remove_dir_all(crate::config::dir());
    let _ = std::fs::remove_file(start_menu());
    let _ = std::fs::remove_dir_all(scratch());
    message(null_mut(), "EdgeHop has been removed.", MB_ICONINFORMATION);
    // The running file cannot delete itself; a short-lived helper does it after we exit.
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("cmd")
        .raw_arg(format!("/D /C ping -n 3 127.0.0.1 >nul & rd /s /q \"{}\"", program_dir().display()))
        .creation_flags(CREATE_NO_WINDOW).spawn();
}
