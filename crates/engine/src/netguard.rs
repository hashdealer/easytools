//! Outbound request guard for untrusted links.
//!
//! Ported from CnPTools `security.py::public_addresses` (MIT, © 2026 CnPTools contributors).
//! CnPTools used a loopback egress proxy; EasyTools must not listen on ports, so the
//! check lives in the HTTP client's own DNS resolver and redirect policy instead.
//! aria2c and yt-dlp resolve names themselves; see STATUS.md for the residual risk.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::{Host, Url};

pub const MAX_URL_LEN: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlRejection {
    TooLong,
    Invalid,
    Scheme,
    Credentials,
    LocalHost,
    PrivateAddress,
}

/// Debug builds may allow loopback for the local test stand. Release builds never do.
pub fn loopback_allowed() -> bool {
    cfg!(debug_assertions)
        && std::env::var_os("EASYTOOLS_TEST_ALLOW_LOOPBACK").is_some_and(|v| v == "1")
}

pub fn parse_untrusted(raw: &str) -> Result<Url, UrlRejection> {
    if raw.len() > MAX_URL_LEN {
        return Err(UrlRejection::TooLong);
    }
    let url = Url::parse(raw.trim()).map_err(|_| UrlRejection::Invalid)?;
    check_url(&url)?;
    Ok(url)
}

/// Scheme, credentials and literal-host checks. DNS names are checked at connect time.
pub fn check_url(url: &Url) -> Result<(), UrlRejection> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(UrlRejection::Scheme);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlRejection::Credentials);
    }
    match url.host() {
        None => Err(UrlRejection::Invalid),
        Some(Host::Ipv4(ip)) => check_ip(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => check_ip(IpAddr::V6(ip)),
        Some(Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            let local = d == "localhost"
                || d.ends_with(".localhost")
                || d.ends_with(".local")
                || d.ends_with(".internal")
                || d.ends_with(".home.arpa")
                || !d.contains('.');
            if local && !(loopback_allowed() && d == "localhost") {
                return Err(UrlRejection::LocalHost);
            }
            Ok(())
        }
    }
}

fn check_ip(ip: IpAddr) -> Result<(), UrlRejection> {
    if is_public(ip) || (loopback_allowed() && ip.is_loopback()) {
        Ok(())
    } else {
        Err(UrlRejection::PrivateAddress)
    }
}

pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local() // includes 169.254.169.254 metadata
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64.0.0/10 CGNAT
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24
        || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18.0.0/15 benchmarking
        || o[0] >= 240) // reserved
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let s = ip.segments();
    // NAT64 64:ff9b::/96 and 6to4 2002::/16 embed an IPv4 address.
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
        return is_public_v4(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            s[6] as u8,
            (s[7] >> 8) as u8,
            s[7] as u8,
        ));
    }
    if s[0] == 0x2002 {
        return is_public_v4(Ipv4Addr::new(
            (s[1] >> 8) as u8,
            s[1] as u8,
            (s[2] >> 8) as u8,
            s[2] as u8,
        ));
    }
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00 // unique local
        || (s[0] & 0xffc0) == 0xfe80 // link-local
        || (s[0] & 0xffc0) == 0xfec0 // site-local (deprecated)
        || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
        || (s[0] == 0x2001 && s[1] == 0) // Teredo
        || (s[0] == 0x0100 && s[1..4] == [0, 0, 0]) // discard-only
        || s[0..6] == [0, 0, 0, 0, 0, 0]) // IPv4-compatible (deprecated)
}

/// Reject the whole answer when any address is not public (DNS rebinding with mixed
/// answers), as CnPTools did.
pub fn filter_addresses(addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, UrlRejection> {
    if addrs.is_empty() {
        return Err(UrlRejection::Invalid);
    }
    let allow_loop = loopback_allowed();
    if addrs
        .iter()
        .all(|a| is_public(a.ip()) || (allow_loop && a.ip().is_loopback()))
    {
        Ok(addrs)
    } else {
        Err(UrlRejection::PrivateAddress)
    }
}

/// DNS resolver for reqwest that refuses non-public answers on every connection,
/// including connections made after redirects.
#[derive(Debug, Default, Clone)]
pub struct GuardedResolver;

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let ok = filter_addresses(addrs).map_err(
                |e| -> Box<dyn std::error::Error + Send + Sync> {
                    Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!("blocked address: {e:?}"),
                    ))
                },
            )?;
            let it: Addrs = Box::new(ok.into_iter());
            Ok(it)
        })
    }
}

pub fn http_client(user_agent: &str) -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(user_agent)
        .dns_resolver(Arc::new(GuardedResolver))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("too many redirects")
            } else if let Err(e) = check_url(attempt.url()) {
                attempt.error(format!("redirect blocked: {e:?}"))
            } else {
                attempt.follow()
            }
        }))
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(30))
        .no_proxy() // the browser's proxy is not inherited (ТЗ §6); system proxy env is ignored too
        .build()
        .expect("http client")
}

/// URL without query, fragment and credentials, for logs and history.
pub fn redact(url: &Url) -> String {
    let mut u = url.clone();
    u.set_query(None);
    u.set_fragment(None);
    let _ = u.set_username("");
    let _ = u.set_password(None);
    let s = u.to_string();
    if url.query().is_some() {
        format!("{s}?…")
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_destinations_rejected() {
        // Same set as CnPTools test_private_destination_rejected.
        for ip in [
            "127.0.0.1",
            "::1",
            "10.0.0.2",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "fe80::1",
            "::ffff:127.0.0.1",
            "100.64.0.1",
            "0.0.0.0",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "fc00::1",
            "64:ff9b::7f00:1",
            "2002:c0a8:0101::1",
            "2001:db8::1",
            "224.0.0.1",
            "255.255.255.255",
            "198.18.0.1",
            "240.0.0.1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "93.184.216.34",
            "2606:4700::1111",
            "1.1.1.1",
            "64:ff9b::808:808",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn mixed_answers_rejected() {
        let good: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let bad: SocketAddr = "127.0.0.1:443".parse().unwrap();
        if !loopback_allowed() {
            assert!(filter_addresses(vec![good, bad]).is_err());
            assert!(filter_addresses(vec![bad]).is_err());
        }
        assert!(filter_addresses(vec![good]).is_ok());
        assert!(filter_addresses(vec![]).is_err());
    }

    #[test]
    fn url_checks() {
        if loopback_allowed() {
            return; // test-stand override active in this process
        }
        // Cases from CnPTools test_security_storage.py plus EasyTools specifics.
        for bad in [
            "file:///etc/passwd",
            "http://localhost/",
            "https://youtube.com@127.0.0.1/",
            "http://169.254.169.254/latest",
            "ftp://example.org/a",
            "javascript:alert(1)",
            "http://[::1]/",
            "http://0x7f000001/",
            "http://2130706433/",
            "http://router/",
            "http://printer.local/",
            "https://user:pass@example.org/f",
        ] {
            assert!(parse_untrusted(bad).is_err(), "{bad}");
        }
        for good in [
            "https://example.org/video.mp4",
            "http://cdn.example.org:8080/x.bin?sig=1",
        ] {
            assert!(parse_untrusted(good).is_ok(), "{good}");
        }
        assert!(parse_untrusted(&format!("https://e.org/{}", "a".repeat(5000))).is_err());
    }

    #[test]
    fn redaction() {
        let u =
            Url::parse("https://cdn.example.org/v/1.mp4?Signature=SECRET&Expires=1#t=3").unwrap();
        let r = redact(&u);
        assert!(!r.contains("SECRET"));
        assert_eq!(r, "https://cdn.example.org/v/1.mp4?…");
    }
}
