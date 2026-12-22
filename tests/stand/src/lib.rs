//! Controlled HTTP test stand for EasyTools (never shipped).
//!
//! `GET /f/<name>?size=N&range=1&rate=BPS&fail_at=BYTES&e429=N&ra=SECS&html=1`
//!
//! * content is a deterministic function of (name, version), so tests know the SHA-256;
//! * `range=0` ignores Range headers (like servers without Range support);
//! * `e429_after=K` lets the first K requests through before the 429s start;
//! * `rate` limits bytes/s per response; `fail_at` drops the connection once per
//!   `fail_count` after that many body bytes; `e429=N` answers the first N requests
//!   with 429 and `Retry-After: ra`;
//! * `Stand::bump_version` changes content and ETag (source changed mid-download).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const BLOCK: u64 = 4096;

fn block_seed(name: &str, version: u32, block: u64) -> u64 {
    let mut h: u64 =
        0xcbf29ce484222325 ^ ((version as u64) << 32) ^ block.wrapping_mul(0x9E3779B97F4A7C15);
    for b in name.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    h | 1
}

/// Fill `buf` with content bytes starting at `offset`.
pub fn fill(name: &str, version: u32, offset: u64, buf: &mut [u8]) {
    let mut pos = offset;
    let mut i = 0;
    while i < buf.len() {
        let block = pos / BLOCK;
        let mut x = block_seed(name, version, block);
        let start_in_block = pos % BLOCK;
        // advance generator to start_in_block (8 bytes per step)
        let mut produced = 0u64;
        let mut word = 0u64;
        let mut have = 0;
        while produced < start_in_block {
            if have == 0 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                word = x;
                have = 8;
            }
            word >>= 8;
            have -= 1;
            produced += 1;
        }
        while i < buf.len() && produced < BLOCK {
            if have == 0 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                word = x;
                have = 8;
            }
            buf[i] = word as u8;
            word >>= 8;
            have -= 1;
            produced += 1;
            i += 1;
            pos += 1;
        }
    }
}

pub fn content_sha256(name: &str, version: u32, size: u64) -> String {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut off = 0;
    while off < size {
        let n = ((size - off) as usize).min(buf.len());
        fill(name, version, off, &mut buf[..n]);
        h.update(&buf[..n]);
        off += n as u64;
    }
    hex::encode(h.finalize())
}

#[derive(Default)]
pub struct FileStats {
    pub requests: AtomicUsize,
    pub active: AtomicUsize,
    pub max_active: AtomicUsize,
    pub ranged_requests: AtomicUsize,
    pub rejected_429: AtomicUsize,
    pub drops: AtomicUsize,
    /// Body bytes actually sent (all responses).
    pub bytes_sent: AtomicUsize,
}

#[derive(Default)]
struct Inner {
    versions: Mutex<HashMap<String, u32>>,
    stats: Mutex<HashMap<String, Arc<FileStats>>>,
    request_times: Mutex<HashMap<String, Vec<Instant>>>,
}

#[derive(Clone, Default)]
pub struct Stand {
    inner: Arc<Inner>,
}

#[derive(Deserialize)]
struct Q {
    size: u64,
    #[serde(default = "one")]
    range: u8,
    #[serde(default)]
    rate: u64,
    #[serde(default)]
    fail_at: u64,
    #[serde(default = "one_u")]
    fail_count: usize,
    #[serde(default)]
    e429: usize,
    #[serde(default)]
    e429_after: usize,
    #[serde(default)]
    ra: u64,
    #[serde(default)]
    html: u8,
}
fn one() -> u8 {
    1
}
fn one_u() -> usize {
    1
}

impl Stand {
    pub fn version(&self, name: &str) -> u32 {
        *self.inner.versions.lock().unwrap().get(name).unwrap_or(&1)
    }
    pub fn bump_version(&self, name: &str) {
        *self
            .inner
            .versions
            .lock()
            .unwrap()
            .entry(name.to_string())
            .or_insert(1) += 1;
    }
    pub fn stats(&self, name: &str) -> Arc<FileStats> {
        self.inner
            .stats
            .lock()
            .unwrap()
            .entry(name.to_string())
            .or_default()
            .clone()
    }
    /// Times at which requests for `name` arrived.
    pub fn request_times(&self, name: &str) -> Vec<Instant> {
        self.inner
            .request_times
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn serve(self, addr: SocketAddr) -> std::io::Result<SocketAddr> {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        let local = listener.local_addr()?;
        let app = Router::new().route("/f/{name}", get(file)).with_state(self);
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(local)
    }
}

fn parse_range(h: &HeaderMap, size: u64) -> Option<(u64, u64)> {
    let v = h
        .get(header::RANGE)?
        .to_str()
        .ok()?
        .strip_prefix("bytes=")?;
    if v.contains(',') {
        return None;
    }
    let (a, b) = v.split_once('-')?;
    let start: u64 = a.parse().ok()?;
    let end: u64 = if b.is_empty() {
        size.saturating_sub(1)
    } else {
        b.parse::<u64>().ok()?.min(size.saturating_sub(1))
    };
    Some((start, end))
}

struct ActiveGuard(Arc<FileStats>);
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn file(
    State(st): State<Stand>,
    Path(name): Path<String>,
    Query(q): Query<Q>,
    headers: HeaderMap,
) -> Response {
    let stats = st.stats(&name);
    let n = stats.requests.fetch_add(1, Ordering::SeqCst);
    st.inner
        .request_times
        .lock()
        .unwrap()
        .entry(name.clone())
        .or_default()
        .push(Instant::now());
    if n >= q.e429_after && n < q.e429_after + q.e429 {
        stats.rejected_429.fetch_add(1, Ordering::SeqCst);
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, q.ra.to_string())],
            "slow down",
        )
            .into_response();
    }
    if q.html == 1 {
        return (
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            "<html><body>page</body></html>",
        )
            .into_response();
    }
    let version = st.version(&name);
    // ETag must be ASCII: derive it from the name instead of embedding it.
    let etag = format!("\"{:016x}-v{version}\"", block_seed(&name, 0, 0));
    let size = q.size;
    let mut status = StatusCode::OK;
    let (mut start, mut end) = (0u64, size.saturating_sub(1));
    let if_range_ok = headers
        .get(header::IF_RANGE)
        .map(|v| v.to_str().ok() == Some(etag.as_str()))
        .unwrap_or(true);
    if q.range == 1
        && if_range_ok
        && let Some((a, b)) = parse_range(&headers, size)
    {
        if a >= size {
            let mut r = Response::new(Body::empty());
            *r.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            r.headers_mut().insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{size}")).unwrap(),
            );
            return r;
        }
        status = StatusCode::PARTIAL_CONTENT;
        start = a;
        end = b;
        stats.ranged_requests.fetch_add(1, Ordering::SeqCst);
    }
    let len = if size == 0 { 0 } else { end - start + 1 };
    let active = stats.active.fetch_add(1, Ordering::SeqCst) + 1;
    stats.max_active.fetch_max(active, Ordering::SeqCst);
    let guard = ActiveGuard(stats.clone());
    let drop_now = q.fail_at > 0 && stats.drops.load(Ordering::SeqCst) < q.fail_count;
    let fail_at = if drop_now { Some(q.fail_at) } else { None };
    let rate = q.rate;
    let began = Instant::now();
    let stream = futures_util::stream::unfold((start, 0u64, guard), move |(pos, sent, guard)| {
        let name = name.clone();
        async move {
            if sent >= len {
                return None;
            }
            if let Some(f) = fail_at
                && sent >= f
            {
                guard.0.drops.fetch_add(1, Ordering::SeqCst);
                return Some((
                    Err(std::io::Error::other("injected drop")),
                    (pos, len, guard),
                ));
            }
            let mut n = (len - sent).min(64 * 1024);
            if let Some(f) = fail_at {
                n = n.min(f - sent).max(1);
            }
            if rate > 0 {
                let should = Duration::from_secs_f64((sent + n) as f64 / rate as f64);
                let el = began.elapsed();
                if should > el {
                    tokio::time::sleep(should - el).await;
                }
            }
            let mut buf = vec![0u8; n as usize];
            fill(&name, version, pos, &mut buf);
            guard.0.bytes_sent.fetch_add(n as usize, Ordering::SeqCst);
            Some((
                Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)),
                (pos + n, sent + n, guard),
            ))
        }
    });
    let mut r = Response::new(Body::from_stream(stream));
    *r.status_mut() = status;
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&len.to_string()).unwrap(),
    );
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    h.insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    h.insert(
        header::LAST_MODIFIED,
        HeaderValue::from_static("Mon, 21 Dec 2026 10:00:00 GMT"),
    );
    if q.range == 1 {
        h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    }
    if status == StatusCode::PARTIAL_CONTENT {
        h.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")).unwrap(),
        );
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_is_offset_consistent() {
        let mut whole = vec![0u8; 20000];
        fill("a", 1, 0, &mut whole);
        for off in [0usize, 1, 7, 4095, 4096, 4097, 12345] {
            let mut part = vec![0u8; 3000];
            fill("a", 1, off as u64, &mut part);
            assert_eq!(&part[..], &whole[off..off + 3000], "offset {off}");
        }
        let mut other = vec![0u8; 100];
        fill("a", 2, 0, &mut other);
        assert_ne!(&other[..], &whole[..100]);
    }
}
