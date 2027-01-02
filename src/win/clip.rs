// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Clipboard access. Everything here runs on the UI thread, which owns the listener window.
use super::util::*;
use crate::proto::Clip;
use std::path::PathBuf;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{GlobalFree, HWND};
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows_sys::Win32::UI::Shell::DragQueryFileW;

const MAX_TEXT: usize = 32 << 20;
const MAX_IMAGE: usize = 70 << 20;

fn fmt(name: &str) -> u32 {
    unsafe { RegisterClipboardFormatW(wide(name).as_ptr()) }
}
fn open(h: HWND) -> bool {
    (0..15).any(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        unsafe { OpenClipboard(h) != 0 }
    })
}
unsafe fn bytes(f: u32, max: usize) -> Option<Vec<u8>> {
    if IsClipboardFormatAvailable(f) == 0 {
        return None;
    }
    let g = GetClipboardData(f);
    let n = if g.is_null() { 0 } else { GlobalSize(g) };
    if n == 0 || n > max {
        return None;
    }
    let p = GlobalLock(g) as *const u8;
    if p.is_null() {
        return None;
    }
    let v = std::slice::from_raw_parts(p, n).to_vec();
    GlobalUnlock(g);
    Some(v)
}
unsafe fn put(f: u32, b: &[u8]) {
    let g = GlobalAlloc(GMEM_MOVEABLE, b.len().max(1));
    if g.is_null() {
        return;
    }
    let p = GlobalLock(g) as *mut u8;
    std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
    GlobalUnlock(g);
    if SetClipboardData(f, g).is_null() {
        GlobalFree(g);
    }
}

pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub fn read(h: HWND) -> Option<Clip> {
    if !open(h) {
        return None;
    }
    let r = unsafe { read_open() };
    unsafe { CloseClipboard() };
    r
}
unsafe fn read_open() -> Option<Clip> {
    // Password managers mark secrets this way; keep those on this PC.
    if IsClipboardFormatAvailable(fmt("ExcludeClipboardContentFromMonitorProcessing")) != 0
        || bytes(fmt("CanUploadToCloudClipboard"), 64).is_some_and(|b| b.iter().take(4).all(|x| *x == 0))
        || bytes(fmt("CanIncludeInClipboardHistory"), 64).is_some_and(|b| b.iter().take(4).all(|x| *x == 0))
    {
        return None;
    }
    if IsClipboardFormatAvailable(CF_HDROP as u32) != 0 {
        let d = GetClipboardData(CF_HDROP as u32);
        if d.is_null() {
            return None;
        }
        let paths = drop_paths(d);
        return (!paths.is_empty()).then_some(Clip::Files { paths, bytes: 0, count: 0 });
    }
    if let Some(b) = bytes(CF_UNICODETEXT as u32, MAX_TEXT) {
        let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let text = from_wide(&w);
        if text.is_empty() {
            return None;
        }
        return Some(Clip::Text {
            text,
            html: bytes(fmt("HTML Format"), MAX_TEXT / 2).unwrap_or_default(),
            rtf: bytes(fmt("Rich Text Format"), MAX_TEXT / 2).unwrap_or_default(),
        });
    }
    bytes(CF_DIB as u32, MAX_IMAGE).map(Clip::Dib)
}

/// # Safety
/// `d` must be a valid HDROP.
pub unsafe fn drop_paths(d: *mut std::ffi::c_void) -> Vec<String> {
    let n = DragQueryFileW(d, u32::MAX, null_mut(), 0);
    (0..n).map(|i| {
        let mut b = vec![0u16; DragQueryFileW(d, i, null_mut(), 0) as usize + 1];
        DragQueryFileW(d, i, b.as_mut_ptr(), b.len() as u32);
        from_wide(&b)
    }).collect()
}

/// What to place on this PC's clipboard.
pub enum Set {
    Data(Clip),
    Files(Vec<PathBuf>),
}

pub fn write(h: HWND, s: &Set) -> bool {
    if !open(h) {
        return false;
    }
    unsafe {
        EmptyClipboard();
        match s {
            Set::Data(Clip::Text { text, html, rtf }) => {
                let b: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
                put(CF_UNICODETEXT as u32, &b);
                if !html.is_empty() {
                    put(fmt("HTML Format"), html);
                }
                if !rtf.is_empty() {
                    put(fmt("Rich Text Format"), rtf);
                }
            }
            Set::Data(Clip::Dib(b)) => put(CF_DIB as u32, b),
            Set::Data(Clip::Files { .. }) => {}
            Set::Files(v) => {
                // DROPFILES: offset of the list, drop point, fNC, fWide = 1
                let mut b: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|x| x.to_le_bytes()).collect();
                for p in v {
                    b.extend(wide(p).iter().flat_map(|c| c.to_le_bytes()));
                }
                b.extend([0, 0]);
                put(CF_HDROP as u32, &b);
                put(fmt("Preferred DropEffect"), &1u32.to_le_bytes());
            }
        }
        CloseClipboard();
    }
    true
}
