//! File names for results. Source titles never become raw paths.
//! Ported from CnPTools `names.py` (MIT, © 2026 CnPTools contributors) and extended
//! with extension handling and Content-Disposition parsing.

use percent_encoding::percent_decode_str;

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Byte budget for the stem; leaves room for " (123)" and an extension.
const STEM_BYTES: usize = 160;
const EXT_BYTES: usize = 12;

fn clean(value: &str) -> String {
    let value: String = value
        .chars()
        .filter(|c| !c.is_control() && !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .map(|c| if "/\\:*?\"<>|".contains(c) { ' ' } else { c })
        .collect();
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c| c == ' ' || c == '.')
        .to_string()
}

fn truncate_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Safe single path component. Never empty, never `.`/`..`, no separators,
/// no Windows reserved device names, bounded length.
pub fn safe_name(value: &str, fallback: &str) -> String {
    let (stem, ext) = split_ext(value);
    let mut stem = clean(stem);
    stem = truncate_bytes(&stem, STEM_BYTES)
        .trim_matches(|c| c == ' ' || c == '.')
        .to_string();
    if stem.is_empty() {
        stem = fallback.to_string();
    }
    let base = stem
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    if RESERVED.contains(&base.as_str()) {
        stem = format!("_{stem}");
    }
    match ext {
        Some(e) => {
            let e: String = e.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
            let e = truncate_bytes(&e, EXT_BYTES).to_ascii_lowercase();
            if e.is_empty() {
                stem
            } else {
                format!("{stem}.{e}")
            }
        }
        None => stem,
    }
}

fn split_ext(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(i)
            if i > 0
                && name.len() - i <= EXT_BYTES + 1
                && !name[i + 1..].contains([' ', '/', '\\']) =>
        {
            (&name[..i], Some(&name[i + 1..]))
        }
        _ => (name, None),
    }
}

/// `name.ext` → `name (n).ext`
pub fn with_suffix(name: &str, n: u32) -> String {
    match split_ext(name) {
        (stem, Some(ext)) => format!("{stem} ({n}).{ext}"),
        (stem, None) => format!("{stem} ({n})"),
    }
}

/// File name from a `Content-Disposition` header (RFC 6266 / 5987), if any.
pub fn from_content_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    for part in header.split(';').map(str::trim) {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        if k == "filename*" {
            // UTF-8''percent-encoded
            let enc = v.splitn(3, '\'').nth(2)?;
            if let Ok(s) = percent_decode_str(enc).decode_utf8() {
                return Some(s.into_owned());
            }
        } else if k == "filename" {
            plain = Some(v.trim_matches('"').to_string());
        }
    }
    plain
}

/// Last path segment of a URL, percent-decoded.
pub fn from_url(url: &url::Url) -> Option<String> {
    let seg = url.path_segments()?.rfind(|s| !s.is_empty())?;
    let s = percent_decode_str(seg).decode_utf8().ok()?.into_owned();
    if s.is_empty() { None } else { Some(s) }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Cases mirror CnPTools tests/test_names.py, adapted to keep extensions.
    #[test]
    fn strips_separators_and_traversal() {
        assert_eq!(safe_name("../../etc/passwd", "download"), "etc passwd");
        assert_eq!(
            safe_name("..\\..\\Windows\\system32\\x.dll", "download"),
            "Windows system32 x.dll"
        );
        assert_eq!(
            safe_name("a/b\\c:d*e?f\"g<h>i|j.mp4", "download"),
            "a b c d e f g h i j.mp4"
        );
        assert_eq!(safe_name("..", "download"), "download");
        assert_eq!(safe_name(".", "download"), "download");
        assert_eq!(safe_name("", "download"), "download");
        assert_eq!(safe_name("   ...   ", "download"), "download");
    }

    #[test]
    fn control_and_bidi_removed() {
        assert_eq!(safe_name("evil\u{202e}4pm.exe", "download"), "evil4pm.exe");
        assert_eq!(safe_name("line\nbreak\t.txt", "download"), "linebreak.txt");
    }

    #[test]
    fn reserved_windows_names() {
        assert_eq!(safe_name("CON", "d"), "_CON");
        assert_eq!(safe_name("con.mp4", "d"), "_con.mp4");
        assert_eq!(safe_name("LPT9.tar.gz", "d"), "_LPT9.tar.gz");
        assert_eq!(safe_name("CONSOLE.mp4", "d"), "CONSOLE.mp4");
    }

    #[test]
    fn cyrillic_and_spaces_kept_length_bounded() {
        assert_eq!(
            safe_name("Мой  ролик   2026.MP4", "d"),
            "Мой ролик 2026.mp4"
        );
        let long = "я".repeat(300) + ".mkv";
        let out = safe_name(&long, "d");
        assert!(out.len() <= STEM_BYTES + 1 + EXT_BYTES);
        assert!(out.ends_with(".mkv"));
        assert!(out.is_char_boundary(out.len()));
    }

    #[test]
    fn suffixes() {
        assert_eq!(with_suffix("a.mp4", 2), "a (2).mp4");
        assert_eq!(with_suffix("README", 1), "README (1)");
    }

    #[test]
    fn content_disposition() {
        assert_eq!(
            from_content_disposition(
                "attachment; filename=\"plain.bin\"; filename*=UTF-8''%D0%B2%D0%B8%D0%B4%D0%B5%D0%BE.mp4"
            ),
            Some("видео.mp4".into())
        );
        assert_eq!(
            from_content_disposition("attachment; filename=\"x.zip\""),
            Some("x.zip".into())
        );
        assert_eq!(from_content_disposition("inline"), None);
    }

    #[test]
    fn url_names() {
        let u =
            url::Url::parse("https://e.org/files/%D1%84%D0%B0%D0%B9%D0%BB%20one.mp4?sig=secret")
                .unwrap();
        assert_eq!(from_url(&u), Some("файл one.mp4".into()));
        assert_eq!(from_url(&url::Url::parse("https://e.org/").unwrap()), None);
    }
}
