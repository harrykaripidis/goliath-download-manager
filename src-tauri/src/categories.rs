//! Smart category classification: custom rules, extension map and MIME fallback.

use crate::models::{Category, CategoryRule, Settings};

const COMPRESSED_EXT: &[&str] = &[
    "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "tgz", "iso", "cab", "zst", "lz4", "lzh", "arj",
];
const PROGRAMS_EXT: &[&str] = &[
    "exe", "msi", "msix", "appx", "apk", "dmg", "pkg", "deb", "rpm", "appimage", "bat", "cmd",
    "com", "jar", "bin",
];
const DOCUMENTS_EXT: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "rtf", "odt", "ods", "odp", "csv",
    "epub", "mobi", "md", "json", "xml", "yaml", "yml",
];
const VIDEOS_EXT: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg", "ts", "3gp", "m2ts",
    "vob", "ogv",
];
const AUDIO_EXT: &[&str] = &[
    "mp3", "wav", "flac", "aac", "ogg", "m4a", "wma", "opus", "aiff", "mid", "midi", "amr",
];
const IMAGES_EXT: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "bmp", "tiff", "tif", "svg", "ico", "heic", "avif", "raw",
    "psd",
];

/// Lowercase extension of a filename without the dot, if any.
pub fn extension_of(filename: &str) -> Option<String> {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let idx = base.rfind('.')?;
    if idx == 0 || idx + 1 >= base.len() {
        return None;
    }
    let ext = &base[idx + 1..];
    if ext.is_empty() || ext.contains('/') || ext.contains('\\') {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Built-in extension → category mapping.
pub fn category_for_extension(filename_or_ext: &str) -> Option<Category> {
    let ext = match extension_of(filename_or_ext) {
        Some(e) => e,
        None => {
            // Allow passing a bare extension like "zip" or ".zip".
            let trimmed = filename_or_ext.trim().trim_start_matches('.').to_ascii_lowercase();
            if trimmed.is_empty() || trimmed.contains('.') || trimmed.contains('/') {
                return None;
            }
            trimmed
        }
    };
    let ext = ext.as_str();
    if COMPRESSED_EXT.contains(&ext) {
        Some(Category::Compressed)
    } else if PROGRAMS_EXT.contains(&ext) {
        Some(Category::Programs)
    } else if DOCUMENTS_EXT.contains(&ext) {
        Some(Category::Documents)
    } else if VIDEOS_EXT.contains(&ext) {
        Some(Category::Videos)
    } else if AUDIO_EXT.contains(&ext) {
        Some(Category::Audio)
    } else if IMAGES_EXT.contains(&ext) {
        Some(Category::Images)
    } else {
        None
    }
}

/// Built-in MIME type → category mapping.
pub fn category_for_mime(mime: &str) -> Option<Category> {
    let base = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if base.is_empty() {
        return None;
    }
    match base.as_str() {
        "application/zip"
        | "application/x-zip-compressed"
        | "application/x-zip"
        | "application/x-rar-compressed"
        | "application/vnd.rar"
        | "application/x-rar"
        | "application/x-7z-compressed"
        | "application/x-tar"
        | "application/gzip"
        | "application/x-gzip"
        | "application/x-bzip2"
        | "application/x-xz"
        | "application/zstd"
        | "application/x-compressed"
        | "application/x-compress"
        | "application/vnd.ms-cab-compressed" => return Some(Category::Compressed),
        "application/x-msdownload"
        | "application/x-msdos-program"
        | "application/vnd.microsoft.portable-executable"
        | "application/x-msi"
        | "application/x-ms-installer"
        | "application/x-ms-installer-package"
        | "application/java-archive"
        | "application/vnd.android.package-archive"
        | "application/x-debian-package"
        | "application/x-rpm"
        | "application/x-apple-diskimage"
        | "application/x-executable"
        | "application/x-dosexec" => return Some(Category::Programs),
        "application/pdf"
        | "application/msword"
        | "application/vnd.ms-excel"
        | "application/vnd.ms-powerpoint"
        | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        | "application/rtf"
        | "application/vnd.oasis.opendocument.text"
        | "application/vnd.oasis.opendocument.spreadsheet"
        | "application/vnd.oasis.opendocument.presentation"
        | "application/epub+zip"
        | "application/x-mobipocket-ebook"
        | "application/json"
        | "application/xml"
        | "application/xhtml+xml" => return Some(Category::Documents),
        _ => {}
    }
    if base.starts_with("video/") {
        Some(Category::Videos)
    } else if base.starts_with("audio/") {
        Some(Category::Audio)
    } else if base.starts_with("image/") {
        Some(Category::Images)
    } else if base.starts_with("text/") {
        Some(Category::Documents)
    } else {
        None
    }
}

/// How a custom rule pattern is interpreted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleKind {
    /// Matches the final filename extension, e.g. `.zip`.
    Extension(String),
    /// Matches the URL host or any subdomain of it.
    Domain(String),
    /// Case-insensitive substring of the filename or URL.
    Substring(String),
}

fn looks_like_domain(s: &str) -> bool {
    if s.starts_with('.') || s.ends_with('.') || s.contains("..") {
        return false;
    }
    let labels: Vec<&str> = s.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if !label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return false;
        }
    }
    let tld = labels[labels.len() - 1];
    tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

fn parse_extension_pattern(pattern: &str) -> Option<String> {
    let rest = pattern.strip_prefix('*').unwrap_or(pattern);
    if !rest.starts_with('.') || rest.len() < 2 {
        return None;
    }
    let ext = &rest[1..];
    if ext.contains('.') || ext.contains('*') || ext.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    if !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(rest.to_ascii_lowercase())
}

/// Interpret a rule pattern.
pub fn parse_rule_pattern(pattern: &str) -> Option<RuleKind> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();

    if let Some(host) = lower.strip_prefix("domain:") {
        let host = host.trim().trim_start_matches('.').trim_end_matches('.');
        if host.is_empty() || host.contains('/') || host.contains(char::is_whitespace) {
            return None;
        }
        return Some(RuleKind::Domain(host.to_string()));
    }

    if let Some(ext) = parse_extension_pattern(&lower) {
        return Some(RuleKind::Extension(ext));
    }

    if looks_like_domain(&lower) {
        return Some(RuleKind::Domain(lower));
    }

    Some(RuleKind::Substring(lower))
}

fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
}

/// Test whether a rule matches the given filename and URL.
pub fn rule_matches(rule: &CategoryRule, filename: &str, url: &str) -> bool {
    let Some(kind) = parse_rule_pattern(&rule.pattern) else {
        return false;
    };
    match kind {
        RuleKind::Extension(ext) => filename.to_ascii_lowercase().ends_with(&ext),
        RuleKind::Domain(domain) => match host_of(url) {
            Some(host) => host == domain || host.ends_with(&format!(".{domain}")),
            None => false,
        },
        RuleKind::Substring(needle) => {
            filename.to_ascii_lowercase().contains(&needle)
                || url.to_ascii_lowercase().contains(&needle)
        }
    }
}

/// Classify a download: first enabled custom rule wins, then the built-in
/// extension map, then the MIME fallback, then `other`.
pub fn classify(
    filename: &str,
    url: &str,
    mime: Option<&str>,
    rules: &[CategoryRule],
) -> Category {
    for rule in rules {
        if rule.enabled && rule_matches(rule, filename, url) {
            return rule.category;
        }
    }
    if let Some(cat) = category_for_extension(filename) {
        return cat;
    }
    if let Some(mime) = mime {
        if let Some(cat) = category_for_mime(mime) {
            return cat;
        }
    }
    Category::Other
}

/// Directory (relative folder name) for a category, or `None` when category
/// folders are disabled. The folder is always a single sanitized component.
pub fn category_folder(settings: &Settings, category: Category) -> Option<String> {
    if !settings.organize_by_category {
        None
    } else {
        let folder = settings.category_folder(category);
        if folder.is_empty() {
            None
        } else {
            Some(folder)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str, category: Category) -> CategoryRule {
        CategoryRule {
            id: "r".into(),
            pattern: pattern.into(),
            category,
            enabled: true,
        }
    }

    #[test]
    fn extension_map_covers_all_categories() {
        assert_eq!(category_for_extension("movie.MKV"), Some(Category::Videos));
        assert_eq!(category_for_extension("song.flac"), Some(Category::Audio));
        assert_eq!(category_for_extension("photo.JPEG"), Some(Category::Images));
        assert_eq!(category_for_extension("doc.pdf"), Some(Category::Documents));
        assert_eq!(category_for_extension("installer.msi"), Some(Category::Programs));
        assert_eq!(category_for_extension("backup.tar.gz"), Some(Category::Compressed));
        assert_eq!(category_for_extension("archive.unknown"), None);
        assert_eq!(category_for_extension("zip"), Some(Category::Compressed));
        assert_eq!(category_for_extension(".7z"), Some(Category::Compressed));
        assert_eq!(category_for_extension("Makefile"), None);
    }

    #[test]
    fn mime_map_fallbacks() {
        assert_eq!(category_for_mime("application/zip"), Some(Category::Compressed));
        assert_eq!(category_for_mime("application/x-msdownload"), Some(Category::Programs));
        assert_eq!(category_for_mime("application/pdf"), Some(Category::Documents));
        assert_eq!(category_for_mime("video/mp4"), Some(Category::Videos));
        assert_eq!(category_for_mime("audio/mpeg"), Some(Category::Audio));
        assert_eq!(category_for_mime("image/png"), Some(Category::Images));
        assert_eq!(category_for_mime("text/plain; charset=utf-8"), Some(Category::Documents));
        assert_eq!(category_for_mime("application/octet-stream"), None);
        assert_eq!(category_for_mime(""), None);
    }

    #[test]
    fn rule_pattern_parsing() {
        assert_eq!(parse_rule_pattern(".zip"), Some(RuleKind::Extension(".zip".into())));
        assert_eq!(parse_rule_pattern("*.ZIP"), Some(RuleKind::Extension(".zip".into())));
        assert_eq!(
            parse_rule_pattern("domain:Example.COM"),
            Some(RuleKind::Domain("example.com".into()))
        );
        assert_eq!(parse_rule_pattern("example.com"), Some(RuleKind::Domain("example.com".into())));
        assert_eq!(
            parse_rule_pattern("  MyKeyword "),
            Some(RuleKind::Substring("mykeyword".into()))
        );
        assert_eq!(parse_rule_pattern(""), None);
        assert_eq!(parse_rule_pattern("   "), None);
        assert_eq!(parse_rule_pattern("*.tar.gz"), Some(RuleKind::Substring("*.tar.gz".into())));
    }

    #[test]
    fn rule_matching() {
        let r_ext = rule("*.zip", Category::Programs);
        assert!(rule_matches(&r_ext, "setup.zip", "https://example.com/setup.zip"));
        assert!(!rule_matches(&r_ext, "setup.zip.txt", "https://example.com/setup.zip.txt"));

        let r_dom = rule("domain:github.com", Category::Programs);
        assert!(rule_matches(&r_dom, "file.bin", "https://github.com/a/b"));
        assert!(rule_matches(&r_dom, "file.bin", "https://objects.github.com/a/b"));
        assert!(!rule_matches(&r_dom, "file.bin", "https://notgithub.com/a/b"));

        let r_bare = rule("example.com", Category::Audio);
        assert!(rule_matches(&r_bare, "x", "https://cdn.example.com/song"));
        assert!(!rule_matches(&r_bare, "x", "https://example.org/song"));

        let r_sub = rule("installer", Category::Other);
        assert!(rule_matches(&r_sub, "MyInstaller.exe", "https://example.org/dl"));
        assert!(rule_matches(&r_sub, "a.bin", "https://example.org/installer/a.bin"));
    }

    #[test]
    fn first_enabled_rule_wins_then_extension_then_mime_then_other() {
        let rules = vec![
            CategoryRule {
                id: "1".into(),
                pattern: "example.com".into(),
                category: Category::Audio,
                enabled: false,
            },
            rule("domain:example.com", Category::Images),
            rule(".pdf", Category::Programs),
        ];
        // Disabled rule is skipped; domain rule beats the extension rule and the extension map.
        assert_eq!(
            classify("report.pdf", "https://example.com/report.pdf", Some("application/pdf"), &rules),
            Category::Images
        );
        // Outside the domain the .pdf rule wins over the built-in map.
        assert_eq!(
            classify("report.pdf", "https://other.org/report.pdf", Some("application/pdf"), &rules),
            Category::Programs
        );
        // No rule matches → extension map first.
        let rules2 = vec![rule("keyword", Category::Audio)];
        assert_eq!(
            classify("clip.mp4", "https://other.org/x", Some("application/pdf"), &rules2),
            Category::Videos
        );
        // No extension → MIME map.
        assert_eq!(
            classify("download", "https://other.org/x", Some("application/pdf"), &rules2),
            Category::Documents
        );
        // Nothing matches → other.
        assert_eq!(
            classify("download", "https://other.org/x", Some("application/octet-stream"), &rules2),
            Category::Other
        );
    }
}
