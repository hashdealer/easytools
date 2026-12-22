//! aria2c invocation for a single direct HTTP(S) file and parsing of its console readout.
//!
//! No RPC, no config files, no netrc, no session files: every option is set here.
//! Retries are owned by the engine (one retry level, see ТЗ §6), so aria2c runs with
//! `--max-tries=1` and is restarted with `--continue=true` by the engine when needed.

use std::path::Path;

#[derive(Debug, Clone)]
pub struct Aria2Request<'a> {
    pub url: &'a str,
    pub dir: &'a Path,
    pub out_name: &'a str,
    /// Connections for this file (1..=16).
    pub connections: u32,
    /// Bytes per second; 0 = unlimited.
    pub speed_limit_bps: u64,
    /// aria2c exits when this process does (engine crash ⇒ no orphan downloads).
    pub stop_with_pid: Option<u32>,
    pub user_agent: &'a str,
    /// Size reported by the probe; aria2c fails if the server reports something else.
    pub expected_size: Option<u64>,
}

pub fn args(r: &Aria2Request<'_>) -> Vec<String> {
    let n = r.connections.clamp(1, 16);
    let mut a: Vec<String> = vec![
        "--no-conf=true".into(),
        "--no-netrc=true".into(),
        "--enable-rpc=false".into(),
        "--console-log-level=warn".into(),
        "--summary-interval=1".into(),
        "--show-console-readout=true".into(),
        "--human-readable=false".into(),
        "--enable-color=false".into(),
        "--download-result=hide".into(),
        format!("--dir={}", r.dir.display()),
        format!("--out={}", r.out_name),
        "--continue=true".into(),
        "--always-resume=true".into(),
        "--allow-overwrite=false".into(),
        "--auto-file-renaming=false".into(),
        "--file-allocation=none".into(),
        "--auto-save-interval=2".into(),
        format!("--max-connection-per-server={n}"),
        format!("--split={n}"),
        "--min-split-size=1M".into(),
        "--max-tries=1".into(),
        "--retry-wait=0".into(),
        "--connect-timeout=15".into(),
        "--timeout=30".into(),
        "--lowest-speed-limit=0".into(),
        "--check-certificate=true".into(),
        "--remote-time=false".into(),
        "--conditional-get=false".into(),
        "--http-accept-gzip=false".into(),
        "--content-disposition-default-utf8=true".into(),
        "--follow-torrent=false".into(),
        "--follow-metalink=false".into(),
        "--enable-http-pipelining=false".into(),
        format!("--user-agent={}", r.user_agent),
    ];
    if r.speed_limit_bps > 0 {
        a.push(format!(
            "--max-overall-download-limit={}",
            r.speed_limit_bps
        ));
    }
    if let Some(pid) = r.stop_with_pid {
        a.push(format!("--stop-with-process={pid}"));
    }
    // `--` ends option parsing: the URL can never be read as a flag.
    a.push("--".into());
    a.push(r.url.to_string());
    a
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Readout {
    pub done: u64,
    pub total: Option<u64>,
    pub connections: Option<u32>,
    pub speed_bps: Option<u64>,
    pub eta_sec: Option<u64>,
}

/// Parse a readout line like `[#77e7e4 13025280B/30000000B(43%) CN:4 DL:6400628B ETA:2s]`.
pub fn parse_readout(line: &str) -> Option<Readout> {
    let start = line.find("[#")?;
    let rest = &line[start + 2..];
    let end = rest.find(']')?;
    let mut parts = rest[..end].split_whitespace();
    let _gid = parts.next()?;
    let sizes = parts.next()?;
    let sizes = sizes.split('(').next()?;
    let (done, total) = match sizes.split_once('/') {
        Some((d, t)) => (bytes(d)?, bytes(t)),
        None => (bytes(sizes)?, None),
    };
    let mut r = Readout {
        done,
        total: total.filter(|t| *t > 0),
        ..Default::default()
    };
    for p in parts {
        if let Some(v) = p.strip_prefix("CN:") {
            r.connections = v.parse().ok();
        } else if let Some(v) = p.strip_prefix("DL:") {
            r.speed_bps = bytes(v);
        } else if let Some(v) = p.strip_prefix("ETA:") {
            r.eta_sec = duration(v);
        }
    }
    Some(r)
}

fn bytes(s: &str) -> Option<u64> {
    s.strip_suffix('B').unwrap_or(s).parse().ok()
}

/// "1h2m3s" → 3723
pub fn duration(s: &str) -> Option<u64> {
    let mut total = 0u64;
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else {
            let n: u64 = num.parse().ok()?;
            num.clear();
            total += n * match c {
                'h' => 3600,
                'm' => 60,
                's' => 1,
                _ => return None,
            };
        }
    }
    if !num.is_empty() {
        return None;
    }
    Some(total)
}

/// Extract `errorCode=N` from aria2c error output.
pub fn parse_error_code(line: &str) -> Option<u32> {
    let i = line.find("errorCode=")?;
    line[i + 10..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()
}

/// Extract an HTTP status reported by aria2c ("status=429" or "Unexpected status 429").
pub fn parse_http_status(line: &str) -> Option<u16> {
    for key in ["status=", "status "] {
        if let Some(i) = line.find(key) {
            let n: String = line[i + key.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(v) = n.parse() {
                return Some(v);
            }
        }
    }
    None
}

/// Classification of aria2c exit codes (see aria2c manual, "EXIT STATUS").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Temporary: network, timeout, too slow, unexpected response. Worth a retry.
    Transient,
    /// 404 / resource gone.
    NotFound,
    /// Disk full.
    Disk,
    /// File system / permission problem.
    Io,
    /// 401/403 style refusal.
    Auth,
    /// Anything else: let the engine fall back to the native downloader.
    Other,
}

pub fn classify_exit(code: i32) -> Failure {
    match code {
        2 | 5 | 6 | 7 | 19 | 22 | 29 => Failure::Transient,
        3 | 4 => Failure::NotFound,
        9 => Failure::Disk,
        13 | 15 | 16 | 17 | 18 => Failure::Io,
        24 => Failure::Auth,
        _ => Failure::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readout_observed_format() {
        // Captured from aria2c 1.37.0 piped output.
        let r =
            parse_readout("[#77e7e4 13025280B/30000000B(43%) CN:1 DL:6400628B ETA:2s]").unwrap();
        assert_eq!(
            r,
            Readout {
                done: 13025280,
                total: Some(30000000),
                connections: Some(1),
                speed_bps: Some(6400628),
                eta_sec: Some(2)
            }
        );
        let r = parse_readout("[#77e7e4 26001408B/30000000B(86%) CN:8 DL:8477798B]").unwrap();
        assert_eq!(r.eta_sec, None);
        assert_eq!(r.connections, Some(8));
        let r = parse_readout("[#77e7e4 16384B/30000000B(0%) CN:1 DL:16367B ETA:30m31s]").unwrap();
        assert_eq!(r.eta_sec, Some(1831));
    }

    #[test]
    fn readout_unknown_total_and_noise() {
        let r = parse_readout("[#ab 0B/0B CN:1 DL:0B]").unwrap();
        assert_eq!(r.total, None);
        assert!(parse_readout("FILE: a2/out.bin").is_none());
        assert!(parse_readout(" *** Download Progress Summary ***").is_none());
    }

    #[test]
    fn eta() {
        assert_eq!(duration("1h2m3s"), Some(3723));
        assert_eq!(duration("45s"), Some(45));
        assert_eq!(duration("x"), None);
    }

    #[test]
    fn errors() {
        assert_eq!(
            parse_error_code("Exception: [AbstractCommand.cc:351] errorCode=3 URI=http://x"),
            Some(3)
        );
        assert_eq!(parse_http_status("errorCode=22 ... status=429"), Some(429));
        assert_eq!(classify_exit(9), Failure::Disk);
        assert_eq!(classify_exit(3), Failure::NotFound);
    }

    #[test]
    fn url_cannot_become_flag() {
        let dir = std::path::PathBuf::from("/tmp/x");
        let a = args(&Aria2Request {
            url: "--on-download-complete=/bin/sh",
            dir: &dir,
            out_name: "f.bin",
            connections: 99,
            speed_limit_bps: 0,
            stop_with_pid: Some(1),
            user_agent: "EasyTools",
            expected_size: None,
        });
        let dashdash = a.iter().position(|s| s == "--").unwrap();
        assert_eq!(a[dashdash + 1], "--on-download-complete=/bin/sh");
        assert_eq!(dashdash + 2, a.len());
        assert!(a.contains(&"--split=16".to_string()), "connections clamped");
        assert!(a.contains(&"--no-conf=true".to_string()));
        assert!(a.contains(&"--enable-rpc=false".to_string()));
    }
}
