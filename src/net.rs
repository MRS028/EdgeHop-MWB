// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Encrypted, authenticated message channel over TCP.
//! Noise NNpsk0: both ends must hold the same pairing key or the handshake fails.
use serde::{de::DeserializeOwned, Serialize};
use snow::StatelessTransportState;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"edgehop/3";
const PART: usize = 65_000;
const MAX_MSG: usize = 80 << 20;

pub fn err<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

pub struct Tx {
    s: TcpStream,
    st: Arc<StatelessTransportState>,
    n: u64,
    buf: Vec<u8>,
}
pub struct Rx {
    s: TcpStream,
    st: Arc<StatelessTransportState>,
    n: u64,
    buf: Vec<u8>,
}

fn put(s: &mut TcpStream, b: &[u8]) -> io::Result<()> {
    let mut f = Vec::with_capacity(b.len() + 2);
    f.extend_from_slice(&(b.len() as u16).to_be_bytes());
    f.extend_from_slice(b);
    s.write_all(&f)
}
fn get(s: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut l = [0u8; 2];
    s.read_exact(&mut l)?;
    let mut b = vec![0u8; u16::from_be_bytes(l) as usize];
    s.read_exact(&mut b)?;
    Ok(b)
}

fn tune(s: &TcpStream) -> io::Result<()> {
    s.set_nodelay(true)?;
    let ka = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(20))
        .with_interval(Duration::from_secs(5));
    let _ = socket2::SockRef::from(s).set_tcp_keepalive(&ka);
    Ok(())
}

fn handshake(mut s: TcpStream, psk: &[u8; 32], initiator: bool) -> io::Result<(Tx, Rx)> {
    tune(&s)?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(10)))?;
    let b = snow::Builder::new(PATTERN.parse().map_err(err)?)
        .psk(0, psk)
        .map_err(err)?
        .prologue(PROLOGUE)
        .map_err(err)?;
    let mut buf = vec![0u8; 256];
    let mut out = vec![0u8; 256];
    let hs = if initiator {
        let mut hs = b.build_initiator().map_err(err)?;
        let n = hs.write_message(&[], &mut buf).map_err(err)?;
        put(&mut s, &buf[..n])?;
        let m = get(&mut s)?;
        hs.read_message(&m, &mut out).map_err(err)?;
        hs
    } else {
        let mut hs = b.build_responder().map_err(err)?;
        let m = get(&mut s)?;
        hs.read_message(&m, &mut out).map_err(err)?;
        let n = hs.write_message(&[], &mut buf).map_err(err)?;
        put(&mut s, &buf[..n])?;
        hs
    };
    let st = Arc::new(hs.into_stateless_transport_mode().map_err(err)?);
    s.set_read_timeout(None)?;
    s.set_write_timeout(Some(Duration::from_secs(30)))?;
    let r = s.try_clone()?;
    Ok((
        Tx { s, st: st.clone(), n: 0, buf: vec![] },
        Rx { s: r, st, n: 0, buf: vec![] },
    ))
}

pub fn connect(addr: SocketAddr, psk: &[u8; 32]) -> io::Result<(Tx, Rx)> {
    handshake(TcpStream::connect_timeout(&addr, Duration::from_secs(4))?, psk, true)
}
pub fn accept(s: TcpStream, psk: &[u8; 32]) -> io::Result<(Tx, Rx)> {
    handshake(s, psk, false)
}

impl Tx {
    pub fn send<T: Serialize>(&mut self, m: &T) -> io::Result<()> {
        let b = postcard::to_allocvec(m).map_err(err)?;
        let mut wire = Vec::with_capacity(b.len() + 64);
        let mut parts = b.chunks(PART).peekable();
        while let Some(p) = parts.next() {
            self.buf.clear();
            self.buf.push(parts.peek().is_some() as u8);
            self.buf.extend_from_slice(p);
            let at = wire.len();
            let clen = self.buf.len() + 16;
            wire.extend_from_slice(&(clen as u16).to_be_bytes());
            wire.resize(at + 2 + clen, 0);
            self.st.write_message(self.n, &self.buf, &mut wire[at + 2..]).map_err(err)?;
            self.n += 1;
        }
        self.s.write_all(&wire)
    }
    pub fn close(&self) {
        let _ = self.s.shutdown(std::net::Shutdown::Both);
    }
    /// A handle that can abort the connection from another thread.
    pub fn stream(&self) -> io::Result<TcpStream> {
        self.s.try_clone()
    }
}

impl Rx {
    pub fn recv<T: DeserializeOwned>(&mut self) -> io::Result<T> {
        let mut msg = Vec::new();
        loop {
            let c = get(&mut self.s)?;
            if c.len() < 17 {
                return Err(err("short frame"));
            }
            self.buf.resize(c.len(), 0);
            let n = self.st.read_message(self.n, &c, &mut self.buf).map_err(err)?;
            self.n += 1;
            msg.extend_from_slice(&self.buf[1..n]);
            if msg.len() > MAX_MSG {
                return Err(err("message too large"));
            }
            if self.buf[0] == 0 {
                break;
            }
        }
        postcard::from_bytes(&msg).map_err(err)
    }
    pub fn timeout(&self, d: Option<Duration>) -> io::Result<()> {
        self.s.set_read_timeout(d)
    }
    pub fn peer(&self) -> io::Result<SocketAddr> {
        self.s.peer_addr()
    }
}
