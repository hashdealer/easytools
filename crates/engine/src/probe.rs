//! Probe a direct HTTP(S) file: real Range support (206 + exact Content-Range),
//! size, validators (ETag / Last-Modified), name and type.

use std::time::Duration;

use reqwest::{StatusCode, header};
use url::Url;

use crate::names;

#[derive(Debug, Clone)]
pub struct Probe {
    pub final_url: Url,
    pub range_supported: bool,
    pub size: Option<u64>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
    pub file_name: Option<String>,
}

#[derive(Debug, Clone)]
pub enum HttpFailure {
    RateLimited(Option<Duration>),
    Forbidden(u16),
    NotFound(u16),
    /// 5xx and other temporary statuses.
    Server(u16),
    /// Connection failed, timeout, reset.
    Network(String),
    /// Blocked by the address guard or redirect policy.
    Blocked(String),
    /// Unusable response (e.g. other 4xx).
    Unsupported(u16),
}

pub fn retry_after(h: &header::HeaderMap) -> Option<Duration> {
    let v = h.get(header::RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(secs) = v.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let at = httpdate::parse_http_date(v).ok()?;
    Some(
        at.duration_since(std::time::SystemTime::now())
            .unwrap_or(Duration::ZERO),
    )
}

pub fn classify_status(status: StatusCode, h: &header::HeaderMap) -> HttpFailure {
    match status.as_u16() {
        429 => HttpFailure::RateLimited(retry_after(h)),
        503 if h.contains_key(header::RETRY_AFTER) => HttpFailure::RateLimited(retry_after(h)),
        401 | 403 => HttpFailure::Forbidden(status.as_u16()),
        404 | 410 => HttpFailure::NotFound(status.as_u16()),
        408 | 500..=599 => HttpFailure::Server(status.as_u16()),
        s => HttpFailure::Unsupported(s),
    }
}

pub fn classify_reqwest(e: &reqwest::Error) -> HttpFailure {
    let text = format!("{e:?}");
    if text.contains("blocked address") || text.contains("redirect blocked") {
        HttpFailure::Blocked(if text.contains("redirect") {
            "redirect".into()
        } else {
            "address".into()
        })
    } else if e.is_redirect() {
        HttpFailure::Blocked("redirect".into())
    } else {
        HttpFailure::Network(if e.is_timeout() {
            "timeout".into()
        } else if e.is_connect() {
            "connect".into()
        } else {
            "transfer".into()
        })
    }
}

/// "bytes 0-0/12345" → (0, 0, Some(12345))
pub fn parse_content_range(v: &str) -> Option<(u64, u64, Option<u64>)> {
    let v = v.trim().strip_prefix("bytes ")?;
    let (range, total) = v.split_once('/')?;
    let (a, b) = range.split_once('-')?;
    let total = if total == "*" {
        None
    } else {
        Some(total.parse().ok()?)
    };
    Some((a.parse().ok()?, b.parse().ok()?, total))
}

pub async fn probe(client: &reqwest::Client, url: &Url) -> Result<Probe, HttpFailure> {
    let resp = client
        .get(url.clone())
        .header(header::RANGE, "bytes=0-0")
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(|e| classify_reqwest(&e))?;
    let status = resp.status();
    let h = resp.headers().clone();
    let final_url = resp.url().clone();
    drop(resp); // do not read the body
    let text = |k: header::HeaderName| h.get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
    let (range_supported, size) = match status {
        StatusCode::PARTIAL_CONTENT => match text(header::CONTENT_RANGE)
            .as_deref()
            .and_then(parse_content_range)
        {
            Some((0, 0, Some(total))) => (true, Some(total)),
            // 206 with an unexpected range: do not trust the server with parallel ranges.
            _ => (false, None),
        },
        StatusCode::OK => (
            false,
            text(header::CONTENT_LENGTH).and_then(|v| v.parse().ok()),
        ),
        StatusCode::RANGE_NOT_SATISFIABLE => (false, Some(0)),
        s => return Err(classify_status(s, &h)),
    };
    let etag = text(header::ETAG);
    let file_name = text(header::CONTENT_DISPOSITION)
        .as_deref()
        .and_then(names::from_content_disposition)
        .or_else(|| names::from_url(&final_url))
        .or_else(|| names::from_url(url));
    Ok(Probe {
        final_url,
        range_supported,
        size,
        etag,
        last_modified: text(header::LAST_MODIFIED),
        content_type: text(header::CONTENT_TYPE).map(|c| {
            c.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        }),
        file_name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_range() {
        assert_eq!(
            parse_content_range("bytes 0-0/123"),
            Some((0, 0, Some(123)))
        );
        assert_eq!(parse_content_range("bytes 5-9/*"), Some((5, 9, None)));
        assert_eq!(parse_content_range("items 0-0/1"), None);
    }

    #[test]
    fn retry_after_forms() {
        let mut h = header::HeaderMap::new();
        h.insert(header::RETRY_AFTER, "7".parse().unwrap());
        assert_eq!(retry_after(&h), Some(Duration::from_secs(7)));
        h.insert(
            header::RETRY_AFTER,
            "Wed, 21 Oct 2015 07:28:00 GMT".parse().unwrap(),
        );
        assert_eq!(retry_after(&h), Some(Duration::ZERO));
        let f = classify_status(StatusCode::TOO_MANY_REQUESTS, &h);
        assert!(matches!(f, HttpFailure::RateLimited(Some(_))));
        assert!(matches!(
            classify_status(StatusCode::FORBIDDEN, &h),
            HttpFailure::Forbidden(403)
        ));
    }
}
