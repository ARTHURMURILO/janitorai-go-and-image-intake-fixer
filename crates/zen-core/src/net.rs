//! Network helpers: SSRF classification, private-IP rules, the bare-host
//! allowlist, client IP (X-Forwarded-For trust) and constant-time compares.
//!
//! All of these are shared by image intake, forward-mode validation and the
//! doctor so the security posture cannot drift between call sites.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use url::Url;

/// Resolves hostnames to addresses. Injectable so tests never touch DNS.
pub trait HostResolver: Send + Sync {
    fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<IpAddr>>;
}

/// OS resolver (blocking; the Python bridge resolves synchronously too).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemResolver;

impl HostResolver for SystemResolver {
    fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<IpAddr>> {
        let addrs: Vec<IpAddr> = (host, port).to_socket_addrs()?.map(|sa| sa.ip()).collect();
        Ok(addrs)
    }
}

/// A resolver with deterministic answers for tests.
#[derive(Debug, Default, Clone)]
pub struct StaticResolver {
    pub hosts: std::collections::HashMap<String, Vec<IpAddr>>,
}

impl HostResolver for StaticResolver {
    fn resolve(&self, host: &str, _port: u16) -> std::io::Result<Vec<IpAddr>> {
        self.hosts
            .get(&host.to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "dns"))
    }
}

fn v4_is_private_or_reserved(a: Ipv4Addr) -> bool {
    let o = a.octets();
    a.is_private()
        || a.is_loopback()
        || a.is_link_local()
        || a.is_multicast()
        || a.is_unspecified()
        || a.is_broadcast()
        // 0.0.0.0/8
        || o[0] == 0
        // carrier-grade NAT 100.64.0.0/10
        || (o[0] == 100 && (64..=127).contains(&o[1]))
        // 192.0.0.0/24 (IETF protocol assignments)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        // documentation / benchmark / reserved ranges (Python ipaddress is_reserved)
        || (o[0] == 192 && o[1] == 0 && o[2] == 2)
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113)
        || o[0] >= 240
}

fn v6_is_private_or_reserved(a: Ipv6Addr) -> bool {
    if let Some(m) = a.to_ipv4_mapped() {
        return v4_is_private_or_reserved(m);
    }
    let seg = a.segments();
    a.is_loopback()
        || a.is_unspecified()
        || a.is_multicast()
        // unique local fc00::/7
        || (seg[0] & 0xfe00) == 0xfc00
        // link local fe80::/10
        || (seg[0] & 0xffc0) == 0xfe80
        // documentation 2001:db8::/32
        || (seg[0] == 0x2001 && seg[1] == 0x0db8)
        // IPv4-compatible / NAT64 well-known 64:ff9b::/96
        || seg[0] == 0x0064
}

/// True for any address that must never count as public infrastructure
/// (loopback, private, link-local, reserved, multicast, unspecified).
pub fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_is_private_or_reserved(v4),
        IpAddr::V6(v6) => v6_is_private_or_reserved(v6),
    }
}

/// String form of [`is_private_ip`]; mirrors Python `_is_private_ip`.
pub fn is_private_ip_str(raw: &str) -> bool {
    let v = raw.trim().trim_matches(|c| c == '[' || c == ']');
    if v.is_empty() {
        return false;
    }
    if v.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match v.parse::<IpAddr>() {
        Ok(ip) => is_private_ip(ip),
        Err(_) => false,
    }
}

/// Parse `(host, port)` from an absolute http(s) URL.
pub fn parse_http_url(url: &str) -> Option<(String, u16)> {
    let parsed = Url::parse(url).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    let host = parsed.host_str()?.to_string();
    let port = parsed
        .port_or_known_default()
        .or(Some(if parsed.scheme() == "https" { 443 } else { 80 }))?;
    Some((host, port))
}

/// SSRF gate: scheme, hostname and **every** resolved address must be public.
pub fn is_fetchable_public_url(resolver: &dyn HostResolver, url: &str) -> bool {
    let Some((host, port)) = parse_http_url(url) else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    match resolver.resolve(&host, port) {
        Ok(addrs) if !addrs.is_empty() => addrs.iter().all(|ip| !is_private_ip(*ip)),
        _ => false,
    }
}

/// Bare-host allowlist match for `IMAGE_INTAKE_HOSTS`.
///
/// Compares hostnames only: the old Python form compared `host:port` against
/// bare entries, so an explicit port silently skipped the check.
pub fn host_allowed(allowlist: &[String], url: &str) -> bool {
    if allowlist.is_empty() {
        return true;
    }
    let Some((host, _port)) = parse_http_url(url) else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    allowlist.iter().any(|entry| {
        let entry = entry.trim().to_ascii_lowercase();
        host == entry || host.ends_with(&format!(".{}", entry))
    })
}

/// Best client IP: XFF is trusted only from a loopback peer (the tunnel
/// agent), and only its last (edge-appended) hop.
pub fn client_ip(peer: IpAddr, xff: Option<&str>) -> IpAddr {
    if peer.is_loopback() {
        if let Some(xff) = xff {
            if let Some(last) = xff.split(',').next_back() {
                if let Ok(ip) = last.trim().parse::<IpAddr>() {
                    return ip;
                }
            }
        }
    }
    peer
}

/// Constant-time byte comparison (length differences still short-circuit, as
/// with `hmac.compare_digest`).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn resolver_with(pairs: &[(&str, &[u8; 4])]) -> StaticResolver {
        let mut hosts = HashMap::new();
        for (host, ip) in pairs {
            hosts.insert(
                (*host).to_string(),
                vec![IpAddr::V4(Ipv4Addr::new(ip[0], ip[1], ip[2], ip[3]))],
            );
        }
        StaticResolver { hosts }
    }

    #[test]
    fn private_ip_classification_matches_python_contract() {
        assert!(!is_private_ip_str("::ffff:8.8.8.8"));
        assert!(is_private_ip_str("::ffff:192.168.1.5"));
        assert!(is_private_ip_str("fd00::1"));
        assert!(is_private_ip_str("10.0.0.5"));
        assert!(is_private_ip_str("127.0.0.1"));
        assert!(is_private_ip_str("169.254.169.254"));
        assert!(is_private_ip_str("192.168.0.1"));
        assert!(is_private_ip_str("::1"));
        assert!(!is_private_ip_str("8.8.8.8"));
        assert!(!is_private_ip_str("1.1.1.1"));
        assert!(!is_private_ip_str("not-an-ip"));
        assert!(is_private_ip_str("localhost"));
        // reserved/documentation ranges are not public fetch targets
        assert!(is_private_ip_str("203.0.113.9"));
        assert!(is_private_ip_str("240.0.0.1"));
    }

    #[test]
    fn ssrf_gate_blocks_private_and_non_http() {
        let r = resolver_with(&[
            ("example.com", &[93, 184, 216, 34]),
            ("private.test", &[192, 168, 1, 10]),
            ("loop.test", &[127, 0, 0, 1]),
            ("metadata.test", &[169, 254, 169, 254]),
        ]);
        assert!(is_fetchable_public_url(&r, "https://example.com/a.png"));
        assert!(!is_fetchable_public_url(&r, "http://127.0.0.1:8081/x"));
        assert!(!is_fetchable_public_url(
            &r,
            "http://169.254.169.254/latest"
        ));
        assert!(!is_fetchable_public_url(&r, "http://192.168.0.1/x"));
        assert!(!is_fetchable_public_url(&r, "http://private.test/x"));
        assert!(!is_fetchable_public_url(&r, "file:///etc/passwd"));
        assert!(!is_fetchable_public_url(&r, "http://metadata.test/latest"));
        assert!(!is_fetchable_public_url(&r, "http://unknown.example/x"));
    }

    #[test]
    fn allowlist_matches_bare_hostnames() {
        let allow = vec!["allowed.example".to_string()];
        assert!(host_allowed(&allow, "https://allowed.example/a.png"));
        assert!(host_allowed(&allow, "https://cdn.allowed.example/a.png"));
        assert!(host_allowed(&allow, "https://allowed.example:443/a.png"));
        assert!(!host_allowed(&allow, "https://evil.tld:443/a.png"));
        assert!(!host_allowed(&allow, "https://evilallowed.example/a.png"));
        assert!(host_allowed(&[], "https://anything.example/a.png"));
    }

    #[test]
    fn xff_trust_only_from_loopback_and_last_hop_wins() {
        let peer: IpAddr = "203.0.113.7".parse().unwrap();
        assert_eq!(
            client_ip(peer, Some("1.2.3.4, 9.9.9.9")),
            peer,
            "direct LAN hit ignores forged XFF"
        );
        let tunnel: IpAddr = "127.0.0.1".parse().unwrap();
        assert_eq!(
            client_ip(tunnel, Some("1.2.3.4, 9.9.9.9")),
            "9.9.9.9".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            client_ip(tunnel, Some("9.9.9.9")),
            "9.9.9.9".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn constant_time_eq_works() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret2"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn parse_http_url_basics() {
        assert_eq!(
            parse_http_url("https://example.com/a.png"),
            Some(("example.com".to_string(), 443))
        );
        assert_eq!(
            parse_http_url("http://example.com:8080/a.png"),
            Some(("example.com".to_string(), 8080))
        );
        assert!(parse_http_url("ftp://example.com/x").is_none());
        assert!(parse_http_url("not a url").is_none());
    }
}
