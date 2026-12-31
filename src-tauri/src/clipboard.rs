//! Clipboard URL extraction and the background clipboard monitor thread.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use regex::Regex;

use crate::manager::DownloadManager;

/// Poll interval of the background clipboard monitor.
pub const CLIPBOARD_POLL_MS: u64 = 700;
/// Texts larger than this are ignored by the monitor.
const MAX_CLIPBOARD_TEXT_BYTES: usize = 200_000;
/// Maximum number of URLs taken from one clipboard payload.
const MAX_URLS_PER_TEXT: usize = 50;

/// Extract http(s) URLs from arbitrary text, trimming trailing punctuation and
/// removing duplicates while preserving order.
pub fn extract_urls(text: &str) -> Vec<String> {
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    let re = URL_RE.get_or_init(|| {
        Regex::new(r#"https?://[^\s<>"'`]+"#).expect("valid clipboard url regex")
    });
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for m in re.find_iter(text) {
        let mut candidate = m.as_str().to_string();
        loop {
            let Some(last) = candidate.chars().last() else {
                break;
            };
            let should_trim = match last {
                '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '`' | '>' | '<' => true,
                ')' => candidate.matches('(').count() < candidate.matches(')').count(),
                ']' => candidate.matches('[').count() < candidate.matches(']').count(),
                '}' => candidate.matches('{').count() < candidate.matches('}').count(),
                _ => false,
            };
            if should_trim {
                candidate.pop();
            } else {
                break;
            }
        }
        if candidate.len() < 8 || candidate.len() > 8192 {
            continue;
        }
        // Validate as an absolute http(s) URL with a host.
        match url::Url::parse(&candidate) {
            Ok(parsed) if matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some() => {}
            _ => continue,
        }
        if seen.insert(candidate.clone()) {
            out.push(candidate);
            if out.len() >= MAX_URLS_PER_TEXT {
                break;
            }
        }
    }
    out
}

/// Read plain text from the system clipboard (blocking; call off the async runtime).
pub fn read_clipboard_text() -> Option<String> {
    let mut clipboard = arboard::Clipboard::new().ok()?;
    clipboard.get_text().ok()
}

/// Spawn the dedicated clipboard monitor thread. It never blocks the Tokio
/// runtime; it simply polls the clipboard and calls into the manager.
pub fn spawn_monitor(manager: Arc<DownloadManager>) {
    let _ = std::thread::Builder::new()
        .name("goliath-clipboard".to_string())
        .spawn(move || {
            let mut clipboard: Option<arboard::Clipboard> = None;
            let mut last_text: Option<String> = None;
            loop {
                std::thread::sleep(Duration::from_millis(CLIPBOARD_POLL_MS));
                if manager.is_stopped() {
                    break;
                }
                let settings = manager.settings_snapshot();
                if !settings.clipboard_monitor_enabled {
                    continue;
                }
                if clipboard.is_none() {
                    clipboard = arboard::Clipboard::new().ok();
                }
                let Some(cb) = clipboard.as_mut() else {
                    continue;
                };
                let text = match cb.get_text() {
                    Ok(t) => t,
                    Err(_) => continue,
                };
                if last_text.as_deref() == Some(text.as_str()) {
                    continue;
                }
                last_text = Some(text.clone());
                if text.len() > MAX_CLIPBOARD_TEXT_BYTES {
                    continue;
                }
                if extract_urls(&text).is_empty() {
                    continue;
                }
                manager.process_clipboard_text(&text);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_urls_and_trims_punctuation() {
        let text = "Check https://example.com/file.zip. Also (http://example.org/a?b=1&c=2), and https://x.test/path).";
        let urls = extract_urls(text);
        assert_eq!(
            urls,
            vec![
                "https://example.com/file.zip".to_string(),
                "http://example.org/a?b=1&c=2".to_string(),
                "https://x.test/path".to_string(),
            ]
        );
    }

    #[test]
    fn keeps_balanced_parentheses_in_urls() {
        let urls = extract_urls("see https://en.wikipedia.org/wiki/File_(example).png now");
        assert_eq!(
            urls,
            vec!["https://en.wikipedia.org/wiki/File_(example).png".to_string()]
        );
        let urls2 = extract_urls("(https://example.com/File_(x))");
        assert_eq!(urls2, vec!["https://example.com/File_(x)".to_string()]);
    }

    #[test]
    fn deduplicates_and_ignores_non_http() {
        let text = "https://a.test/x https://a.test/x ftp://a.test/y javascript:alert(1) http:// https://b.test";
        let urls = extract_urls(text);
        assert_eq!(
            urls,
            vec!["https://a.test/x".to_string(), "https://b.test".to_string()]
        );
    }

    #[test]
    fn handles_empty_and_plain_text() {
        assert!(extract_urls("").is_empty());
        assert!(extract_urls("no links here at all").is_empty());
    }
}
