//! Filename sanitization, collision-free naming and HTTP header parsing helpers.

use percent_encoding::percent_decode_str;

pub const MAX_FILENAME_CHARS: usize = 180;
const MAX_EXT_CHARS: usize = 24;
const MAX_FOLDER_CHARS: usize = 60;

/// Split `name` into `(stem, extension)` where the extension includes the dot.
/// Dotfiles such as `.bashrc` and names with no extension yield an empty extension.
pub fn split_name_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

fn is_reserved_device_name(stem: &str) -> bool {
    let upper = stem.trim().to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = upper.as_bytes();
    if bytes.len() == 4 {
        let prefix = &upper[..3];
        let digit = bytes[3];
        if (prefix == "COM" || prefix == "LPT") && (b'1'..=b'9').contains(&digit) {
            return true;
        }
    }
    false
}

/// Make an arbitrary string safe to use as a single file name on Windows,
/// macOS and Linux. Never returns an empty string.
pub fn sanitize_filename(input: &str) -> String {
    // Defensively drop any directory components.
    let last = input
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(input);

    let mut out = String::with_capacity(last.len());
    for ch in last.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push('_');
        } else {
            out.push(ch);
        }
    }

    let mut cleaned = out.trim().to_string();
    while cleaned.ends_with('.') || cleaned.ends_with(' ') {
        cleaned.pop();
    }
    cleaned = cleaned.trim_start().to_string();

    if cleaned.is_empty() {
        return "download.bin".to_string();
    }

    // Enforce the length cap while preserving the extension.
    if cleaned.chars().count() > MAX_FILENAME_CHARS {
        let (mut stem, mut ext) = split_name_ext(&cleaned);
        if ext.chars().count() > MAX_EXT_CHARS {
            stem = &cleaned;
            ext = "";
        }
        let ext_len = ext.chars().count();
        let budget = MAX_FILENAME_CHARS.saturating_sub(ext_len);
        let mut truncated: String = stem.chars().take(budget).collect();
        while truncated.ends_with('.') || truncated.ends_with(' ') {
            truncated.pop();
        }
        cleaned = format!("{truncated}{ext}");
        if cleaned.is_empty() {
            return "download.bin".to_string();
        }
    }

    // Reserved DOS device names (checked on the stem, i.e. before the first dot).
    let stem_for_check = cleaned.split('.').next().unwrap_or(&cleaned);
    if is_reserved_device_name(stem_for_check) {
        cleaned = format!("_{cleaned}");
    }
    cleaned
}

/// Sanitize a category folder name so it is always a single relative path
/// component. Returns an empty string when nothing usable remains.
pub fn sanitize_folder_component(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let mut cleaned = out.trim().to_string();
    while cleaned.ends_with('.') || cleaned.ends_with(' ') {
        cleaned.pop();
    }
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." || cleaned.chars().all(|c| c == '_')
    {
        return String::new();
    }
    if cleaned.chars().count() > MAX_FOLDER_CHARS {
        cleaned = cleaned.chars().take(MAX_FOLDER_CHARS).collect();
        while cleaned.ends_with('.') || cleaned.ends_with(' ') {
            cleaned.pop();
        }
    }
    if cleaned.is_empty() {
        return String::new();
    }
    if is_reserved_device_name(&cleaned) {
        cleaned = format!("_{cleaned}");
    }
    cleaned
}

/// Append ` (n)` before the extension until `is_taken` returns false.
pub fn unique_filename<F: Fn(&str) -> bool>(filename: &str, is_taken: F) -> String {
    if !is_taken(filename) {
        return filename.to_string();
    }
    let (stem, ext) = split_name_ext(filename);
    for n in 1u64.. {
        let candidate = format!("{stem} ({n}){ext}");
        if !is_taken(&candidate) {
            return candidate;
        }
        if n > 1_000_000 {
            break;
        }
    }
    format!("{stem} ({}){ext}", uuid::Uuid::new_v4())
}

/// Extract the decoded last path segment of a URL, if any.
pub fn url_basename(url_str: &str) -> Option<String> {
    let parsed = url::Url::parse(url_str).ok()?;
    let segment = parsed.path_segments()?.filter(|s| !s.is_empty()).next_back()?;
    let decoded = percent_decode_str(segment).decode_utf8_lossy().into_owned();
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Derive a sanitized filename from a URL (used before the probe runs).
pub fn filename_from_url(url_str: &str) -> String {
    match url_basename(url_str) {
        Some(name) => sanitize_filename(&name),
        None => "download.bin".to_string(),
    }
}

fn is_uuid_like(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    const LENGTHS: [usize; 5] = [8, 4, 4, 4, 12];
    groups.len() == LENGTHS.len()
        && groups
            .iter()
            .zip(LENGTHS)
            .all(|(group, len)| group.len() == len && group.chars().all(|c| c.is_ascii_hexdigit()))
}

fn is_unconfirmed_temp_name(lower: &str) -> bool {
    let Some(rest) = lower.strip_prefix("unconfirmed ") else {
        return false;
    };
    let rest = rest.strip_suffix(".crdownload").unwrap_or(rest);
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// True for browser-supplied names that come from a redirect/URL placeholder
/// or an in-progress temp file rather than from Content-Disposition.
///
/// Chrome can initially name a download after the final URL path (for example
/// GitHub release assets: `release-assets.githubusercontent.com/.../<uuid>`)
/// before applying the response headers. Treating that as a locked filename
/// would hide the real filename, so the pending-download path drops it and
/// lets the probe resolve the name from Content-Disposition.
pub fn is_untrusted_browser_filename(name: &str, url: &str) -> bool {
    let cleaned = sanitize_filename(name);
    let lower = cleaned.to_ascii_lowercase();
    if lower.ends_with(".crdownload") || is_unconfirmed_temp_name(&lower) {
        return true;
    }
    if split_name_ext(&cleaned).1.is_empty() && is_uuid_like(&cleaned) {
        return true;
    }
    if let Some(base) = url_basename(url) {
        let base = sanitize_filename(&base);
        if split_name_ext(&base).1.is_empty() && base.eq_ignore_ascii_case(&cleaned) {
            return true;
        }
    }
    false
}

/// Guess `download.<ext>` from a MIME type when the URL has no usable basename.
pub fn guess_filename_from_mime(mime: &str) -> Option<String> {
    let base = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let ext = match base.as_str() {
        "text/html" | "application/xhtml+xml" => ".html",
        "text/plain" => ".txt",
        "text/csv" => ".csv",
        "application/json" => ".json",
        "application/xml" | "text/xml" => ".xml",
        "application/pdf" => ".pdf",
        "application/zip" | "application/x-zip-compressed" => ".zip",
        "application/x-7z-compressed" => ".7z",
        "application/x-rar-compressed" | "application/vnd.rar" => ".rar",
        "application/x-tar" => ".tar",
        "application/gzip" | "application/x-gzip" => ".gz",
        "application/x-bzip2" => ".bz2",
        "application/x-xz" => ".xz",
        "application/zstd" => ".zst",
        "application/x-msdownload"
        | "application/x-msdos-program"
        | "application/vnd.microsoft.portable-executable" => ".exe",
        "application/x-msi" | "application/x-ms-installer" => ".msi",
        "application/vnd.android.package-archive" => ".apk",
        "application/java-archive" => ".jar",
        "application/x-debian-package" => ".deb",
        "application/x-rpm" => ".rpm",
        "application/x-apple-diskimage" => ".dmg",
        "application/msword" => ".doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => ".docx",
        "application/vnd.ms-excel" => ".xls",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => ".xlsx",
        "application/vnd.ms-powerpoint" => ".ppt",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => ".pptx",
        "image/jpeg" => ".jpg",
        "image/png" => ".png",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        "image/bmp" => ".bmp",
        "image/svg+xml" => ".svg",
        "image/tiff" => ".tiff",
        "image/x-icon" | "image/vnd.microsoft.icon" => ".ico",
        "image/heic" => ".heic",
        "image/avif" => ".avif",
        "video/mp4" => ".mp4",
        "video/webm" => ".webm",
        "video/x-matroska" => ".mkv",
        "video/quicktime" => ".mov",
        "video/x-msvideo" => ".avi",
        "video/mpeg" => ".mpeg",
        "video/x-ms-wmv" => ".wmv",
        "audio/mpeg" => ".mp3",
        "audio/wav" | "audio/x-wav" => ".wav",
        "audio/flac" | "audio/x-flac" => ".flac",
        "audio/ogg" => ".ogg",
        "audio/mp4" | "audio/x-m4a" => ".m4a",
        "audio/aac" => ".aac",
        "audio/opus" => ".opus",
        _ => return None,
    };
    Some(format!("download{ext}"))
}

/// Decode an RFC 5987 extended parameter value (`charset'lang'value`).
fn decode_ext_value(raw: &str) -> String {
    let raw = unquote(raw);
    let mut parts = raw.splitn(3, '\'');
    let charset = parts.next().unwrap_or("utf-8").trim().to_ascii_lowercase();
    let _lang = parts.next();
    let encoded = match parts.next() {
        Some(v) => v,
        None => raw.as_str(),
    };
    let bytes: Vec<u8> = percent_decode_str(encoded).collect();
    if charset == "iso-8859-1" || charset == "latin1" || charset == "latin-1" {
        bytes.into_iter().map(char::from).collect()
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

fn unquote(value: &str) -> String {
    let v = value.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        let inner = &v[1..v.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        v.to_string()
    }
}

/// Split `;`-separated header parameters while respecting quoted strings.
fn split_header_params(value: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            current.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
            continue;
        }
        if ch == ';' && !in_quotes {
            parts.push(std::mem::take(&mut current));
            continue;
        }
        current.push(ch);
    }
    parts.push(current);
    parts
}

/// Parse a `Content-Disposition` header value and return the preferred filename.
/// `filename*=` (UTF-8 / RFC 5987) wins over plain `filename=`.
pub fn parse_content_disposition(value: &str) -> Option<String> {
    let params = split_header_params(value);
    let mut plain: Option<String> = None;
    let mut extended: Option<String> = None;

    for param in params.iter().skip(1) {
        let Some((name, raw_val)) = param.split_once('=') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let raw_val = raw_val.trim();
        match name.as_str() {
            "filename*" => {
                if extended.is_none() {
                    let decoded = decode_ext_value(raw_val);
                    if !decoded.trim().is_empty() {
                        extended = Some(decoded);
                    }
                }
            }
            "filename" => {
                if plain.is_none() {
                    let decoded = unquote(raw_val);
                    if !decoded.trim().is_empty() {
                        plain = Some(decoded);
                    }
                }
            }
            _ => {}
        }
    }

    extended.or(plain)
}

/// Parsed `Content-Range` header: `bytes <start>-<end>/<total|*>` or `bytes */<total>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentRange {
    pub start: Option<u64>,
    pub end: Option<u64>,
    pub total: Option<u64>,
}

pub fn parse_content_range(value: &str) -> Option<ContentRange> {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    let rest = if lower.starts_with("bytes") {
        trimmed[5..].trim()
    } else {
        return None;
    };
    let (range_part, total_part) = rest.split_once('/')?;
    let total = match total_part.trim() {
        "*" => None,
        t => Some(t.parse::<u64>().ok()?),
    };
    let range_part = range_part.trim();
    if range_part == "*" {
        return Some(ContentRange {
            start: None,
            end: None,
            total,
        });
    }
    let (start_s, end_s) = range_part.split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end = end_s.trim().parse::<u64>().ok()?;
    if end < start {
        return None;
    }
    Some(ContentRange {
        start: Some(start),
        end: Some(end),
        total,
    })
}

/// Parse a `Content-Length` header (or other numeric header) defensively.
pub fn parse_content_length(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_untrusted_browser_filenames() {
        let uuid = "81fd25fd-a56b-491c-a434-ad50bca8a769";
        let release_url = format!(
            "https://release-assets.githubusercontent.com/github-production-release-asset/1519827260/{uuid}?sp=r"
        );
        assert!(is_untrusted_browser_filename(uuid, &release_url));
        assert!(is_untrusted_browser_filename(
            &format!("C:\\Users\\Me\\Downloads\\{uuid}"),
            "https://example.com/other"
        ));
        assert!(is_untrusted_browser_filename(
            "archive.zip.crdownload",
            "https://example.com/archive.zip"
        ));
        assert!(is_untrusted_browser_filename(
            "Unconfirmed 123456.crdownload",
            "https://example.com/archive.zip"
        ));
        assert!(is_untrusted_browser_filename(
            "Unconfirmed 123456",
            "https://example.com/archive.zip"
        ));
        assert!(is_untrusted_browser_filename(
            "opaque-id",
            "https://example.com/opaque-id"
        ));
        // Real names, URL basenames with an extension, and real download-attribute names are trusted.
        assert!(!is_untrusted_browser_filename(
            "archive.zip",
            "https://example.com/archive.zip"
        ));
        assert!(!is_untrusted_browser_filename(
            "goliath-chrome-1.1.3.zip",
            "https://release-assets.githubusercontent.com/x/81fd25fd-a56b-491c-a434-ad50bca8a769"
        ));
        assert!(!is_untrusted_browser_filename(
            "my:custom?.exe",
            "https://example.com/download"
        ));
        assert!(!is_untrusted_browser_filename(
            "GoliathDownloadManager-1.1.3-Setup-x64.exe",
            "https://release-assets.githubusercontent.com/x/81fd25fd-a56b-491c-a434-ad50bca8a769"
        ));
    }

    #[test]
    fn splits_name_and_extension() {
        assert_eq!(split_name_ext("archive.tar.gz"), ("archive.tar", ".gz"));
        assert_eq!(split_name_ext("file"), ("file", ""));
        assert_eq!(split_name_ext(".bashrc"), (".bashrc", ""));
        assert_eq!(split_name_ext("trailing."), ("trailing.", ""));
    }

    #[test]
    fn sanitizes_illegal_characters() {
        assert_eq!(sanitize_filename("a<b>c:d\"e|h?i*j.zip"), "a_b_c_d_e_h_i_j.zip");
        assert_eq!(sanitize_filename("hello\u{0007}world.txt"), "hello_world.txt");
        assert_eq!(sanitize_filename("  spaced name .txt  "), "spaced name .txt");
    }

    #[test]
    fn trims_trailing_dots_and_spaces() {
        assert_eq!(sanitize_filename("report... "), "report");
        assert_eq!(sanitize_filename("name. . ."), "name");
        assert_eq!(sanitize_filename("   "), "download.bin");
        assert_eq!(sanitize_filename(""), "download.bin");
    }

    #[test]
    fn prefixes_reserved_device_names() {
        assert_eq!(sanitize_filename("CON"), "_CON");
        assert_eq!(sanitize_filename("con.txt"), "_con.txt");
        assert_eq!(sanitize_filename("COM1.log"), "_COM1.log");
        assert_eq!(sanitize_filename("LPT9"), "_LPT9");
        assert_eq!(sanitize_filename("COM0.txt"), "COM0.txt");
        assert_eq!(sanitize_filename("console.txt"), "console.txt");
    }

    #[test]
    fn strips_directory_components() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("C:\\Windows\\system32\\cmd.exe"), "cmd.exe");
    }

    #[test]
    fn caps_length_preserving_extension() {
        let long = format!("{}.zip", "a".repeat(400));
        let out = sanitize_filename(&long);
        assert_eq!(out.chars().count(), MAX_FILENAME_CHARS);
        assert!(out.ends_with(".zip"));
        let dotty = format!("{}.{}", "b".repeat(200), "x".repeat(60));
        let out2 = sanitize_filename(&dotty);
        assert!(out2.chars().count() <= MAX_FILENAME_CHARS);
    }

    #[test]
    fn unicode_names_are_preserved_and_capped_by_chars() {
        let name = format!("{}.pdf", "ελληνικά".repeat(40));
        let out = sanitize_filename(&name);
        assert!(out.chars().count() <= MAX_FILENAME_CHARS);
        assert!(out.starts_with("ελληνικά"));
        assert!(out.ends_with(".pdf"));
    }

    #[test]
    fn folder_component_sanitization() {
        assert_eq!(sanitize_folder_component("My Files"), "My Files");
        assert_eq!(sanitize_folder_component("../evil"), ".._evil");
        assert_eq!(sanitize_folder_component("a/b\\c"), "a_b_c");
        assert_eq!(sanitize_folder_component(".."), "");
        assert_eq!(sanitize_folder_component("CON"), "_CON");
        assert_eq!(sanitize_folder_component("  "), "");
    }

    #[test]
    fn unique_filename_appends_counter() {
        let taken = ["file.zip", "file (1).zip"];
        let out = unique_filename("file.zip", |c| taken.contains(&c));
        assert_eq!(out, "file (2).zip");
        let out2 = unique_filename("free.zip", |c| taken.contains(&c));
        assert_eq!(out2, "free.zip");
        let out3 = unique_filename("archive.tar.gz", |c| c == "archive.tar.gz");
        assert_eq!(out3, "archive.tar (1).gz");
    }

    #[test]
    fn url_basename_decodes_percent_encoding() {
        assert_eq!(
            url_basename("https://example.com/files/My%20File%20(1).zip?x=1#y"),
            Some("My File (1).zip".to_string())
        );
        assert_eq!(url_basename("https://example.com/"), None);
        assert_eq!(url_basename("https://example.com"), None);
        assert_eq!(
            filename_from_url("https://example.com/a/b/setup.exe?dl=1"),
            "setup.exe"
        );
        assert_eq!(filename_from_url("https://example.com/"), "download.bin");
    }

    #[test]
    fn mime_guess() {
        assert_eq!(guess_filename_from_mime("application/pdf"), Some("download.pdf".into()));
        assert_eq!(guess_filename_from_mime("image/JPEG; q=1"), Some("download.jpg".into()));
        assert_eq!(guess_filename_from_mime("video/mp4"), Some("download.mp4".into()));
        assert_eq!(guess_filename_from_mime("application/octet-stream"), None);
    }

    #[test]
    fn content_disposition_plain_and_quoted() {
        assert_eq!(
            parse_content_disposition("attachment; filename=\"report final.pdf\""),
            Some("report final.pdf".to_string())
        );
        assert_eq!(
            parse_content_disposition("attachment; filename=archive.zip"),
            Some("archive.zip".to_string())
        );
        assert_eq!(
            parse_content_disposition("inline; filename=\"a;b.txt\""),
            Some("a;b.txt".to_string())
        );
        assert_eq!(
            parse_content_disposition("attachment; filename=\"quote\\\"d.txt\""),
            Some("quote\"d.txt".to_string())
        );
        assert_eq!(parse_content_disposition("attachment"), None);
        assert_eq!(parse_content_disposition(""), None);
    }

    #[test]
    fn content_disposition_prefers_extended_filename() {
        let header = "attachment; filename=\"fallback.zip\"; filename*=UTF-8''%CE%B1%CF%81%CF%87%CE%B5%CE%AF%CE%BF%20file.zip";
        assert_eq!(parse_content_disposition(header), Some("αρχείο file.zip".to_string()));
        // Extended parameter before plain one.
        let header2 = "attachment; filename*=utf-8'en'hello%20world.txt; filename=\"ignored.txt\"";
        assert_eq!(parse_content_disposition(header2), Some("hello world.txt".to_string()));
        // Malformed/empty extended falls back to plain.
        let header3 = "attachment; filename*=UTF-8''; filename=\"plain.bin\"";
        assert_eq!(parse_content_disposition(header3), Some("plain.bin".to_string()));
        assert_eq!(parse_content_disposition("attachment; FILENAME=\"Upper.PDF\""), Some("Upper.PDF".to_string()));
    }

    #[test]
    fn content_range_parsing() {
        assert_eq!(
            parse_content_range("bytes 0-0/12345"),
            Some(ContentRange { start: Some(0), end: Some(0), total: Some(12345) })
        );
        assert_eq!(
            parse_content_range("bytes 100-199/*"),
            Some(ContentRange { start: Some(100), end: Some(199), total: None })
        );
        assert_eq!(
            parse_content_range("bytes */500"),
            Some(ContentRange { start: None, end: None, total: Some(500) })
        );
        assert_eq!(parse_content_range("bytes 5-4/10"), None);
        assert_eq!(parse_content_range("items 0-1/2"), None);
        assert_eq!(parse_content_range("bytes 0-0/abc"), None);
        assert_eq!(parse_content_range(""), None);
    }

    #[test]
    fn content_length_parsing() {
        assert_eq!(parse_content_length(" 1234 "), Some(1234));
        assert_eq!(parse_content_length("-1"), None);
        assert_eq!(parse_content_length("nope"), None);
    }
}
