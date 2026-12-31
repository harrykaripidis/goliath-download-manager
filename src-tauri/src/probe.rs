//! HTTP probing: discovers metadata, range support and validators.

use std::time::Duration;

use reqwest::header::{
    ACCEPT_ENCODING, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, COOKIE, ETAG,
    LAST_MODIFIED, RANGE, REFERER, USER_AGENT,
};
use reqwest::redirect::Policy;
use reqwest::Client;

use crate::filename::{
    guess_filename_from_mime, parse_content_disposition, parse_content_length, parse_content_range,
    sanitize_filename, url_basename,
};
use crate::models::DEFAULT_USER_AGENT;

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_REDIRECTS: usize = 10;
pub const STREAM_STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Headers stored per download and sent with probe/segment requests.
#[derive(Debug, Clone, Default)]
pub struct RequestHeaders {
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    pub cookie: Option<String>,
}

impl RequestHeaders {
    pub fn user_agent_or_default(&self) -> &str {
        match self.user_agent.as_deref() {
            Some(ua) if !ua.trim().is_empty() => ua,
            _ => DEFAULT_USER_AGENT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeError {
    pub code: String,
    pub message: String,
}

impl ProbeError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        ProbeError {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProbeResult {
    pub final_url: String,
    pub status: u16,
    pub supports_ranges: bool,
    pub total_size: u64,
    pub mime_type: Option<String>,
    pub content_disposition: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// Classification of the probe response (pure; unit-testable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeClassification {
    pub supports_ranges: bool,
    pub total_size: u64,
}

/// Map an HTTP status to a download `errorCode` for probe/first-contact failures.
pub fn error_code_for_status(status: u16) -> &'static str {
    match status {
        403 => "http_403",
        404 => "http_404",
        500..=599 => "http_5xx",
        _ => "probe_failed",
    }
}

/// Map an HTTP status to a download `errorCode` for mid-download failures.
pub fn error_code_for_stream_status(status: u16) -> &'static str {
    match status {
        403 => "http_403",
        404 => "http_404",
        500..=599 => "http_5xx",
        _ => "server_changed",
    }
}

pub fn http_status_message(status: u16) -> String {
    match reqwest::StatusCode::from_u16(status).ok().and_then(|s| s.canonical_reason()) {
        Some(reason) => format!("Server responded with HTTP {status} {reason}"),
        None => format!("Server responded with HTTP {status}"),
    }
}

/// Interpret the status line and relevant headers of a probe response.
pub fn classify_probe_response(
    status: u16,
    content_range: Option<&str>,
    content_length: Option<u64>,
) -> Result<ProbeClassification, ProbeError> {
    if status == 206 {
        if let Some(cr) = content_range.and_then(parse_content_range) {
            if let Some(total) = cr.total {
                if cr.start == Some(0) && total > 0 {
                    return Ok(ProbeClassification {
                        supports_ranges: true,
                        total_size: total,
                    });
                }
                if cr.start == Some(0) && total == 0 {
                    return Ok(ProbeClassification {
                        supports_ranges: false,
                        total_size: 0,
                    });
                }
            }
        }
        // Partial response without a usable total: fall back to single-stream.
        return Ok(ProbeClassification {
            supports_ranges: false,
            total_size: 0,
        });
    }
    if (200..=299).contains(&status) {
        return Ok(ProbeClassification {
            supports_ranges: false,
            total_size: content_length.unwrap_or(0),
        });
    }
    if status == 416 {
        if let Some(cr) = content_range.and_then(parse_content_range) {
            if cr.total == Some(0) {
                // Empty resource: `Range: bytes=0-0` is unsatisfiable.
                return Ok(ProbeClassification {
                    supports_ranges: false,
                    total_size: 0,
                });
            }
        }
        return Err(ProbeError::new(
            "probe_failed",
            "Server rejected the range request (HTTP 416)",
        ));
    }
    Err(ProbeError::new(
        error_code_for_status(status),
        http_status_message(status),
    ))
}

/// Build the shared HTTP client used for probes and downloads.
pub fn build_http_client() -> Result<Client, String> {
    Client::builder()
        .redirect(Policy::limited(MAX_REDIRECTS))
        .connect_timeout(CONNECT_TIMEOUT)
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .map_err(|e| format!("Failed to initialize HTTP client: {e}"))
}

/// Probe a URL with `GET` + `Range: bytes=0-0` and `Accept-Encoding: identity`.
pub async fn probe(
    client: &Client,
    url: &str,
    headers: &RequestHeaders,
) -> Result<ProbeResult, ProbeError> {
    let mut req = client
        .get(url)
        .header(RANGE, "bytes=0-0")
        .header(ACCEPT_ENCODING, "identity")
        .header(USER_AGENT, headers.user_agent_or_default())
        .timeout(PROBE_TIMEOUT);
    if let Some(referer) = headers.referer.as_deref().filter(|r| !r.trim().is_empty()) {
        req = req.header(REFERER, referer);
    }
    if let Some(cookie) = headers.cookie.as_deref().filter(|c| !c.trim().is_empty()) {
        req = req.header(COOKIE, cookie);
    }

    let resp = req.send().await.map_err(|e| {
        let timed_out = e.is_timeout();
        let detail = e.without_url();
        ProbeError::new(
            if timed_out { "timeout" } else { "network" },
            if timed_out {
                format!("The server took too long to respond: {detail}")
            } else {
                format!("Could not reach the server: {detail}")
            },
        )
    })?;

    let status = resp.status().as_u16();
    let final_url = resp.url().to_string();
    let header_value = |name: reqwest::header::HeaderName| -> Option<String> {
        resp.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let content_range = header_value(CONTENT_RANGE);
    let content_length = header_value(CONTENT_LENGTH).and_then(|v| parse_content_length(&v));
    let mime_type = header_value(CONTENT_TYPE);
    let content_disposition = header_value(CONTENT_DISPOSITION);
    let etag = header_value(ETAG);
    let last_modified = header_value(LAST_MODIFIED);
    // Never read or buffer the body of the probe response.
    drop(resp);

    let class = classify_probe_response(status, content_range.as_deref(), content_length)?;
    Ok(ProbeResult {
        final_url,
        status,
        supports_ranges: class.supports_ranges,
        total_size: class.total_size,
        mime_type,
        content_disposition,
        etag,
        last_modified,
    })
}

/// Choose the download filename using SPEC priority:
/// custom locked name > Content-Disposition > URL basename > MIME guess > `download.bin`.
pub fn choose_filename(
    custom: Option<&str>,
    content_disposition: Option<&str>,
    url: &str,
    mime: Option<&str>,
) -> String {
    if let Some(custom) = custom {
        return sanitize_filename(custom);
    }
    if let Some(cd) = content_disposition {
        if let Some(name) = parse_content_disposition(cd) {
            if !name.trim().is_empty() {
                return sanitize_filename(&name);
            }
        }
    }
    if let Some(base) = url_basename(url) {
        let cleaned = sanitize_filename(&base);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    if let Some(mime) = mime {
        if let Some(guessed) = guess_filename_from_mime(mime) {
            return sanitize_filename(&guessed);
        }
    }
    "download.bin".to_string()
}

/// Helper used by the engine to attach stored headers to a range request.
pub fn apply_headers(
    mut req: reqwest::RequestBuilder,
    headers: &RequestHeaders,
) -> reqwest::RequestBuilder {
    req = req.header(USER_AGENT, headers.user_agent_or_default());
    if let Some(referer) = headers.referer.as_deref().filter(|r| !r.trim().is_empty()) {
        req = req.header(REFERER, referer);
    }
    if let Some(cookie) = headers.cookie.as_deref().filter(|c| !c.trim().is_empty()) {
        req = req.header(COOKIE, cookie);
    }
    req
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_range_response() {
        let c = classify_probe_response(206, Some("bytes 0-0/12345"), Some(1)).unwrap();
        assert!(c.supports_ranges);
        assert_eq!(c.total_size, 12345);
    }

    #[test]
    fn classifies_plain_200_response() {
        let c = classify_probe_response(200, None, Some(999)).unwrap();
        assert!(!c.supports_ranges);
        assert_eq!(c.total_size, 999);
        let c2 = classify_probe_response(200, None, None).unwrap();
        assert!(!c2.supports_ranges);
        assert_eq!(c2.total_size, 0);
    }

    #[test]
    fn classifies_206_without_total_as_single_stream() {
        let c = classify_probe_response(206, Some("bytes 0-0/*"), None).unwrap();
        assert!(!c.supports_ranges);
        let c2 = classify_probe_response(206, None, Some(1)).unwrap();
        assert!(!c2.supports_ranges);
        let c3 = classify_probe_response(206, Some("bytes 5-5/100"), None).unwrap();
        assert!(!c3.supports_ranges);
    }

    #[test]
    fn classifies_empty_file() {
        let c = classify_probe_response(206, Some("bytes 0-0/0"), None).unwrap();
        assert!(!c.supports_ranges);
        assert_eq!(c.total_size, 0);
        let c2 = classify_probe_response(416, Some("bytes */0"), None).unwrap();
        assert_eq!(c2.total_size, 0);
        let err = classify_probe_response(416, Some("bytes */100"), None).unwrap_err();
        assert_eq!(err.code, "probe_failed");
    }

    #[test]
    fn maps_error_statuses() {
        assert_eq!(classify_probe_response(403, None, None).unwrap_err().code, "http_403");
        assert_eq!(classify_probe_response(404, None, None).unwrap_err().code, "http_404");
        assert_eq!(classify_probe_response(500, None, None).unwrap_err().code, "http_5xx");
        assert_eq!(classify_probe_response(503, None, None).unwrap_err().code, "http_5xx");
        assert_eq!(classify_probe_response(401, None, None).unwrap_err().code, "probe_failed");
        assert_eq!(classify_probe_response(418, None, None).unwrap_err().code, "probe_failed");
        assert_eq!(error_code_for_stream_status(416), "server_changed");
        assert_eq!(error_code_for_stream_status(403), "http_403");
        assert_eq!(error_code_for_stream_status(502), "http_5xx");
    }

    #[test]
    fn filename_priority() {
        // Custom wins over everything.
        assert_eq!(
            choose_filename(Some("My File.zip"), Some("attachment; filename=\"cd.bin\""), "https://x.test/url.bin", Some("application/pdf")),
            "My File.zip"
        );
        // Content-Disposition wins over URL and MIME.
        assert_eq!(
            choose_filename(None, Some("attachment; filename*=UTF-8''%CF%80%CE%B1%CF%81%CE%AC%CE%B4%CE%B5%CE%B9%CE%B3%CE%BC%CE%B1.pdf"), "https://x.test/ignored.zip", Some("application/zip")),
            "παράδειγμα.pdf"
        );
        // URL basename wins over MIME.
        assert_eq!(
            choose_filename(None, None, "https://x.test/files/video.mp4?token=1", Some("application/pdf")),
            "video.mp4"
        );
        // MIME guess when URL has no basename.
        assert_eq!(
            choose_filename(None, None, "https://x.test/", Some("application/pdf")),
            "download.pdf"
        );
        // Final fallback.
        assert_eq!(choose_filename(None, None, "https://x.test/", None), "download.bin");
        // Content-Disposition with illegal characters is sanitized.
        assert_eq!(
            choose_filename(None, Some("attachment; filename=\"a:b*c?.txt\""), "https://x.test/x", None),
            "a_b_c_.txt"
        );
    }
}
