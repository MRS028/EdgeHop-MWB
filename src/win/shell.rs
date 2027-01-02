// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Terminal: a ConPTY session on the remote PC, shown in a normal console window on this one.
use super::util::*;
use crate::net::{err, Rx, Tx};
use crate::proto::{Open, Term};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::FromRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Console::*;
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::*;

fn last() -> io::Error {
    io::Error::last_os_error()
}

/// Runs `program` in a pseudo console until it exits or the client goes away.
pub fn serve(tx: Tx, mut rx: Rx, program: &str, cols: u16, rows: u16) -> io::Result<()> {
    unsafe {
        let (mut in_r, mut in_w, mut out_r, mut out_w): (HANDLE, HANDLE, HANDLE, HANDLE) = (null_mut(), null_mut(), null_mut(), null_mut());
        if CreatePipe(&mut in_r, &mut in_w, null(), 0) == 0 || CreatePipe(&mut out_r, &mut out_w, null(), 0) == 0 {
            return Err(last());
        }
        let mut pc: HPCON = 0;
        let hr = CreatePseudoConsole(COORD { X: cols.max(20) as i16, Y: rows.max(5) as i16 }, in_r, out_w, 0, &mut pc);
        CloseHandle(in_r);
        CloseHandle(out_w);
        let (mut input, mut output) = (File::from_raw_handle(in_w as _), File::from_raw_handle(out_r as _));
        if hr != 0 {
            return Err(err(format!("pseudo console: {hr:#x}")));
        }
        let mut size = 0usize;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
        let mut attrs = vec![0usize; size / 8 + 1];
        let mut si: STARTUPINFOEXW = std::mem::zeroed();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.lpAttributeList = attrs.as_mut_ptr() as _;
        InitializeProcThreadAttributeList(si.lpAttributeList, 1, 0, &mut size);
        UpdateProcThreadAttribute(si.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, pc as _, std::mem::size_of::<HPCON>(), null_mut(), null());
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let home = wide(std::env::var_os("USERPROFILE").unwrap_or_else(|| "C:\\".into()));
        let ok = CreateProcessW(null(), wide(program).as_mut_ptr(), null(), null(), 0, EXTENDED_STARTUPINFO_PRESENT, null(), home.as_ptr(), &si.StartupInfo, &mut pi);
        let e = last();
        DeleteProcThreadAttributeList(si.lpAttributeList);
        if ok == 0 {
            ClosePseudoConsole(pc);
            return Err(err(format!("{program}: {e}")));
        }
        CloseHandle(pi.hThread);
        let stop = tx.stream()?;
        let tx = Arc::new(Mutex::new(tx));
        let pc = Arc::new(Mutex::new(Some(pc)));
        let close = |pc: &Mutex<Option<HPCON>>| {
            let p = pc.lock().unwrap().take();
            if let Some(p) = p {
                ClosePseudoConsole(p);
            }
        };
        let proc_ = pi.hProcess as isize;
        let (tx2, pc2) = (tx.clone(), pc.clone());
        // Output pump. It must keep reading while the console closes, so closing happens on another thread.
        let pump = std::thread::spawn(move || {
            let mut b = [0u8; 16384];
            while let Ok(n @ 1..) = output.read(&mut b) {
                if tx2.lock().unwrap().send(&Term::Out(b[..n].to_vec())).is_err() {
                    let _ = io::copy(&mut output, &mut io::sink());
                    break;
                }
            }
        });
        let waiter = std::thread::spawn(move || {
            WaitForSingleObject(proc_ as _, INFINITE);
            let mut code = 0;
            GetExitCodeProcess(proc_ as _, &mut code);
            close(&pc2);
            let _ = pump.join();
            let _ = tx.lock().unwrap().send(&Term::Exit(code as i32));
            let _ = stop.shutdown(std::net::Shutdown::Both);
        });
        while let Ok(m) = rx.recv::<Term>() {
            match m {
                Term::In(b) => {
                    if input.write_all(&b).is_err() {
                        break;
                    }
                }
                Term::Resize { cols, rows } => {
                    if let Some(p) = *pc.lock().unwrap() {
                        ResizePseudoConsole(p, COORD { X: cols.max(20) as i16, Y: rows.max(5) as i16 });
                    }
                }
                _ => {}
            }
        }
        close(&pc); // ends the program if the client disconnected
        if WaitForSingleObject(pi.hProcess, 3000) != WAIT_OBJECT_0 {
            TerminateProcess(pi.hProcess, 1);
        }
        let _ = waiter.join();
        CloseHandle(pi.hProcess);
    }
    Ok(())
}

/// One command, no terminal: output streams back, then the exit code.
pub fn serve_run(tx: Tx, mut rx: Rx, command: &str) -> io::Result<()> {
    let mut c = Command::new("cmd.exe")
        .raw_arg(format!("/D /S /C \"{command}\""))
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .creation_flags(super::util::CREATE_NO_WINDOW)
        .spawn()?;
    let tx = Arc::new(Mutex::new(tx));
    fn pump(mut r: impl Read + Send + 'static, tx: Arc<Mutex<Tx>>, wrap: fn(Vec<u8>) -> Term) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            let mut b = [0u8; 16384];
            while let Ok(n @ 1..) = r.read(&mut b) {
                if tx.lock().unwrap().send(&wrap(b[..n].to_vec())).is_err() {
                    break;
                }
            }
        })
    }
    let a = pump(c.stdout.take().unwrap(), tx.clone(), Term::Out);
    let b = pump(c.stderr.take().unwrap(), tx.clone(), Term::Err);
    let pid = c.id();
    // If the client disconnects first, stop the command and everything it started.
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d2 = done.clone();
    spawn(move || {
        while rx.recv::<Term>().is_ok() {}
        if !d2.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = hidden("taskkill", &["/T", "/F", "/PID", &pid.to_string()]);
        }
    });
    let code = c.wait()?.code().unwrap_or(-1);
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = (a.join(), b.join());
    let t = tx.lock().unwrap().send(&Term::Exit(code));
    tx.lock().unwrap().close();
    t
}

fn size() -> (u16, u16) {
    unsafe {
        let mut i: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        if GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut i) == 0 {
            return (120, 30);
        }
        ((i.srWindow.Right - i.srWindow.Left + 1) as u16, (i.srWindow.Bottom - i.srWindow.Top + 1) as u16)
    }
}

fn show(rx: &mut Rx) -> i32 {
    let (mut o, mut e) = (io::stdout().lock(), io::stderr().lock());
    loop {
        match rx.recv::<Term>() {
            Ok(Term::Out(b)) => {
                let _ = o.write_all(&b).and_then(|_| o.flush());
            }
            Ok(Term::Err(b)) => {
                let _ = e.write_all(&b);
            }
            Ok(Term::Exit(c)) => return c,
            Ok(_) => {}
            Err(_) => {
                let _ = writeln!(e, "\r\nConnection to the other PC was lost.");
                return 255;
            }
        }
    }
}

pub fn client(mut tx: Tx, mut rx: Rx, program: &str) -> io::Result<i32> {
    let (cols, rows) = size();
    tx.send(&Open::Shell { program: program.into(), cols, rows })?;
    unsafe {
        let (hin, hout) = (GetStdHandle(STD_INPUT_HANDLE), GetStdHandle(STD_OUTPUT_HANDLE));
        let (mut mi, mut mo) = (0, 0);
        let is_console = GetConsoleMode(hin, &mut mi) != 0;
        GetConsoleMode(hout, &mut mo);
        let cp = GetConsoleOutputCP();
        SetConsoleOutputCP(65001);
        SetConsoleMode(hout, ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN);
        SetConsoleTitleW(wide(format!("{program} on the other PC - EdgeHop")).as_ptr());
        let tx = Arc::new(Mutex::new(tx));
        let t2 = tx.clone();
        let h = hin as isize;
        if is_console {
            SetConsoleMode(hin, ENABLE_VIRTUAL_TERMINAL_INPUT);
            spawn(move || {
                let mut b = [0u16; 4096];
                let mut keep: Option<u16> = None;
                loop {
                    let mut n = 0;
                    if ReadConsoleW(h as _, b.as_mut_ptr() as _, b.len() as u32, &mut n, null()) == 0 {
                        break;
                    }
                    let mut w: Vec<u16> = keep.take().into_iter().chain(b[..n as usize].iter().copied()).collect();
                    if w.last().is_some_and(|c| (0xD800..0xDC00).contains(c)) {
                        keep = w.pop(); // first half of a character outside the basic plane
                    }
                    if t2.lock().unwrap().send(&Term::In(String::from_utf16_lossy(&w).into_bytes())).is_err() {
                        break;
                    }
                }
            });
            spawn(move || {
                let mut old = (cols, rows);
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    let s = size();
                    if s != old {
                        old = s;
                        if tx.lock().unwrap().send(&Term::Resize { cols: s.0, rows: s.1 }).is_err() {
                            break;
                        }
                    }
                }
            });
        } else {
            spawn(move || {
                let mut b = [0u8; 4096];
                while let Ok(n @ 1..) = io::stdin().read(&mut b) {
                    if t2.lock().unwrap().send(&Term::In(b[..n].to_vec())).is_err() {
                        break;
                    }
                }
                std::mem::forget(tx);
            });
        }
        let code = show(&mut rx);
        SetConsoleMode(hin, mi);
        SetConsoleMode(hout, mo);
        SetConsoleOutputCP(cp);
        Ok(code)
    }
}

pub fn client_run(mut tx: Tx, mut rx: Rx, command: &str) -> io::Result<i32> {
    tx.send(&Open::Run { command: command.into() })?;
    Ok(show(&mut rx))
}
