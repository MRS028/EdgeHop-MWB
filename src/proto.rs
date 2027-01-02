// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
use serde::{Deserialize, Serialize};

pub const PORT: u16 = 47810;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}
impl Side {
    pub fn opposite(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Hello {
    pub id: String,
    pub name: String,
    /// Where the *other* PC sits, as seen from the sender.
    pub side: Side,
    pub side_ts: u64,
}

/// First message on every connection.
#[derive(Serialize, Deserialize, Debug)]
pub enum Open {
    Control(Hello),
    Clip,
    Files,
    /// Search file names; then `Ask` / `Answer` until the connection closes.
    Search,
    Shell { program: String, cols: u16, rows: u16 },
    Run { command: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Ctl {
    Hello2 { id: String, name: String, side: Side, side_ts: u64 },
    Ping,
    /// Cursor crosses over to you, at this position along the shared edge (0..=65535).
    Enter { at: u16 },
    /// Cursor goes back to you. `blocked`: the receiver's UAC/lock screen refuses input.
    /// `carry`: files being dragged along, to be fetched where the button is released.
    Leave { at: u16, blocked: bool, carry: Vec<String> },
    /// Sent right after Enter: this many dragged files come along.
    Carry { count: u32 },
    /// The dragged files were let go at your cursor.
    Drop { paths: Vec<String> },
    /// The controller took its cursor back by itself.
    Release,
    Move { dx: i32, dy: i32 },
    Button { button: u8, down: bool },
    Wheel { delta: i32, horizontal: bool },
    Key { vk: u16, scan: u16, ext: bool, up: bool },
    LockScreen,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum Clip {
    Text {
        text: String,
        #[serde(with = "serde_bytes")]
        html: Vec<u8>,
        #[serde(with = "serde_bytes")]
        rtf: Vec<u8>,
    },
    Dib(#[serde(with = "serde_bytes")] Vec<u8>),
    Files { paths: Vec<String>, bytes: u64, count: u64 },
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    /// Unix seconds.
    pub mtime: i64,
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Req {
    /// Empty path lists the drives.
    List(String),
    Mkdir(String),
    Rename { from: String, to: String },
    Delete(Vec<String>),
    Get(Vec<String>),
    Put { dir: String, overwrite: bool },
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Resp {
    Ok,
    Err(String),
    List(Vec<Entry>),
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Ask {
    pub text: String,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Hit {
    pub name: String,
    pub folder: String,
    pub dir: bool,
    pub size: u64,
    pub mtime: i64,
}
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Answer {
    pub hits: Vec<Hit>,
    /// All matches, of which `hits` are the best.
    pub total: u64,
    /// Files known altogether.
    pub files: u64,
    pub ms: f32,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Item {
    Begin { bytes: u64, files: u64 },
    Dir(String),
    File { rel: String, size: u64, mtime: i64 },
    Data(#[serde(with = "serde_bytes")] Vec<u8>),
    /// `error` is set when the source could not be read completely.
    FileEnd { error: Option<String> },
    End,
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Term {
    Out(#[serde(with = "serde_bytes")] Vec<u8>),
    Err(#[serde(with = "serde_bytes")] Vec<u8>),
    In(#[serde(with = "serde_bytes")] Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Exit(i32),
}
