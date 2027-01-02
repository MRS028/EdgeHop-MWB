// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds the paired PC with small UDP broadcasts. Only a PC holding the same key recognises one;
//! the TCP handshake is still what proves identity.
use blake2::{Blake2s256, Digest};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};

fn tag(psk: &[u8; 32], id: &[u8]) -> [u8; 32] {
    let mut h = Blake2s256::new();
    h.update(b"edgehop beacon v1");
    h.update(psk);
    h.update(id);
    h.finalize().into()
}
pub fn beacon(psk: &[u8; 32], id: &str) -> Vec<u8> {
    let mut b = b"EHOP".to_vec();
    b.extend_from_slice(&tag(psk, id.as_bytes()));
    b.extend_from_slice(id.as_bytes());
    b
}
/// Returns the sender's id when the beacon was made with our key.
pub fn parse(psk: &[u8; 32], b: &[u8]) -> Option<String> {
    if b.len() < 37 || b.len() > 100 || &b[..4] != b"EHOP" {
        return None;
    }
    let id = &b[36..];
    (tag(psk, id)[..] == b[4..36]).then(|| String::from_utf8_lossy(id).into_owned())
}
/// Broadcast from every local IPv4 address, so virtual adapters cannot hide the real one.
pub fn shout(msg: &[u8], port: u16) {
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "localhost".into());
    let mut ips: Vec<IpAddr> = (host.as_str(), 0u16).to_socket_addrs().map(|a| a.map(|x| x.ip()).collect()).unwrap_or_default();
    ips.push(Ipv4Addr::UNSPECIFIED.into());
    for ip in ips.into_iter().filter(|i| i.is_ipv4()) {
        if let Ok(s) = UdpSocket::bind(SocketAddr::new(ip, 0)) {
            let _ = s.set_broadcast(true);
            let _ = s.send_to(msg, (Ipv4Addr::BROADCAST, port));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn beacons() {
        let b = super::beacon(&[7; 32], "ABCDEF");
        assert_eq!(super::parse(&[7; 32], &b).as_deref(), Some("ABCDEF"));
        assert_eq!(super::parse(&[8; 32], &b), None);
    }
}
