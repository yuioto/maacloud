//! Local UDP candidates. Only the node's optional STUN address is resolved.
use anyhow::{Context, Result, ensure};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    time::{Duration, Instant},
};
use str0m::{
    Candidate, Input, Rtc,
    net::{Protocol, Receive, Transmit},
};

pub(super) struct Transport(Vec<(SocketAddr, UdpSocket)>);

impl Transport {
    pub fn bind(rtc: &mut Rtc, stun: Option<&str>) -> Result<Self> {
        let mut sockets = Vec::new();
        for nic in if_addrs::get_if_addrs()? {
            let ip = nic.ip();
            if !nic.is_oper_up() || nic.is_loopback() || nic.is_link_local() {
                continue;
            }
            if let Ok(s) = UdpSocket::bind((ip, 0)) {
                sockets.push((s.local_addr()?, s));
                if sockets.len() == 16 {
                    break;
                }
            }
        }
        if sockets.is_empty() {
            let s = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
            sockets.push((s.local_addr()?, s));
        }
        for (addr, _) in &sockets {
            if let Ok(candidate) = Candidate::host(*addr, "udp") {
                rtc.add_local_candidate(candidate);
            }
        }
        if let Some(url) = stun {
            let name = stun_authority(url)?;
            // Missing routes, firewalls and DNS outages must not block LAN sessions.
            if let Ok(mut answers) = name.to_socket_addrs()
                && let Some((server, base, socket)) = answers.find_map(|server| {
                    let ip = source_ip(server).ok()?;
                    let (base, socket) = sockets.iter().find(|(a, _)| a.ip() == ip)?;
                    Some((server, base, socket))
                })
                && let Ok(mapped) = mapping(socket, server)
                && mapped != *base
                && let Ok(candidate) = Candidate::server_reflexive(mapped, *base, "udp")
            {
                rtc.add_local_candidate(candidate);
            }
        }
        for (_, s) in &sockets {
            s.set_nonblocking(true)?;
        }
        Ok(Self(sockets))
    }

    pub fn send(&self, packet: Transmit) {
        if let Some((_, s)) = self.0.iter().find(|(addr, _)| *addr == packet.source) {
            // Unreachable candidate pairs are normal during ICE negotiation.
            let _ = s.send_to(&packet.contents, packet.destination);
        }
    }

    pub fn receive(&self, rtc: &mut Rtc) -> Result<bool> {
        let mut buf = [0u8; 4096];
        for (addr, s) in &self.0 {
            if let Ok((len, from)) = s.recv_from(&mut buf)
                && let Ok(packet) = Receive::new(Protocol::Udp, from, *addr, &buf[..len])
            {
                let input = Input::Receive(Instant::now(), packet);
                if rtc.accepts(&input) {
                    rtc.handle_input(input)?;
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

fn stun_authority(url: &str) -> Result<String> {
    let host = url
        .strip_prefix("stun:")
        .context("expected stun:host[:port]")?;
    ensure!(
        !host.is_empty()
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c)),
        "invalid STUN server"
    );
    let addr = if !host.contains(':') || host.ends_with(']') {
        format!("{host}:3478")
    } else {
        host.into()
    };
    let (name, port) = addr.rsplit_once(':').context("invalid STUN address")?;
    ensure!(
        !name.is_empty()
            && port.parse::<u16>()? > 0
            && (!name.contains(':') || addr.parse::<SocketAddr>().is_ok()),
        "invalid STUN address"
    );
    Ok(addr)
}

fn source_ip(server: SocketAddr) -> Result<IpAddr> {
    let socket = UdpSocket::bind(if server.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })?;
    socket.connect(server)?;
    Ok(socket.local_addr()?.ip())
}

// RFC 8489 unauthenticated Binding, independent of ICE's authenticated checks.
// Use the actual host socket so its UDP NAT mapping belongs to this session.
fn mapping(socket: &UdpSocket, server: SocketAddr) -> Result<SocketAddr> {
    let mut request = [0; 20];
    request[..8].copy_from_slice(&[0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
    getrandom::fill(&mut request[8..]).map_err(|_| anyhow::anyhow!("no entropy"))?;
    let mut buf = [0; 2048];
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    for _ in 0..2 {
        socket.send_to(&request, server)?;
        if let Ok((n, source)) = socket.recv_from(&mut buf)
            && source == server
            && let Some(addr) = mapped_address(&buf[..n], &request)
        {
            return Ok(addr);
        }
    }
    anyhow::bail!("STUN server unavailable")
}

fn mapped_address(response: &[u8], request: &[u8; 20]) -> Option<SocketAddr> {
    let word = |v: &[u8]| u16::from_be_bytes([v[0], v[1]]);
    if response.len() < 20
        || word(response) != 0x0101
        || response[4..20] != request[4..]
        || word(&response[2..]) as usize != response.len() - 20
    {
        return None;
    }
    let mut attrs = &response[20..];
    while attrs.len() >= 4 {
        let n = word(&attrs[2..]) as usize;
        let data = attrs.get(4..4 + n)?;
        if word(attrs) == 0x0020 && n >= 4 {
            let port = word(&data[2..]) ^ word(&request[4..]);
            let mut raw = [0; 16];
            for (out, (byte, mask)) in raw.iter_mut().zip(data[4..].iter().zip(&request[4..])) {
                *out = byte ^ mask;
            }
            let ip = match (data[1], n) {
                (1, 8) => IpAddr::V4(Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3])),
                (2, 20) => IpAddr::V6(Ipv6Addr::from(raw)),
                _ => return None,
            };
            return (port != 0).then_some(SocketAddr::new(ip, port));
        }
        attrs = attrs.get(4 + n.next_multiple_of(4)..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accept_stun_endpoints() {
        assert_eq!(
            stun_authority("stun:example.org").unwrap(),
            "example.org:3478"
        );
        assert_eq!(stun_authority("stun:[::1]:9999").unwrap(), "[::1]:9999");
        for bad in [
            "",
            "turn:example.org",
            "https://example.org",
            "stun:user@example.org",
            "stun:bad:0",
            "stun:x:1234/path",
        ] {
            assert!(stun_authority(bad).is_err());
        }
    }

    #[test]
    fn binding_response_must_match_the_full_transaction() {
        let mut request = [0; 20];
        request[4..8].copy_from_slice(&[0x21, 0x12, 0xa4, 0x42]);
        let mut response = request.to_vec();
        response[..4].copy_from_slice(&[1, 1, 0, 12]);
        response.extend([
            0,
            32,
            0,
            8,
            0,
            1,
            0x21 ^ 0x13,
            0x12 ^ 0x88,
            0x21 ^ 192,
            0x12,
            0xa4 ^ 2,
            0x42 ^ 10,
        ]);
        assert_eq!(
            mapped_address(&response, &request),
            Some("192.0.2.10:5000".parse().unwrap())
        );
        for end in 0..response.len() {
            assert!(mapped_address(&response[..end], &request).is_none());
        }
        response[19] ^= 1;
        assert!(mapped_address(&response, &request).is_none());
    }
}
