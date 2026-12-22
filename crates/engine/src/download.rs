//! Downloaders for a single direct file: aria2c (parallel ranges) and a native
//! single-connection downloader that also resumes with If-Range.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use easytools_media::aria2c;
use futures_util::StreamExt;
use reqwest::{StatusCode, header};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::probe::{self, HttpFailure};
use crate::proc;

#[derive(Debug, Clone, Copy, Default)]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
    pub speed_bps: Option<u64>,
    pub eta_sec: Option<u64>,
    pub connections: Option<u32>,
}

pub type OnProgress = Arc<dyn Fn(Progress) + Send + Sync>;

#[derive(Debug, Clone)]
pub enum DlError {
    Cancelled,
    Http(HttpFailure),
    /// Server sent a different version than the one we started with.
    SourceChanged,
    Disk,
    Io(String),
    /// aria2c failed in a way the native downloader may handle.
    AriaFailed(String),
}

pub struct Validators<'a> {
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
    pub size: Option<u64>,
}

// ───────────────────────────── aria2c ─────────────────────────────

pub struct AriaJob<'a> {
    pub tool: &'a Path,
    pub url: &'a Url,
    pub dir: &'a Path,
    pub out_name: &'a str,
    pub connections: u32,
    pub speed_limit_bps: u64,
    pub expected_size: Option<u64>,
}

pub async fn aria2(
    j: AriaJob<'_>,
    cancel: &CancellationToken,
    on: &OnProgress,
) -> Result<(), DlError> {
    let args = aria2c::args(&aria2c::Aria2Request {
        url: j.url.as_str(),
        dir: j.dir,
        out_name: j.out_name,
        connections: j.connections,
        speed_limit_bps: j.speed_limit_bps,
        stop_with_pid: Some(std::process::id()),
        user_agent: crate::USER_AGENT,
        expected_size: j.expected_size,
    });
    let mut p =
        proc::spawn(j.tool, &args).map_err(|e| DlError::AriaFailed(format!("spawn: {e}")))?;
    let stdout = p.child.stdout.take().unwrap();
    let stderr = p.child.stderr.take().unwrap();
    let on2 = on.clone();
    let total = j.expected_size;
    let errors: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let errs2 = errors.clone();
    let read_out = tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).split(b'\n');
        while let Ok(Some(raw)) = lines.next_segment().await {
            let line = String::from_utf8_lossy(&raw);
            for part in line.split('\r') {
                if let Some(r) = aria2c::parse_readout(part) {
                    on2(Progress {
                        done: r.done,
                        total: r.total.or(total),
                        speed_bps: r.speed_bps,
                        eta_sec: r.eta_sec,
                        connections: r.connections,
                    });
                } else if part.contains("errorCode=")
                    || part.contains("[ERROR]")
                    || part.contains("status=")
                {
                    let mut e = errs2.lock().unwrap();
                    if e.len() < 20 {
                        e.push(part.chars().take(300).collect());
                    }
                }
            }
        }
    });
    let errs3 = errors.clone();
    let read_err = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut e = errs3.lock().unwrap();
            if e.len() < 20 {
                e.push(line.chars().take(300).collect());
            }
        }
    });
    let status = tokio::select! {
        s = p.child.wait() => s,
        _ = cancel.cancelled() => {
            p.stop_tree().await;
            let _ = read_out.await;
            let _ = read_err.await;
            return Err(DlError::Cancelled);
        }
    };
    let _ = read_out.await;
    let _ = read_err.await;
    let code = status
        .map_err(|e| DlError::AriaFailed(e.to_string()))?
        .code()
        .unwrap_or(-1);
    if code == 0 {
        return Ok(());
    }
    let errs = errors.lock().unwrap().clone();
    let http = errs.iter().find_map(|l| aria2c::parse_http_status(l));
    let detail_code = errs
        .iter()
        .find_map(|l| aria2c::parse_error_code(l))
        .unwrap_or(code as u32);
    match (http, aria2c::classify_exit(detail_code as i32)) {
        (Some(429), _) => Err(DlError::Http(HttpFailure::RateLimited(None))),
        (Some(401 | 403), _) | (_, aria2c::Failure::Auth) => {
            Err(DlError::Http(HttpFailure::Forbidden(http.unwrap_or(403))))
        }
        (_, aria2c::Failure::NotFound) => {
            Err(DlError::Http(HttpFailure::NotFound(http.unwrap_or(404))))
        }
        (_, aria2c::Failure::Disk) => Err(DlError::Disk),
        (_, aria2c::Failure::Io) => Err(DlError::Io(format!("aria2c exit {detail_code}"))),
        (_, aria2c::Failure::Transient) => Err(DlError::Http(HttpFailure::Network(format!(
            "aria2c exit {detail_code}"
        )))),
        (_, aria2c::Failure::Other) => {
            Err(DlError::AriaFailed(format!("aria2c exit {detail_code}")))
        }
    }
}

// ───────────────────────────── native ─────────────────────────────

pub struct NativeJob<'a> {
    pub client: &'a reqwest::Client,
    pub url: &'a Url,
    pub part: &'a Path,
    pub validators: Validators<'a>,
    pub range_supported: bool,
    pub speed_limit_bps: u64,
}

pub async fn native(
    j: NativeJob<'_>,
    cancel: &CancellationToken,
    on: &OnProgress,
) -> Result<(), DlError> {
    let mut offset = tokio::fs::metadata(j.part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    let expected = j.validators.size;
    if let Some(total) = expected {
        if offset == total && total > 0 {
            return Ok(());
        }
        if offset > total {
            return Err(DlError::SourceChanged);
        }
    }
    let mut req = j
        .client
        .get(j.url.clone())
        .header(header::ACCEPT_ENCODING, "identity");
    let resuming = offset > 0 && j.range_supported;
    if resuming {
        req = req.header(header::RANGE, format!("bytes={offset}-"));
        // If-Range needs a strong validator; weak ETags fall back to Last-Modified.
        match (
            j.validators.etag.filter(|e| !e.starts_with("W/")),
            j.validators.last_modified,
        ) {
            (Some(e), _) => req = req.header(header::IF_RANGE, e),
            (None, Some(lm)) => req = req.header(header::IF_RANGE, lm),
            (None, None) => {}
        }
    }
    let resp = tokio::select! {
        r = req.send() => r.map_err(|e| DlError::Http(probe::classify_reqwest(&e)))?,
        _ = cancel.cancelled() => return Err(DlError::Cancelled),
    };
    let status = resp.status();
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(j.part)
        .await
        .map_err(io_err)?;
    match status {
        StatusCode::PARTIAL_CONTENT if resuming => {
            let cr = resp
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(probe::parse_content_range);
            match cr {
                Some((start, _, total))
                    if start == offset && (expected.is_none() || total == expected) => {}
                _ => return Err(DlError::SourceChanged),
            }
        }
        StatusCode::OK => {
            // Full body: either no range support, or If-Range saw a new version.
            if resuming {
                let new_etag = resp
                    .headers()
                    .get(header::ETAG)
                    .and_then(|v| v.to_str().ok());
                if new_etag.is_some() && new_etag != j.validators.etag {
                    return Err(DlError::SourceChanged);
                }
            }
            if let (Some(exp), Some(len)) = (expected, resp.content_length())
                && exp != len
            {
                return Err(DlError::SourceChanged);
            }
            file.set_len(0).await.map_err(io_err)?;
            offset = 0;
        }
        StatusCode::RANGE_NOT_SATISFIABLE if expected == Some(offset) => return Ok(()),
        StatusCode::RANGE_NOT_SATISFIABLE => return Err(DlError::SourceChanged),
        s => return Err(DlError::Http(probe::classify_status(s, resp.headers()))),
    }
    let total = expected.or_else(|| resp.content_length().map(|l| l + offset));
    let mut stream = resp.bytes_stream();
    let mut done = offset;
    let started = Instant::now();
    let mut window_start = Instant::now();
    let mut window_bytes = 0u64;
    let mut speed: Option<u64> = None;
    let mut last_report = Instant::now() - Duration::from_secs(1);
    loop {
        let chunk = tokio::select! {
            c = stream.next() => c,
            _ = cancel.cancelled() => {
                let _ = file.flush().await;
                return Err(DlError::Cancelled);
            }
        };
        let Some(chunk) = chunk else { break };
        let chunk = chunk.map_err(|e| DlError::Http(probe::classify_reqwest(&e)))?;
        file.write_all(&chunk).await.map_err(io_err)?;
        done += chunk.len() as u64;
        window_bytes += chunk.len() as u64;
        if let Some(t) = total
            && done > t
        {
            return Err(DlError::SourceChanged);
        }
        let el = window_start.elapsed();
        if el >= Duration::from_millis(500) {
            let s = (window_bytes as f64 / el.as_secs_f64()) as u64;
            speed = Some(speed.map_or(s, |old| (old + s) / 2));
            window_start = Instant::now();
            window_bytes = 0;
        }
        if j.speed_limit_bps > 0 {
            let should = Duration::from_secs_f64((done - offset) as f64 / j.speed_limit_bps as f64);
            let el = started.elapsed();
            if should > el {
                tokio::select! {
                    _ = tokio::time::sleep(should - el) => {}
                    _ = cancel.cancelled() => { let _ = file.flush().await; return Err(DlError::Cancelled); }
                }
            }
        }
        if last_report.elapsed() >= Duration::from_millis(250) {
            last_report = Instant::now();
            let eta = match (total, speed) {
                (Some(t), Some(s)) if s > 0 => Some((t.saturating_sub(done)) / s),
                _ => None,
            };
            on(Progress {
                done,
                total,
                speed_bps: speed,
                eta_sec: eta,
                connections: Some(1),
            });
        }
    }
    file.flush().await.map_err(io_err)?;
    file.sync_all().await.map_err(io_err)?;
    if let Some(t) = total
        && done != t
    {
        // Connection closed early: keep the partial file, the engine retries.
        return Err(DlError::Http(HttpFailure::Network("short body".into())));
    }
    on(Progress {
        done,
        total: Some(done),
        speed_bps: speed,
        eta_sec: Some(0),
        connections: Some(1),
    });
    Ok(())
}

fn io_err(e: std::io::Error) -> DlError {
    if is_disk_full(&e) {
        DlError::Disk
    } else {
        DlError::Io(e.kind().to_string())
    }
}

pub fn is_disk_full(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::StorageFull
        || e.raw_os_error() == Some(28)
        || e.raw_os_error() == Some(112)
}
