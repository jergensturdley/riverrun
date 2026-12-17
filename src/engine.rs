// Condition evaluation, action execution, dry run and undo.
// Semantics are documented in MECHANICS.md.

use crate::model::*;
use std::path::{Path, PathBuf};
use std::process::Command;

// ---------- value parsing (parity with parseSize / parseDate / cutoffDate) ----------

pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase();
    let mut num = String::new();
    let mut unit = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() || c == '.' || (num.is_empty() && c == '-') {
            num.push(c);
        } else if !c.is_whitespace() {
            unit.push(c);
        }
    }
    let v: f64 = num.parse().ok()?;
    let mult = match unit.trim_end_matches(['b', ' ']).trim() {
        "" | "byte" | "bytes" => 1.0,
        "k" | "kb" => 1024.0,
        "m" | "mb" => 1048576.0,
        "g" | "gb" => 1073741824.0,
        _ => return None,
    };
    let scaled = v * mult;
    if scaled < 0.0 {
        Some(0)
    } else {
        Some(scaled as u64)
    }
}

fn parse_ymd(s: &str) -> Option<i64> {
    // yyyy-MM-dd -> epoch days*86400 (UTC-equivalent; local-date parity for comparisons)
    let s = s.trim();
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let y: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    let d: i64 = parts[2].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d) * 86400)
}

pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    // Howard Hinnant's days_from_civil
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn cutoff_epoch(value: &str, now: i64) -> Option<i64> {
    // "<N> <unit>" with min|minute(s)|hour(s)|day(s)|week(s)|month(s)|year(s)
    let v = value.trim().to_ascii_lowercase();
    let mut it = v.split_whitespace();
    let n: i64 = it.next()?.parse().ok()?;
    let unit = it.next().unwrap_or("").trim_end_matches('s');
    let secs = match unit {
        "min" | "minute" => 60,
        "hour" => 3600,
        "day" => 86400,
        "week" => 7 * 86400,
        "month" => 30 * 86400,
        "year" => 365 * 86400,
        _ => return None,
    };
    Some(now - n * secs)
}

pub fn epoch_to_ymd(epoch: i64) -> String {
    let days = epoch.div_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

fn file_epoch(m: &std::fs::Metadata, which: &str) -> Option<i64> {
    let t = match which {
        "date_modified" => m.modified().ok(),
        "created_at" | "date_added" => m.created().ok().or_else(|| m.modified().ok()),
        _ => None,
    }?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

// ---------- token expansion ----------

pub fn expand_tokens(tpl: &str, file: &Path, now: i64) -> String {
    let name = file
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = file
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let (y, m, d) = {
        let (yy, mm, dd) = civil_from_days(now.div_euclid(86400));
        (yy.to_string(), format!("{:02}", mm), format!("{:02}", dd))
    };
    // {date_created} / {date_modified} come from file metadata
    let md = file.metadata().ok();
    let size_str = md
        .as_ref()
        .map(|m| format_file_size(m.len()))
        .unwrap_or_else(|| "0 B".into());
    let date_created = md
        .as_ref()
        .and_then(|m| file_epoch(m, "created_at"))
        .map(epoch_to_ymd)
        .unwrap_or_else(|| format!("{}-{}-{}", y, m, d));
    let date_modified = md
        .as_ref()
        .and_then(|m| file_epoch(m, "date_modified"))
        .map(epoch_to_ymd)
        .unwrap_or_else(|| format!("{}-{}-{}", y, m, d));
    // {fyear}/{fmonth}/{fday}: file creation date;
    // {year}/{month}/{day}: current date — both used in destination patterns
    let fc_date = md
        .as_ref()
        .and_then(|m| file_epoch(m, "created_at"))
        .map(|e| {
            let (yy, mm, dd) = civil_from_days(e.div_euclid(86400));
            (yy.to_string(), format!("{:02}", mm), format!("{:02}", dd))
        })
        .unwrap_or_else(|| (y.clone(), m.clone(), d.clone()));
    tpl.replace("{year}", &y)
        .replace("{month}", &m)
        .replace("{day}", &d)
        .replace("{fyear}", &fc_date.0)
        .replace("{fmonth}", &fc_date.1)
        .replace("{fday}", &fc_date.2)
        .replace("{name}", &name)
        .replace("{extension}", &ext)
        .replace("{ext}", &ext)
        .replace("{size}", &size_str)
        .replace("{current_date}", &format!("{}-{}-{}", y, m, d))
        .replace("{timestamp}", &format_ts(now))
        .replace("{date_created}", &date_created)
        .replace("{date_modified}", &date_modified)
}

/// kebab-case slug with Latin-ASCII transliteration.
pub fn clean_file_name(raw: &str) -> String {
    let stem_ext = split_extension(raw);
    let translit = transliterate_latin(&stem_ext.0);
    let mut out = String::new();
    let mut prev_lower_or_start = true;
    for ch in translit.chars() {
        if ch == ' ' || ch == '_' {
            if !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
            prev_lower_or_start = true;
            continue;
        }
        if ch.is_uppercase() {
            if !prev_lower_or_start && !out.ends_with('-') {
                out.push('-');
            }
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_lower_or_start = false;
            continue;
        }
        let keep = ch.is_alphanumeric() || ch == '-';
        if keep {
            out.push(ch);
            prev_lower_or_start = !ch.is_uppercase();
        }
    }
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        raw.to_string()
    } else if stem_ext.1.is_empty() {
        out
    } else {
        format!("{}.{}", out, stem_ext.1)
    }
}

fn split_extension(raw: &str) -> (String, String) {
    let p = Path::new(raw);
    let ext = p
        .extension()
        .map(|e| e.to_string_lossy().to_string())
        .unwrap_or_default();
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| raw.to_string());
    (stem, ext)
}

/// Latin-ASCII transliteration for common Latin ranges (original uses
/// NSStringTransformToLatin + CFStringTransform Latin-ASCII).
fn transliterate_latin(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
            'È' | 'É' | 'Ê' | 'Ë' => 'E',
            'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
            'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' => 'O',
            'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
            'Ç' => 'C',
            'Ñ' => 'N',
            _ => c,
        })
        .collect()
}

fn format_file_size(bytes: u64) -> String {
    const UNITS: [(&str, f64); 4] = [("GB", 1073741824.0), ("MB", 1048576.0), ("KB", 1024.0), ("B", 1.0)];
    for (label, mult) in UNITS {
        if bytes as f64 >= mult {
            let v = bytes as f64 / mult;
            return format!("{:.1} {}", v, label);
        }
    }
    format!("{} B", bytes)
}

pub fn format_ts(epoch: i64) -> String {
    let days = epoch.div_euclid(86400);
    let rem = epoch.rem_euclid(86400);
    let (y, mo, d) = civil_from_days(days);
    let (hh, mi, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        y, mo, d, hh, mi, ss
    )
}

fn expand_path(tpl: &str, file: &Path, now: i64) -> PathBuf {
    PathBuf::from(shellexpand(&expand_tokens(tpl, file, now)))
}

pub fn shellexpand(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return Path::new(&home).join(rest).to_string_lossy().to_string();
        }
    }
    p.to_string()
}

// ---------- kind detection ----------

pub fn detect_kind(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let e = ext.as_str();
    const ARCHIVE: &[&str] = &[
        "zip", "tar", "gz", "7z", "rar", "xz", "zst", "tgz", "tbz", "cab",
    ];
    match e {
        "jpg" | "jpeg" | "png" | "gif" | "tiff" | "tif" | "heic" | "heif" | "webp" | "bmp"
        | "raw" | "cr2" | "nef" | "arw" | "dng" => "image",
        "mp4" | "mov" | "m4v" | "avi" | "mkv" | "webm" | "wmv" | "flv" | "mpg" | "mpeg" => {
            "video"
        }
        "mp3" | "aac" | "wav" | "aiff" | "alac" | "flac" | "m4a" | "ogg" | "wma" => "audio",
        "pdf" => "pdf",
        "doc" | "docx" | "rtf" | "txt" | "md" | "pages" | "odt" | "tex" => "document",
        "xls" | "xlsx" | "numbers" | "ods" | "csv" => "spreadsheet",
        "key" | "ppt" | "pptx" | "odp" => "presentation",
        a if ARCHIVE.contains(&a) => "archive",
        _ => "other",
    }
}

// ---------- where-from / quarantine metadata ----------

fn mdls_strings(path: &Path, attr: &str) -> Vec<String> {
    let out = Command::new("/usr/bin/mdls")
        .arg("-name")
        .arg(attr)
        .arg("-raw")
        .arg(path)
        .output();
    match out {
        Ok(o) if o.status.success() => {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if s.starts_with('(') {
                // "(...,\n ...)" list form
                s.trim_start_matches('(')
                    .trim_end_matches(')')
                    .split(',')
                    .map(|x| x.trim().trim_matches('"').to_string())
                    .filter(|x| !x.is_empty() && x != "null")
                    .collect()
            } else if s == "null" || s.is_empty() {
                vec![]
            } else {
                vec![s.trim_matches('"').to_string()]
            }
        }
        _ => vec![],
    }
}

fn quarantine_app(path: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/xattr")
        .arg("-p")
        .arg("com.apple.quarantine")
        .arg(path)
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // format: "flag;timestamp;app-bundle-or-path;uuid"
    s.split(';')
        .nth(2)
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
}

// ---------- condition evaluation ----------

pub struct Ctx {
    pub now: i64,
}

/// A value may be a comma- or semicolon-separated list; the condition matches
/// when ANY listed value matches (granular matching inside one condition).
pub fn value_variants(val: &str) -> Vec<String> {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return vec![String::new()];
    }
    let parts: Vec<String> = trimmed
        .split([',', ';'])
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        vec![trimmed.to_string()]
    } else {
        parts
    }
}

pub fn eval_condition(c: &Condition, path: &Path, cx: &Ctx) -> bool {
    value_variants(&c.value)
        .iter()
        .any(|v| eval_one(c, v, path, cx))
}

fn eval_one(c: &Condition, val: &str, path: &Path, cx: &Ctx) -> bool {
    let op = c.operator.as_str();
    let val = val.trim();
    match c.kind.as_str() {
        "name" | "path" | "parent" => {
            let hay = match c.kind.as_str() {
                "name" => path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default(),
                "path" => path.to_string_lossy().to_string(),
                _ => path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default(),
            };
            match_str(&hay, val, op, false) // name matching is case-sensitive
        }
        "extension" => {
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let v = val.trim_start_matches('.').to_ascii_lowercase();
            match_str(&ext, &v, op, false)
        }
        "kind" => {
            let k = detect_kind(path);
            if op == "is" {
                k == val
            } else if op == "is_not" {
                k != val
            } else {
                false
            }
        }
        "size_bytes" => {
            let actual = path.metadata().map(|m| m.len()).unwrap_or(0);
            let Some(v) = parse_size(val) else {
                return false;
            };
            match op {
                "is" => actual == v,
                "is_not" => actual != v,
                "greater_than" => actual > v,
                "less_than" => actual < v,
                _ => false,
            }
        }
        "tags" => {
            let tags = read_tags(path);
            let v = val.to_ascii_lowercase();
            match_any(&tags, &v, op)
        }
        "color_label" => {
            // Finder color labels are stored as "<Name>\n<index>" tags.
            let labels = read_tags(path);
            let want = color_alias(val);
            let found = labels.iter().any(|t| {
                let name = t.split('\n').next().unwrap_or("").trim().to_ascii_lowercase();
                color_alias(&name) == want
            });
            if op == "is" {
                found
            } else if op == "is_not" {
                !found
            } else {
                false
            }
        }
        "contents" => {
            // Rebuild reads plain text files (limit 100 MB like the original).
            // PDF/Office/OCR extraction is not available in the rebuild.
            let md = match path.metadata() {
                Ok(m) => m,
                Err(_) => return false,
            };
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            const TEXT_LIMIT_MB: u64 = 100; // original cap for text/PDF/office extraction
            const IMAGE_OCR_LIMIT_MB: u64 = 25; // original cap for image OCR
            if md.len() > TEXT_LIMIT_MB * 1024 * 1024 || md.is_dir() {
                return false;
            }
            const IMAGE_EXTS: &[&str] = &[
                "jpg", "jpeg", "png", "gif", "tiff", "tif", "heic", "heif", "webp", "bmp",
            ];
            if IMAGE_EXTS.contains(&ext.as_str()) && md.len() > IMAGE_OCR_LIMIT_MB * 1024 * 1024 {
                return false; // original refuses images over the OCR cap; rebuild has no OCR at all
            }
            const PLAIN: &[&str] = &[
                "txt", "md", "log", "csv", "json", "xml", "yml", "yaml", "html", "css", "js",
                "ts", "py", "rs", "sh", "rtf",
            ];
            let body = if PLAIN.contains(&ext.as_str()) {
                match std::fs::read_to_string(path) {
                    Ok(b) => b,
                    Err(_) => return false,
                }
            } else {
                // PDF / Office / iWork: ask Spotlight for the extracted text
                // (the original parses these itself; same result once indexed).
                let Ok(o) = Command::new("/usr/bin/mdls")
                    .args(["-name", "kMDItemTextContent", "-raw"])
                    .arg(path)
                    .output()
                else {
                    return false;
                };
                let t = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if !o.status.success() || t.is_empty() || t == "(null)" || t == "null" {
                    return false;
                }
                t
            };
            if op == "matches_regex" {
                regex::Regex::new(val).map(|re| re.is_match(&body)).unwrap_or(false)
            } else {
                let body = body.to_ascii_lowercase();
                let v = val.to_ascii_lowercase();
                match op {
                    "contains" => body.contains(&v),
                    "does_not_contain" => !body.contains(&v),
                    "is" => body.trim() == v,
                    "is_not" => body.trim() != v,
                    "starts_with" => body.trim_start().starts_with(&v),
                    "not_starts_with" => !body.trim_start().starts_with(&v),
                    "ends_with" => body.trim_end().ends_with(&v),
                    "not_ends_with" => !body.trim_end().ends_with(&v),
                    _ => false,
                }
            }
        }
        "created_at" | "date_modified" | "date_added" => {
            let Some(md) = path.metadata().ok() else {
                return false;
            };
            let Some(t) = file_epoch(&md, c.kind.as_str()) else {
                return false;
            };
            match op {
                "before" => parse_ymd(val).map(|v| t < v).unwrap_or(false),
                "after" => parse_ymd(val).map(|v| t > v + 86399).unwrap_or(false),
                "older_than" => cutoff_epoch(val, cx.now).map(|v| t < v).unwrap_or(false),
                "within_last" => cutoff_epoch(val, cx.now).map(|v| t >= v).unwrap_or(false),
                _ => false,
            }
        }
        "downloaded_from" => {
            let urls = mdls_strings(path, "kMDItemWhereFroms");
            match_any(&urls, val, op)
        }
        "where_from" => {
            let urls = mdls_strings(path, "kMDItemWhereFroms");
            match_any(&urls, val, op)
        }
        "downloaded_with" => {
            let Some(app) = quarantine_app(path) else {
                return matches!(op, "is_not");
            };
            match op {
                "is" => app.contains(val),
                "is_not" => !app.contains(val),
                "contains" => app.contains(val),
                "does_not_contain" => !app.contains(val),
                _ => false,
            }
        }
        _ => false,
    }
}

fn match_str(hay: &str, val: &str, op: &str, ci: bool) -> bool {
    let (h, v) = if ci {
        (hay.to_ascii_lowercase(), val.to_ascii_lowercase())
    } else {
        (hay.to_string(), val.to_string())
    };
    match op {
        "is" => h == v,
        "is_not" => h != v,
        "contains" => h.contains(&v),
        "does_not_contain" => !h.contains(&v),
        "starts_with" => h.starts_with(&v),
        "not_starts_with" => !h.starts_with(&v),
        "ends_with" => h.ends_with(&v),
        "not_ends_with" => !h.ends_with(&v),
        "matches_regex" => regex::Regex::new(val)
            .map(|re| re.is_match(hay))
            .unwrap_or(false),
        _ => false,
    }
}

fn match_any(items: &[String], val: &str, op: &str) -> bool {
    let v = val.to_ascii_lowercase();
    match op {
        "is" => items.iter().any(|i| i.trim().to_ascii_lowercase() == v),
        "is_not" => !items.iter().any(|i| i.trim().to_ascii_lowercase() == v),
        "contains" => items
            .iter()
            .any(|i| i.to_ascii_lowercase().contains(&v)),
        "does_not_contain" => !items
            .iter()
            .any(|i| i.to_ascii_lowercase().contains(&v)),
        "starts_with" => items.iter().any(|i| i.to_ascii_lowercase().starts_with(&v)),
        "not_starts_with" => !items.iter().any(|i| i.to_ascii_lowercase().starts_with(&v)),
        "ends_with" => items.iter().any(|i| i.to_ascii_lowercase().ends_with(&v)),
        "not_ends_with" => !items.iter().any(|i| i.to_ascii_lowercase().ends_with(&v)),
        "matches_regex" => {
            if let Ok(re) = regex::Regex::new(val) {
                items.iter().any(|i| re.is_match(i))
            } else {
                false
            }
        }
        _ => false,
    }
}

// ---------- tags xattr ----------

// Finder stores tags as a binary plist in com.apple.metadata:_kMDItemUserTags.
// Build XML, let plutil convert, and read it back the same way, so tags written
// here actually show up (and stay readable) in Finder.
fn plist_array(tags: &[String]) -> Vec<u8> {
    let body: String = tags
        .iter()
        .map(|t| {
            format!(
                "<string>{}</string>",
                t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\"><plist version=\"1.0\"><array>{}</array></plist>",
        body
    )
    .into_bytes()
}

/// plutil round-trip (stdin -> stdout); the system tool is the plist parser we ship with.
fn plist_convert(bytes: &[u8], to: &str) -> Option<Vec<u8>> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new("/usr/bin/plutil")
        .args(["-convert", to, "-o", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.as_mut()?.write_all(bytes).ok()?;
    let out = child.wait_with_output().ok()?;
    if out.status.success() {
        Some(out.stdout)
    } else {
        None
    }
}

fn hex_decode(s: &str) -> Vec<u8> {
    let hx: Vec<u8> = s.bytes().filter(|b| b.is_ascii_hexdigit()).collect();
    hx.chunks(2)
        .filter(|c| c.len() == 2)
        .map(|c| {
            let hi = (c[0] as char).to_digit(16).unwrap_or(0) as u8;
            let lo = (c[1] as char).to_digit(16).unwrap_or(0) as u8;
            hi * 16 + lo
        })
        .collect()
}

fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub fn read_tags(path: &Path) -> Vec<String> {
    let out = Command::new("/usr/bin/xattr")
        .args(["-px", "com.apple.metadata:_kMDItemUserTags"])
        .arg(path)
        .output();
    let Ok(o) = out else {
        return vec![];
    };
    if !o.status.success() {
        return vec![];
    }
    let bytes = hex_decode(&String::from_utf8_lossy(&o.stdout));
    if bytes.is_empty() {
        return vec![];
    }
    let xml = if bytes.starts_with(b"bplist") {
        match plist_convert(&bytes, "xml1") {
            Some(x) => x,
            None => return vec![],
        }
    } else {
        bytes
    };
    let xml = String::from_utf8_lossy(&xml).to_string();
    let mut tags = vec![];
    let mut rest = xml.as_str();
    while let Some(a) = rest.find("<string>") {
        let Some(b) = rest[a..].find("</string>") else {
            break;
        };
        tags.push(xml_unescape(&rest[a + 8..a + b]));
        rest = &rest[a + b + 9..];
    }
    tags
}

fn write_tags(path: &Path, tags: &[String]) -> Result<(), String> {
    if tags.is_empty() {
        let _ = Command::new("/usr/bin/xattr")
            .args(["-d", "com.apple.metadata:_kMDItemUserTags"])
            .arg(path)
            .status();
        return Ok(());
    }
    let xml = plist_array(tags);
    let bytes = plist_convert(&xml, "binary1").unwrap_or(xml);
    let status = Command::new("/usr/bin/xattr")
        .args(["-wx", "com.apple.metadata:_kMDItemUserTags", &hex_encode(&bytes)])
        .arg(path)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("failed to write tags xattr".into())
    }
}

const LABEL_INDEX: &[(&str, u32)] = &[
    ("gray", 1),
    ("green", 2),
    ("purple", 3),
    ("blue", 4),
    ("yellow", 5),
    ("red", 6),
    ("orange", 7),
    // graphite and pink have no native Finder color; nearest stored label
    ("graphite", 1),
    ("pink", 3),
];

/// Finder spells the grey label "Gray"; the app's label list says "graphite".
fn color_alias(name: &str) -> String {
    match name.trim().to_ascii_lowercase().as_str() {
        "graphite" | "gray" | "grey" => "graphite".to_string(),
        other => other.to_string(),
    }
}

fn color_index(name: &str) -> u32 {
    LABEL_INDEX
        .iter()
        .find(|(n, _)| *n == name.to_ascii_lowercase())
        .map(|(_, i)| *i)
        .unwrap_or(0)
}

// ---------- run results ----------

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    WouldRun,
    WouldSkip,
    Applied,
    Failed(String),
    Skipped(String),
    NeedsConfirmation(String),
}

impl Outcome {
    pub fn status(&self) -> &'static str {
        match self {
            Outcome::WouldRun => "would_run",
            Outcome::WouldSkip => "would_skip",
            Outcome::Applied => "applied",
            Outcome::Failed(_) => "failed",
            Outcome::Skipped(_) => "skipped",
            Outcome::NeedsConfirmation(_) => "needs_confirmation",
        }
    }
}

pub struct RunResult {
    pub path: String,
    pub rule_id: String,
    pub rule_name: String,
    pub condition_preview: Vec<(String, bool)>, // "kind op value" -> matched
    pub action_summary: Vec<String>,
    pub outcome: Outcome,
    pub undo: Option<UndoInfo>,
    pub final_path: Option<String>,
    /// files this run created (copies, archives); fed back into the queue so
    /// later rules can process them too
    #[allow(dead_code)]
    pub copies: Vec<String>,
}

fn depth_of(path: &Path, root: &Path) -> usize {
    let mut d = 0usize;
    let mut cur = path.parent();
    while let Some(p) = cur {
        if p == root {
            break;
        }
        d += 1;
        cur = p.parent();
    }
    d
}

pub fn rule_matches(rule: &Rule, path: &Path, cx: &Ctx) -> (bool, Vec<(String, bool)>) {
    let mut preview = Vec::new();
    if rule.mandatory.is_empty() && rule.optional.is_empty() {
        return (true, preview);
    }

    // Mandatory conditions are ANDed *across* different fields but OR'd within the
    // same field + operator, so "extension is .stl / .3mf / .step" means any of them
    // instead of an impossible all-at-once test.
    let mut groups: Vec<(String, String, Vec<&Condition>)> = Vec::new();
    for c in &rule.mandatory {
        match groups
            .iter_mut()
            .find(|(k, o, _)| k == &c.kind && o == &c.operator)
        {
            Some((_, _, list)) => list.push(c),
            None => groups.push((c.kind.clone(), c.operator.clone(), vec![c])),
        }
    }

    let mut all = true;
    for (kind, op, conds) in &groups {
        let hit = conds.iter().any(|c| eval_condition(c, path, cx));
        let label = if conds.len() > 1 {
            format!(
                "ANY {} {} {}",
                kind_label(kind),
                operator_label(op),
                conds
                    .iter()
                    .map(|c| c.value.as_str())
                    .collect::<Vec<_>>()
                    .join(" | ")
            )
        } else {
            format!(
                "MUST {} {} {}",
                kind_label(kind),
                operator_label(op),
                conds[0].value
            )
        };
        preview.push((label, hit));
        all &= hit;
    }

    // optional conditions: any one is enough
    let mut opt_any = rule.optional.is_empty();
    for c in &rule.optional {
        let m = eval_condition(c, path, cx);
        preview.push((
            format!(
                "ANY {} {} {}",
                kind_label(&c.kind),
                operator_label(&c.operator),
                c.value
            ),
            m,
        ));
        opt_any |= m;
    }
    (all && opt_any, preview)
}

fn conflict_mode(params: &std::collections::BTreeMap<String, String>) -> &str {
    params.get("conflict").map(|s| s.as_str()).unwrap_or("rename")
}

fn unique_dest(dest: &Path) -> PathBuf {
    if !dest.exists() {
        return dest.to_path_buf();
    }
    let stem = dest
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = dest
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let dir = dest.parent().unwrap_or(Path::new("."));
    for n in 1..1000 {
        let cand = if ext.is_empty() {
            dir.join(format!("{} ({})", stem, n))
        } else {
            dir.join(format!("{} ({}).{}", stem, n, ext))
        };
        if !cand.exists() {
            return cand;
        }
    }
    dest.to_path_buf()
}

fn do_move(src: &Path, dest_dir: &Path, file_name: &Path, mode: &str, now: i64) -> Result<(PathBuf, bool), String> {
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let mut target = dest_dir.join(file_name);
    if target.exists() {
        match mode {
            "skip" => return Err("__skip__".into()),
            "replace" => {
                std::fs::remove_file(&target).map_err(|e| e.to_string())?;
                std::fs::rename(src, &target).map_err(|e| e.to_string())?;
                return Ok((target, false));
            }
            _ => target = unique_dest(&target), // rename
        }
    }
    std::fs::rename(src, &target)
        .or_else(|_| {
            std::fs::copy(src, &target).map_err(|e: std::io::Error| e.to_string())?;
            std::fs::remove_file(src).map_err(|e| e.to_string())
        })
        .map(|_| (target.clone(), false))
        .map_err(|e: String| e)?;
    let _ = now;
    Ok((target, false))
}

/// Apply one rule's actions to a file. Returns per-action summaries and undo info.
#[allow(clippy::too_many_arguments)]
fn apply_actions(
    rule: &Rule,
    path: &Path,
    dry_run: bool,
    cx: &Ctx,
) -> (Vec<String>, Outcome, Option<UndoInfo>, Option<PathBuf>, Vec<String>) {
    let mut summary = vec![];
    let mut undo = UndoInfo {
        move_from: None,
        move_to: None,
        copy_created: None,
        renamed_from: None,
        tags_before: None,
        restored_path: None,
    };
    let mut has_undo = false;
    // path the file started at, for undo; never rewritten by later actions
    undo.restored_path = Some(path.to_string_lossy().to_string());
    let mut cur = path.to_path_buf();
    let mut copies = vec![];
    let mut needs_confirm: Option<String> = None;

    for a in &rule.actions {
        let p = &a.params;
        match a.kind.as_str() {
            "move_to_folder" | "copy_to_folder" => {
                let dest_tpl = p.get("destination").cloned().unwrap_or_default();
                if dest_tpl.trim().is_empty() {
                    summary.push("Destination path cannot be empty".into());
                    return (summary, Outcome::Failed("Destination path cannot be empty".into()), Some(undo), Some(cur), copies);
                }
                let dest_dir = expand_path(&dest_tpl, &cur, cx.now);
                let mode = conflict_mode(p);
                if a.kind == "move_to_folder" {
                    if dry_run {
                        summary.push(format!("Move to {}", dest_dir.display()));
                        continue;
                    }
                    match do_move(&cur, &dest_dir, &Path::new(cur.file_name().unwrap_or_default()), mode, cx.now) {
                        Ok((target, _)) => {
                            summary.push(format!("Moved to {}", target.display()));
                            undo.move_from = Some(target.to_string_lossy().to_string());
                            undo.move_to = Some(cur.to_string_lossy().to_string());
                            has_undo = true;
                            cur = target;
                        }
                        Err(e) if e == "__skip__" => {
                            summary.push(format!("Skip — a file already exists at {}", dest_dir.join(cur.file_name().unwrap_or_default()).display()));
                            return (summary, Outcome::Skipped("a file already exists there".into()), None, Some(cur), copies);
                        }
                        Err(e) => {
                            summary.push(e.clone());
                            return (summary, Outcome::Failed(e), None, Some(cur), copies);
                        }
                    }
                } else {
                    let target = if dest_dir.join(cur.file_name().unwrap_or_default()).exists() {
                        match mode {
                            "skip" => {
                                summary.push(format!("Skip — file already exists in {}", dest_dir.display()));
                                return (summary, Outcome::Skipped("file already exists in destination".into()), None, Some(cur), copies);
                            }
                            "replace" => dest_dir.join(cur.file_name().unwrap_or_default()),
                            _ => unique_dest(&dest_dir.join(cur.file_name().unwrap_or_default())),
                        }
                    } else {
                        dest_dir.join(cur.file_name().unwrap_or_default())
                    };
                    if dry_run {
                        summary.push(format!("Copy to {}", target.display()));
                        continue;
                    }
                    let _ = std::fs::create_dir_all(&dest_dir);
                    match std::fs::copy(&cur, &target) {
                        Ok(_) => {
                            summary.push(format!("Copied to {}", target.display()));
                            undo.copy_created = Some(target.to_string_lossy().to_string());
                            has_undo = true;
                            copies.push(target.to_string_lossy().to_string());
                        }
                        Err(e) => {
                            summary.push(e.to_string());
                            return (summary, Outcome::Failed(e.to_string()), None, Some(cur), copies);
                        }
                    }
                }
            }
            "move_to_trash" => {
                if dry_run {
                    summary.push("Move to Trash".into());
                    continue;
                }
                let trash = shellexpand("~/.Trash");
                match do_move(&cur, Path::new(&trash), &Path::new(cur.file_name().unwrap_or_default()), "rename", cx.now) {
                    Ok((target, _)) => {
                        summary.push(format!("Moved to Trash ({})", target.display()));
                        undo.move_from = Some(target.to_string_lossy().to_string());
                        undo.move_to = Some(cur.to_string_lossy().to_string());
                        has_undo = true;
                        cur = target;
                    }
                    Err(e) => {
                        summary.push(e.clone());
                        return (summary, Outcome::Failed(e), None, Some(cur), copies);
                    }
                }
            }
            "delete" => {
                needs_confirm = Some("Permanently delete".into());
                if dry_run {
                    summary.push("Delete permanently".into());
                    continue;
                }
                let is_dir = cur.is_dir();
                let r = if is_dir {
                    std::fs::remove_dir_all(&cur)
                } else {
                    std::fs::remove_file(&cur)
                };
                match r {
                    Ok(_) => {
                        summary.push("Deleted permanently".into());
                        // irreversible like the original: applied, no undo
                        return (summary, Outcome::Applied, None, None, copies);
                    }
                    Err(e) => {
                        summary.push(e.to_string());
                        return (summary, Outcome::Failed(e.to_string()), None, Some(cur), copies);
                    }
                }
            }
            "rename" => {
                let tpl = p.get("pattern").cloned().unwrap_or_default();
                if tpl.trim().is_empty() {
                    let m = "Rename pattern cannot be empty".to_string();
                    summary.push(m.clone());
                    return (summary, Outcome::Failed(m), None, Some(cur), copies);
                }
                let mut new_name = expand_tokens(&tpl, &cur, cx.now);
                // original appends the original extension unless the pattern used {extension}
                if !tpl.contains("{extension}") && !tpl.contains("{ext}") {
                    let orig_ext = cur
                        .extension()
                        .map(|e| e.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let ends_with_ext = !orig_ext.is_empty()
                        && new_name.to_ascii_lowercase().ends_with(&format!(".{}", orig_ext.to_ascii_lowercase()));
                    if !ends_with_ext {
                        if !orig_ext.is_empty() {
                            new_name.push('.');
                            new_name.push_str(&orig_ext);
                        }
                    }
                }
                // optional clean_file_name param: kebab-case slug
                if p.get("clean_file_name").map(|v| v == "1").unwrap_or(false) {
                    new_name = clean_file_name(&new_name);
                }
                if new_name.contains('/') || new_name.is_empty() {
                    let m: String = "rename pattern produced an invalid filename".into();
                    summary.push(m.clone());
                    return (summary, Outcome::Failed(m), None, Some(cur), copies);
                }
                let dest = cur.with_file_name(&new_name);
                if dry_run {
                    summary.push(format!("Rename to {}", new_name));
                    continue;
                }
                let target = if dest.exists() { unique_dest(&dest) } else { dest };
                match std::fs::rename(&cur, &target) {
                    Ok(_) => {
                        summary.push(format!("Renamed to {}", target.file_name().unwrap_or_default().to_string_lossy()));
                        undo.renamed_from = Some(target.to_string_lossy().to_string());
                        has_undo = true;
                        cur = target;
                    }
                    Err(e) => {
                        summary.push(e.to_string());
                        return (summary, Outcome::Failed(e.to_string()), None, Some(cur), copies);
                    }
                }
            }
            "add_tag" | "remove_tag" => {
                let tags: Vec<String> = p
                    .get("tags")
                    .cloned()
                    .unwrap_or_default()
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if tags.is_empty() {
                    let m = "At least one tag is required".to_string();
                    summary.push(m.clone());
                    return (summary, Outcome::Failed(m), None, Some(cur), copies);
                }
                if undo.tags_before.is_none() {
                    undo.tags_before = Some(read_tags(&cur).join("\u{1}"));
                    has_undo = true;
                }
                if dry_run {
                    summary.push(format!("{} {:?}", if a.kind == "add_tag" { "Add tags" } else { "Remove tags" }, tags));
                    continue;
                }
                let mut cur_tags = read_tags(&cur);
                if a.kind == "add_tag" {
                    for t in tags {
                        if !cur_tags.contains(&t) {
                            cur_tags.push(t);
                        }
                    }
                } else {
                    // remove tags case-insensitively
                    let lower: Vec<String> = tags.iter().map(|t| t.to_ascii_lowercase()).collect();
                    cur_tags.retain(|t| !lower.contains(&t.to_ascii_lowercase()));
                }
                if let Err(e) = write_tags(&cur, &cur_tags) {
                    summary.push(e.clone());
                    return (summary, Outcome::Failed(e), None, Some(cur), copies);
                }
                summary.push(format!("Tags now: {}", cur_tags.join(", ")));
            }
            "set_color_label" => {
                let label = p.get("label").cloned().unwrap_or_default();
                if undo.tags_before.is_none() {
                    undo.tags_before = Some(read_tags(&cur).join("\u{1}"));
                    has_undo = true;
                }
                if dry_run {
                    summary.push(if label == "clear" { "Clear color label".into() } else { format!("Set color label to {}", label) });
                    continue;
                }
                let mut tags = read_tags(&cur);
                tags.retain(|t| {
                    let is_color = t.contains('\n')
                        && LABEL_INDEX.iter().any(|(n, i)| t.ends_with(&format!("\n{}", i)) || t.trim() == *n);
                    !is_color
                });
                if label != "clear" {
                    tags.push(format!("{}\n{}", capitalize(&label), color_index(&label)));
                }
                if let Err(e) = write_tags(&cur, &tags) {
                    summary.push(e.clone());
                    return (summary, Outcome::Failed(e), None, Some(cur), copies);
                }
                summary.push(if label == "clear" { "Cleared color label".into() } else { format!("Set color label to {}", label) });
            }
            "run_script" => {
                let script = p.get("script").cloned().unwrap_or_default();
                if dry_run {
                    summary.push("Would run bash script (skipped in Dry Run)".into());
                    continue;
                }
                // 60 s timeout
                match spawn_with_timeout("/bin/bash", &["-c", &script], &cur, 60.0) {
                    Ok(()) => summary.push("Ran script".into()),
                    Err(e) => {
                        summary.push(e.clone());
                        return (summary, Outcome::Failed(e), None, Some(cur), copies);
                    }
                }
            }
            "run_shortcut" => {
                let name = p.get("shortcut_name").cloned().unwrap_or_default();
                if name.is_empty() {
                    let m: String = "RunShortcut requires 'shortcut_name' param".into();
                    summary.push(m.clone());
                    return (summary, Outcome::Failed(m), None, Some(cur), copies);
                }
                if dry_run {
                    summary.push(format!("Would run shortcut {}", name));
                    continue;
                }
                // 60 s timeout
                let mut args: Vec<&str> = vec!["run", &name];
                let passes = p.get("pass_file").map(|v| v == "1").unwrap_or(false);
                let cur_s = cur.to_string_lossy().to_string();
                if passes {
                    args.push("--input-file");
                    args.push(&cur_s);
                }
                match spawn_with_timeout("/usr/bin/shortcuts", &args, Path::new(""), 60.0) {
                    Ok(()) => summary.push(format!("Ran shortcut {}", name)),
                    Err(e) => {
                        summary.push(e.clone());
                        return (summary, Outcome::Failed(e), None, Some(cur), copies);
                    }
                }
            }
            "compress" => {
                let dest_tpl = p.get("destination").cloned().unwrap_or_default();
                let name_tpl = p.get("archive_name").cloned().unwrap_or_default();
                let base = if name_tpl.trim().is_empty() {
                    format!("{}.zip", cur.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default())
                } else {
                    expand_tokens(&name_tpl, &cur, cx.now)
                };
                if base.len() > 255 {
                    let m: String = "Archive name is too long (maximum 255 bytes including .zip).".into();
                    summary.push(m.clone());
                    return (summary, Outcome::Failed(m), None, Some(cur), copies);
                }
                let dest_dir = if dest_tpl.trim().is_empty() {
                    cur.parent().unwrap_or(Path::new(".")).to_path_buf()
                } else {
                    expand_path(&dest_tpl, &cur, cx.now)
                };
                if dest_dir.starts_with(&cur) && cur.is_dir() {
                    let m: String = "Choose an archive destination outside the source folder.".into();
                    summary.push(m.clone());
                    return (summary, Outcome::Failed(m), None, Some(cur), copies);
                }
                let archive = unique_dest(&dest_dir.join(&base));
                if dry_run {
                    summary.push(format!("Compress to {}", archive.display()));
                    continue;
                }
                let _ = std::fs::create_dir_all(&dest_dir);
                let status = Command::new("/usr/bin/ditto")
                    .arg("-c")
                    .arg("-k")
                    .arg("--sequesterRsrc")
                    .arg("--keepParent")
                    .arg(&cur)
                    .arg(&archive)
                    .status();
                match status {
                    Ok(s) if s.success() => {
                        summary.push(format!("Compressed to {}", archive.display()));
                        undo.copy_created = Some(archive.to_string_lossy().to_string());
                        has_undo = true;
                        copies.push(archive.to_string_lossy().to_string());
                        if p.get("delete_source").map(|v| v == "1").unwrap_or(false) {
                            needs_confirm = Some("Permanently delete source after compression".into());
                            let del = if cur.is_dir() {
                                std::fs::remove_dir_all(&cur)
                            } else {
                                std::fs::remove_file(&cur)
                            };
                            match del {
                                Ok(_) => {
                                    summary.push("Source deleted after compression".into());
                                    cur = archive.clone();
                                }
                                Err(e) => {
                                    let m = format!("but the source could not be deleted: {}", e);
                                    summary.push(m.clone());
                                    return (summary, Outcome::NeedsConfirmation(m), Some(undo), Some(archive), copies);
                                }
                            }
                        }
                    }
                    Ok(s) => {
                        let m = format!("Could not create ZIP archive. The source was kept. (status {})", s.code().unwrap_or(-1));
                        summary.push(m.clone());
                        return (summary, Outcome::Failed(m), None, Some(cur), copies);
                    }
                    Err(e) => {
                        summary.push(e.to_string());
                        return (summary, Outcome::Failed(e.to_string()), None, Some(cur), copies);
                    }
                }
            }
            "uncompress" => {
                let is_zip = cur
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase() == "zip")
                    .unwrap_or(false);
                if !is_zip {
                    let m: String = "Only ZIP archives can be uncompressed right now.".into();
                    summary.push(m.clone());
                    return (summary, Outcome::Skipped("not a ZIP archive".into()), None, Some(cur), copies);
                }
                let out_dir = cur.with_file_name(format!(
                    "{}.riverrun-uncompress-{}",
                    cur.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                    format_ts(cx.now)
                ));
                if dry_run {
                    summary.push(format!("Uncompress to {}", out_dir.display()));
                    continue;
                }
                let status = Command::new("/usr/bin/ditto")
                    .arg("-x")
                    .arg("-k")
                    .arg(&cur)
                    .arg(&out_dir)
                    .status();
                match status {
                    Ok(s) if s.success() => {
                        // archives are built with --keepParent, so a single-file
                        // archive unpacks into one wrapper folder: flatten it
                        flatten_single_dir(&out_dir);
                        summary.push(format!("Uncompressed to {}", out_dir.display()));
                        undo.copy_created = Some(out_dir.to_string_lossy().to_string());
                        has_undo = true;
                        copies.push(out_dir.to_string_lossy().to_string());
                    }
                    Ok(s) => {
                        let m = format!("Could not uncompress ZIP archive (status {}).", s.code().unwrap_or(-1));
                        summary.push(m.clone());
                        return (summary, Outcome::Failed(m), None, Some(cur), copies);
                    }
                    Err(e) => {
                        summary.push(e.to_string());
                        return (summary, Outcome::Failed(e.to_string()), None, Some(cur), copies);
                    }
                }
            }
            "import_to_library" => {
                // library_type defaults to "music"
                let lib = p
                    .get("library_type")
                    .cloned()
                    .unwrap_or_else(|| "music".into());
                if !["photos", "music", "tv"].contains(&lib.as_str()) {
                    let m: String = "Import to Library requires a 'library_type' parameter".into();
                    summary.push(m.clone());
                    return (summary, Outcome::Failed(m), None, Some(cur), copies);
                }
                let playlist = p.get("target_playlist").cloned().unwrap_or_default();
                if dry_run {
                    summary.push(format!("Would import into {}", lib));
                    continue;
                }
                let app = match lib.as_str() {
                    "photos" => "Photos",
                    "music" => "Music",
                    _ => "TV",
                };
                // escape backslashes then quotes for AppleScript
                let esc = |v: &str| v.replace('\\', "\\\\").replace('"', "\\\"");
                let esc_path = esc(&cur.to_string_lossy());
                let script_body = if lib == "photos" {
                    if playlist.is_empty() {
                        format!("tell application \"Photos\" to import POSIX file \"{}\"", esc_path)
                    } else {
                        format!(
                            "tell application \"Photos\" to import POSIX file \"{}\" into album \"{}\"",
                            esc_path,
                            esc(&playlist)
                        )
                    }
                } else if playlist.is_empty() {
                    format!("tell application \"{}\" to add POSIX file \"{}\"", app, esc_path)
                } else {
                    format!(
                        "tell application \"{}\" to add POSIX file \"{}\" to playlist \"{}\"",
                        app,
                        esc_path,
                        esc(&playlist)
                    )
                };
                let _ = &script_body;
                let out = Command::new("/usr/bin/osascript")
                    .arg("-e")
                    .arg(&script_body)
                    .output();
                match out {
                    Ok(o) if o.status.success() => summary.push(format!("Imported into {}", app)),
                    Ok(o) => {
                        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                        let m = if err.contains("-1743") || err.contains("Not authorized") {
                            format!(
                                "macOS blocked Apple events to {}. Allow Riverrun under System Settings \u{2192} Privacy & Security \u{2192} Automation, then retry.",
                                app
                            )
                        } else {
                            format!("Import failed: {}", err)
                        };
                        summary.push(m.clone());
                        return (summary, Outcome::Failed(m), None, Some(cur), copies);
                    }
                    Err(e) => {
                        summary.push(e.to_string());
                        return (summary, Outcome::Failed(e.to_string()), None, Some(cur), copies);
                    }
                }
            }
            "open_application" | "pass_file_to_application" => {
                let app = p.get("application_path").cloned().unwrap_or_default();
                if app.trim().is_empty() {
                    let m = if a.kind == "open_application" {
                        "Open Application requires 'application_path' param".to_string()
                    } else {
                        "Application cannot be empty".to_string()
                    };
                    summary.push(m.clone());
                    return (summary, Outcome::Failed(m), None, Some(cur), copies);
                }
                if dry_run {
                    summary.push(format!("Would open {}", app));
                    continue;
                }
                let app_path = shellexpand(&app);
                if app_path.contains('/') && !Path::new(&app_path).exists() {
                    let m = format!("Application not found at {}", app);
                    summary.push(m.clone());
                    return (summary, Outcome::Failed(m), None, Some(cur), copies);
                }
                let passes_file = a.kind == "pass_file_to_application"
                    || p.get("pass_file").map(|v| v == "1").unwrap_or(false);
                let r = if passes_file {
                    Command::new("/usr/bin/open").arg("-a").arg(&app_path).arg(&cur).output()
                } else {
                    Command::new("/usr/bin/open").arg("-a").arg(&app_path).output()
                };
                match r {
                    Ok(o) if o.status.success() => summary.push(format!("Opened {}", app)),
                    Ok(o) => {
                        let m = format!("Application not found at {} ({})", app, String::from_utf8_lossy(&o.stderr).trim());
                        summary.push(m.clone());
                        return (summary, Outcome::Failed(m), None, Some(cur), copies);
                    }
                    Err(e) => {
                        summary.push(e.to_string());
                        return (summary, Outcome::Failed(e.to_string()), None, Some(cur), copies);
                    }
                }
            }
            _ => {}
        }
    }
    let outcome = if !needs_confirm.is_none() && dry_run {
        Outcome::NeedsConfirmation(needs_confirm.unwrap())
    } else if has_undo || !summary.is_empty() {
        Outcome::Applied
    } else {
        Outcome::Skipped("no actions configured".into())
    };
    let u = if has_undo { Some(undo) } else { None };
    (summary, outcome, u, Some(cur), copies)
}

/// If `dir` holds exactly one subdirectory, move its contents up one level.
fn flatten_single_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let entries: Vec<_> = entries.flatten().collect();
    if entries.len() != 1 || !entries[0].path().is_dir() {
        return;
    }
    let inner = entries[0].path();
    if let Ok(children) = std::fs::read_dir(&inner) {
        for c in children.flatten() {
            let from = c.path();
            let to = dir.join(c.file_name());
            let _ = std::fs::rename(&from, &to);
        }
    }
    let _ = std::fs::remove_dir(&inner);
}

/// Run a program with a wall-clock timeout (original: 60 s, poll + terminate).
fn spawn_with_timeout(
    prog: &str,
    args: &[&str],
    env_file: &Path,
    timeout_secs: f64,
) -> Result<(), String> {
    let mut child = Command::new(prog)
        .args(args)
        .env("RIVERRUN_FILE", env_file)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if status.success() {
                return Ok(());
            }
            return Err(format!("script exited with status {}", status.code().unwrap_or(-1)));
        }
        if start.elapsed().as_secs_f64() >= timeout_secs {
            let _ = child.kill();
            return Err(format!(
                "script timed out after {} s",
                timeout_secs as u64
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

const TERMINAL: &[&str] = &["move_to_folder", "move_to_trash", "delete", "compress", "rename"];

/// Run rules over a set of candidate files. `manual` allows rules with auto_run = false.
pub fn run_rules(
    store_rules: &[Rule],
    folder_root: &Path,
    files: &[PathBuf],
    batch_id: &str,
    dry_run: bool,
    manual: bool,
) -> Vec<RunResult> {
    let cx = Ctx { now: now_epoch() };
    let mut results = vec![];
    let mut queue: Vec<PathBuf> = files.to_vec();
    let mut seen_copies: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut idx = 0;
    while idx < queue.len() {
        let path = queue[idx].clone();
        idx += 1;
        let depth = depth_of(&path, folder_root);
        let mut stopped = false;
        for rule in store_rules {
            if stopped {
                break;
            }
            if !rule.enabled {
                continue;
            }
            if !manual && !rule.auto_run {
                continue;
            }
            if depth > rule.max_depth() as usize {
                continue;
            }
            let (matched, preview) = rule_matches(rule, &path, &cx);
            if !matched {
                continue;
            }
            if rule.actions.is_empty() {
                results.push(RunResult {
                    path: path.to_string_lossy().to_string(),
                    rule_id: rule.id.clone(),
                    rule_name: rule.name.clone(),
                    condition_preview: preview,
                    action_summary: vec!["No actions configured for this rule.".into()],
                    outcome: if dry_run {
                        Outcome::WouldSkip
                    } else {
                        Outcome::Skipped("no actions".into())
                    },
                    undo: None,
                    final_path: None,
                    copies: vec![],
                });
                continue;
            }
            let (summary, outcome, undo, final_path, copies) =
                apply_actions(rule, &path, dry_run, &cx);
            for c in &copies {
                if seen_copies.insert(c.clone()) {
                    queue.push(PathBuf::from(c));
                }
            }
            if !dry_run {
                // Stop later rules if the last action was terminal and the path changed.
                if let Some(fp) = &final_path {
                    if fp != &path
                        && rule
                            .actions
                            .last()
                            .map(|a| TERMINAL.contains(&a.kind.as_str()))
                            .unwrap_or(false)
                    {
                        stopped = true;
                    }
                } else {
                    stopped = true; // file deleted
                }
            }
            let outcome = if dry_run {
                match outcome {
                    Outcome::Applied => Outcome::WouldRun,
                    Outcome::Skipped(_) => Outcome::WouldSkip,
                    other => other,
                }
            } else {
                outcome
            };
            results.push(RunResult {
                path: path.to_string_lossy().to_string(),
                rule_id: rule.id.clone(),
                rule_name: rule.name.clone(),
                condition_preview: preview,
                action_summary: summary,
                outcome,
                undo,
                final_path: final_path.map(|p| p.to_string_lossy().to_string()),
                copies,
            });
        }
    }
    let _ = batch_id;
    results
}

// ---------- validation (RuleValidator parity) ----------

pub fn validate_rule(rule: &Rule) -> Vec<String> {
    let mut issues = vec![];
    if rule.name.trim().is_empty() {
        issues.push("Rule name cannot be empty".into());
    }
    for c in rule.all_conditions() {
        if c.value.trim().is_empty() {
            issues.push("Condition value cannot be empty".into());
        }
        if c.operator == "matches_regex" {
            if let Err(e) = regex::Regex::new(&c.value) {
                issues.push(format!("Regex pattern is invalid: {}", e));
            }
        }
        if !allowed_operators(&c.kind).contains(&c.operator.as_str()) {
            issues.push(format!(
                "{} does not support operator {}",
                kind_label(&c.kind),
                operator_label(&c.operator)
            ));
        }
    }
    for a in &rule.actions {
        let p = &a.params;
        match a.kind.as_str() {
            "move_to_folder" | "copy_to_folder" | "compress" => {
                let d = p.get("destination").cloned().unwrap_or_default();
                if a.kind != "compress" && d.trim().is_empty() {
                    issues.push("Destination path cannot be empty".into());
                }
                if !d.trim().is_empty() && !(d.starts_with('/') || d.starts_with("~/")) {
                    issues.push(format!(
                        "{}: destination must start with / or ~/ (got {})",
                        action_label(&a.kind),
                        d
                    ));
                }
            }
            "rename" => {
                let pat = p.get("pattern").cloned().unwrap_or_default();
                let t = pat.trim();
                if t.is_empty() {
                    issues.push("Rename pattern cannot be empty".into());
                } else if pat.contains('/') {
                    issues.push("Pattern contains '/' which is not allowed in filenames".into());
                } else if t.ends_with('.') || t.ends_with(' ') {
                    issues.push("Rename pattern cannot end with a dot or a space".into());
                } else if t == "." || t == ".." {
                    issues.push("Rename pattern cannot be '.' or '..'".into());
                }
            }
            "add_tag" | "remove_tag" => {
                if p.get("tags").map(|t| t.trim().is_empty()).unwrap_or(true) {
                    issues.push("At least one tag is required".into());
                }
            }
            "run_shortcut" => {
                if p.get("shortcut_name").map(|t| t.trim().is_empty()).unwrap_or(true) {
                    issues.push("RunShortcut requires 'shortcut_name' param".into());
                }
            }
            "open_application" | "pass_file_to_application" => {
                if p.get("application_path").map(|t| t.trim().is_empty()).unwrap_or(true) {
                    issues.push("Application cannot be empty".into());
                }
            }
            "import_to_library" => {
                if !p
                    .get("library_type")
                    .map(|t| ["photos", "music", "tv"].contains(&t.as_str()))
                    .unwrap_or(false)
                {
                    issues.push("Import to Library requires a 'library_type' parameter".into());
                }
            }
            _ => {}
        }
    }
    issues
}

// ---------- undo ----------

pub fn undo_entry(entry: &mut HistoryEntry) -> Result<String, String> {
    if entry.status != "applied" {
        return Err("This action is not currently applied.".into());
    }
    let Some(u) = &entry.undo else {
        return Err("This action cannot be undone.".into());
    };
    let mut msg = String::new();
    if let Some(restored) = &u.restored_path {
        let src = Path::new(&entry.result_path);
        let dest = Path::new(restored);
        if src.exists() && !dest.exists() {
            if let Some(parent) = dest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::rename(src, dest).map_err(|e| e.to_string())?;
            msg = format!("Restored {}", restored);
        } else if dest.exists() {
            msg = format!("Already at {}", restored);
        } else {
            return Err("The file no longer exists at its expected location.".into());
        }
    }
    if let Some(copy) = &u.copy_created {
        let cp = Path::new(copy);
        if cp.is_dir() {
            std::fs::remove_dir_all(cp).map_err(|e| e.to_string())?;
        } else if cp.exists() {
            std::fs::remove_file(cp).map_err(|e| e.to_string())?;
        }
        msg = format!("{}; removed {}", msg, copy);
    }
    if let Some(before) = &u.tags_before {
        if let Some(p) = &u.restored_path {
            let tags: Vec<String> = before
                .split('\u{1}')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect();
            write_tags(Path::new(p), &tags)?;
            msg = format!("{}; tags restored", msg);
        }
    }
    entry.status = "undone".into();
    Ok(msg)
}

// ---------- scope walk ----------

const EXCLUDED_SUFFIXES: &[&str] =
    &[".crdownload", ".download", ".part", ".opdownload", ".aria2"];
const EXCLUDED_PREFIXES: &[&str] = &[
    "._",
    "~$",
    ".com.google.chrome.",
    ".com.microsoft.edgemac.",
    ".com.brave.browser.",
    ".com.vivaldi.vivaldi.",
    ".com.operasoftware.opera.",
    ".org.chromium.chromium.",
];
const SYSTEM_NAMES: &[&str] = &[".ds_store", "desktop.db", ".documentrevisions-v100", ".trash"];

pub fn is_excluded(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if SYSTEM_NAMES.contains(&name.as_str()) {
        return true;
    }
    if EXCLUDED_SUFFIXES.iter().any(|suf| name.ends_with(suf)) {
        return true;
    }
    if EXCLUDED_PREFIXES.iter().any(|pre| name.starts_with(pre)) {
        return true;
    }
    // dotfiles are skipped unless they are iCloud placeholders
    name.starts_with('.') && !name.ends_with(".icloud")
}

/// A file still being written: no data blocks and a sibling ".part" file.
pub fn is_busy(path: &Path) -> bool {
    let md = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(_) => return false,
    };
    if !md.is_file() {
        return false;
    }
    let blocks = {
        use std::os::unix::fs::MetadataExt;
        md.blocks()
    };
    if blocks != 0 {
        return false;
    }
    let mut part = path.as_os_str().to_os_string();
    part.push(".part");
    Path::new(&part).exists()
}

pub fn walk(root: &Path, max_depth: u32) -> Vec<PathBuf> {
    let mut out = vec![];
    walk_inner(root, 0, max_depth, &mut out);
    out
}

fn walk_inner(dir: &Path, depth: u32, max_depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if is_excluded(&p) || is_busy(&p) {
            continue;
        }
        let is_symlink = e.file_type().map(|t| t.is_symlink()).unwrap_or(false);
        if p.is_dir() {
            // never follow symlinked folders: a cycle would scan forever
            if !is_symlink && depth < max_depth {
                walk_inner(&p, depth + 1, max_depth, out);
            }
        } else {
            out.push(p);
        }
    }
}

// ---------- self check ----------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_dates() {
        assert_eq!(parse_size("100 MB"), Some(100 * 1024 * 1024));
        assert_eq!(parse_size("1.5 kb"), Some(1536));
        assert_eq!(parse_size("10"), Some(10));
        assert_eq!(parse_size("-1"), Some(0));
        assert!(parse_ymd("2024-01-15").is_some());
        assert!(parse_ymd("15/01/2024").is_none());
        assert!(cutoff_epoch("30 days", 1_000_000).unwrap() < 1_000_000);
        assert!(cutoff_epoch("2 hours", 10_000).unwrap() == 10_000 - 7200);
        assert!(cutoff_epoch("bogus", 0).is_none());
        assert_eq!(epoch_to_ymd(0), "1970-01-01");
    }

    #[test]
    fn mandatory_optional_and_arrays() {
        assert_eq!(
            value_variants("zip, 7z; tar"),
            vec!["zip".to_string(), "7z".to_string(), "tar".to_string()]
        );
        assert_eq!(value_variants("zip"), vec!["zip".to_string()]);
        let mk = |k: &str, o: &str, v: &str| Condition {
            id: "c".into(),
            kind: k.into(),
            operator: o.into(),
            value: v.into(),
        };
        let cx = Ctx { now: 0 };
        let mut r = Rule::new("f", 0);
        r.mandatory = vec![mk("name", "starts_with", "Screenshot, Screen capture")];
        assert!(rule_matches(&r, Path::new("/x/Screen capture 1.png"), &cx).0);
        assert!(!rule_matches(&r, Path::new("/x/other.png"), &cx).0);
        // optional: at least one must match when present
        r.optional = vec![mk("extension", "is", "png")];
        assert!(rule_matches(&r, Path::new("/x/Screen capture 1.png"), &cx).0);
        // mandatory matched but no optional matched -> no match
        assert!(!rule_matches(&r, Path::new("/x/Screen capture 2.jpg"), &cx).0);
        // no optional set -> mandatory alone decides
        r.optional = vec![];
        assert!(rule_matches(&r, Path::new("/x/Screen capture 3.bmp"), &cx).0);
    }


    // ---------- end to end: real files, real actions ----------

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("riverrun-test-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mk(path: &Path, body: &str) {
        std::fs::write(path, body).unwrap();
    }

    fn one_rule(name: &str, cond: Condition, actions: Vec<Action>) -> Rule {
        let mut r = Rule::new("f", 0);
        r.name = name.into();
        r.mandatory = vec![cond];
        r.actions = actions;
        r
    }

    fn act(kind: &str, params: &[(&str, &str)]) -> Action {
        Action {
            id: new_id(),
            kind: kind.into(),
            params: params
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            position: 0,
        }
    }

    fn cond(kind: &str, op: &str, value: &str) -> Condition {
        Condition {
            id: new_id(),
            kind: kind.into(),
            operator: op.into(),
            value: value.into(),
        }
    }

    #[test]
    fn dry_run_changes_nothing_and_reports_would_run() {
        let dir = scratch("dry");
        let src = dir.join("Screenshot 1.png");
        mk(&src, "x");
        let dest = dir.join("out");
        let rule = one_rule(
            "move",
            cond("extension", "is", "png"),
            vec![act(
                "move_to_folder",
                &[("destination", dest.to_str().unwrap()), ("conflict", "rename")],
            )],
        );
        let files = walk(&dir, 0);
        let out = run_rules(&[rule], &dir, &files, "b", true, true);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].outcome, Outcome::WouldRun);
        assert!(src.exists(), "dry run must not move the file");
        assert!(!dest.exists(), "dry run must not create the destination");
    }

    #[test]
    fn move_then_undo_restores_the_original_path() {
        let dir = scratch("moveundo");
        let src = dir.join("a.pdf");
        mk(&src, "hello");
        let dest = dir.join("archive");
        let rule = one_rule(
            "move",
            cond("extension", "is", "pdf"),
            vec![act(
                "move_to_folder",
                &[("destination", dest.to_str().unwrap()), ("conflict", "rename")],
            )],
        );
        let files = walk(&dir, 0);
        let out = run_rules(&[rule], &dir, &files, "b", false, true);
        assert_eq!(out[0].outcome, Outcome::Applied);
        let moved = dest.join("a.pdf");
        assert!(moved.exists());
        assert!(!src.exists());

        let mut entry = HistoryEntry {
            id: new_id(),
            batch_id: "b".into(),
            rule_id: None,
            rule_name: "move".into(),
            action_kind: "move_to_folder".into(),
            original_path: src.to_string_lossy().to_string(),
            result_path: moved.to_string_lossy().to_string(),
            undo: out[0].undo.clone(),
            reversible: true,
            status: "applied".into(),
            message: None,
            created_at: now_secs(),
        };
        undo_entry(&mut entry).unwrap();
        assert!(src.exists(), "undo must put the file back");
        assert_eq!(entry.status, "undone");
    }

    #[test]
    fn rename_appends_extension_and_honours_clean_name() {
        let dir = scratch("rename");
        let src = dir.join("My Report v2.PDF");
        mk(&src, "x");
        let rule = one_rule(
            "rename",
            cond("extension", "is", "pdf"),
            vec![act("rename", &[("pattern", "final {name}")])],
        );
        let files = walk(&dir, 0);
        let out = run_rules(&[rule], &dir, &files, "b", false, true);
        assert_eq!(out[0].outcome, Outcome::Applied);
        assert!(dir.join("final My Report v2.pdf").exists(), "extension kept");
    }

    #[test]
    fn tags_and_color_labels_round_trip_through_finder_plist() {
        let dir = scratch("tags");
        let f = dir.join("note.txt");
        mk(&f, "x");
        write_tags(&f, &["receipt".into()]).unwrap();
        assert_eq!(read_tags(&f), vec!["receipt".to_string()]);

        let cx = Ctx { now: 0 };
        assert!(eval_condition(&cond("tags", "is", "receipt"), &f, &cx));
        assert!(!eval_condition(&cond("tags", "is", "invoice"), &f, &cx));

        // color label: red = index 6
        write_tags(&f, &["Red\n6".into()]).unwrap();
        assert!(eval_condition(&cond("color_label", "is", "red"), &f, &cx));
        assert!(!eval_condition(&cond("color_label", "is", "blue"), &f, &cx));

        // adding a tag keeps the label, removing a tag is case-insensitive
        let mut tags = read_tags(&f);
        tags.push("Tax".into());
        write_tags(&f, &tags).unwrap();
        assert!(eval_condition(&cond("tags", "is", "tax"), &f, &cx));
        assert!(eval_condition(&cond("color_label", "is", "red"), &f, &cx));
    }

    #[test]
    fn contents_and_size_conditions_read_real_files() {
        let dir = scratch("contents");
        let f = dir.join("invoice.txt");
        mk(&f, "Invoice #42 for ACME");
        let cx = Ctx { now: now_epoch() };
        assert!(eval_condition(&cond("contents", "contains", "acme"), &f, &cx));
        assert!(!eval_condition(&cond("contents", "contains", "zenith"), &f, &cx));
        assert!(eval_condition(&cond("size_bytes", "less_than", "1 kb"), &f, &cx));
        assert!(eval_condition(&cond("size_bytes", "greater_than", "1 kb"), &f, &cx) == false);
        assert!(eval_condition(&cond("date_modified", "within_last", "1 day"), &f, &cx));
        assert!(!eval_condition(&cond("date_modified", "older_than", "1 day"), &f, &cx));
    }

    #[test]
    fn conflict_skip_mode_leaves_both_files_alone() {
        let dir = scratch("conflict");
        let dest = dir.join("out");
        std::fs::create_dir_all(&dest).unwrap();
        let src = dir.join("dup.txt");
        mk(&src, "new");
        mk(&dest.join("dup.txt"), "old");
        let rule = one_rule(
            "copy",
            cond("extension", "is", "txt"),
            vec![act(
                "copy_to_folder",
                &[("destination", dest.to_str().unwrap()), ("conflict", "skip")],
            )],
        );
        let files = walk(&dir, 0);
        let out = run_rules(&[rule], &dir, &files, "b", false, true);
        assert!(matches!(out[0].outcome, Outcome::Skipped(_)));
        assert_eq!(std::fs::read_to_string(dest.join("dup.txt")).unwrap(), "old");
    }


    #[test]
    fn script_action_sees_the_matched_file() {
        let dir = scratch("script");
        let f = dir.join("hit.txt");
        mk(&f, "x");
        let out_file = dir.join("ran.txt");
        let rule = one_rule(
            "script",
            cond("extension", "is", "txt"),
            vec![act(
                "run_script",
                &[("script", &format!("echo \"$RIVERRUN_FILE\" > \"{}\"", out_file.display()))],
            )],
        );
        let files = walk(&dir, 0);
        let out = run_rules(&[rule], &dir, &files, "b", false, true);
        assert_eq!(out[0].outcome, Outcome::Applied, "{:?}", out[0].action_summary);
        let seen = std::fs::read_to_string(&out_file).unwrap();
        assert!(seen.trim().ends_with("hit.txt"), "script got {seen:?}");
    }

    #[test]
    fn script_dry_run_does_not_execute() {
        let dir = scratch("scriptdry");
        let f = dir.join("hit.txt");
        mk(&f, "x");
        let out_file = dir.join("ran.txt");
        let rule = one_rule(
            "script",
            cond("extension", "is", "txt"),
            vec![act(
                "run_script",
                &[("script", &format!("echo x > \"{}\"", out_file.display()))],
            )],
        );
        let files = walk(&dir, 0);
        let out = run_rules(&[rule], &dir, &files, "b", true, true);
        assert_eq!(out[0].outcome, Outcome::WouldRun);
        assert!(!out_file.exists(), "dry run must not run scripts");
    }

    #[test]
    fn compress_then_uncompress_round_trip() {
        let dir = scratch("zip");
        let f = dir.join("report.txt");
        mk(&f, "payload");
        let rule = one_rule(
            "zip",
            cond("extension", "is", "txt"),
            vec![act("compress", &[("archive_name", "{name}.zip")])],
        );
        let files = walk(&dir, 0);
        let out = run_rules(&[rule], &dir, &files, "b", false, true);
        assert_eq!(out[0].outcome, Outcome::Applied, "{:?}", out[0].action_summary);
        let zip = dir.join("report.zip");
        assert!(zip.exists(), "archive created next to the source");
        assert!(f.exists(), "source kept when delete_source is off");

        let unzip_rule = one_rule(
            "unzip",
            cond("extension", "is", "zip"),
            vec![act("uncompress", &[])],
        );
        let files = walk(&dir, 0);
        let out = run_rules(&[unzip_rule], &dir, &files, "b", false, true);
        assert_eq!(out[0].outcome, Outcome::Applied, "{:?}", out[0].action_summary);
        let extracted = out[0]
            .copies
            .iter()
            .find(|p| p.contains("riverrun-uncompress"))
            .expect("extraction folder");
        assert!(Path::new(extracted).join("report.txt").exists());
    }

    #[test]
    fn tag_actions_write_finder_tags() {
        let dir = scratch("tagact");
        let f = dir.join("a.txt");
        mk(&f, "x");
        let rule = one_rule(
            "tag",
            cond("extension", "is", "txt"),
            vec![
                act("add_tag", &[("tags", "receipt, tax")]),
                act("set_color_label", &[("label", "green")]),
            ],
        );
        let files = walk(&dir, 0);
        let out = run_rules(&[rule], &dir, &files, "b", false, true);
        assert_eq!(out[0].outcome, Outcome::Applied);
        let tags = read_tags(&f);
        assert!(tags.iter().any(|t| t == "receipt"), "tags = {tags:?}");
        assert!(tags.iter().any(|t| t == "tax"), "tags = {tags:?}");
        assert!(
            tags.iter().any(|t| t.starts_with("Green")),
            "color label missing: {tags:?}"
        );
    }


    // ---------- action matrix: every action kind, real files ----------

    fn hist(r: &RunResult, orig: &Path) -> HistoryEntry {
        HistoryEntry {
            id: new_id(),
            batch_id: "b".into(),
            rule_id: Some(r.rule_id.clone()),
            rule_name: r.rule_name.clone(),
            action_kind: r.action_summary.first().cloned().unwrap_or_default(),
            original_path: orig.to_string_lossy().to_string(),
            result_path: r.final_path.clone().unwrap_or_default(),
            undo: r.undo.clone(),
            reversible: r.undo.is_some(),
            status: r.outcome.status().into(),
            message: r.action_summary.first().cloned(),
            created_at: now_secs(),
        }
    }

    fn run_one(rule: Rule, dir: &Path, file: &Path) -> RunResult {
        let files = vec![file.to_path_buf()];
        let mut out = run_rules(&[rule], dir, &files, "b", false, true);
        assert_eq!(out.len(), 1, "expected exactly one result");
        out.remove(0)
    }

    #[test]
    fn same_field_conditions_are_any_of_not_all_of() {
        let dir = scratch("any-of");
        let stl = dir.join("part.stl");
        mk(&stl, "x");
        let mut rule = one_rule("3d", cond("extension", "is", ".stl"), vec![act("move_to_folder", &[("destination", dir.join("out").to_str().unwrap())])]);
        // the shape the old build saved: one row per extension
        rule.mandatory = vec![
            cond("extension", "is", ".stl"),
            cond("extension", "is", ".3mf"),
            cond("extension", "is", ".step"),
        ];
        let cx = Ctx { now: now_epoch() };
        let (matched, preview) = rule_matches(&rule, &stl, &cx);
        assert!(matched, "three extension rows must match .stl: {preview:?}");
        assert!(
            preview[0].0.to_uppercase().starts_with("ANY EXTENSION"),
            "preview should say any-of: {preview:?}"
        );
        // different fields still have to all match
        rule.mandatory.push(cond("name", "contains", "nomatch"));
        let (matched, _) = rule_matches(&rule, &stl, &cx);
        assert!(!matched, "a different field must still be required");
    }

    #[test]
    fn action_move_copy_rename_trash_delete() {
        let dir = scratch("matrix-paths");
        let dest = dir.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        // --- move + undo
        let src = dir.join("m.txt");
        mk(&src, "payload");
        let r = run_one(
            one_rule(
                "move",
                cond("extension", "is", "txt"),
                vec![act("move_to_folder", &[("destination", dest.to_str().unwrap())])],
            ),
            &dir,
            &src,
        );
        assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
        let moved = dest.join("m.txt");
        assert!(moved.exists() && !src.exists());
        let mut h = hist(&r, &src);
        undo_entry(&mut h).unwrap();
        assert!(src.exists(), "move undo restores source");
        assert!(!moved.exists());

        // --- copy + undo
        let src = dir.join("c.txt");
        mk(&src, "payload");
        let r = run_one(
            one_rule(
                "copy",
                cond("extension", "is", "txt"),
                vec![act("copy_to_folder", &[("destination", dest.to_str().unwrap())])],
            ),
            &dir,
            &src,
        );
        assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
        let copied = dest.join("c.txt");
        assert!(copied.exists() && src.exists(), "copy leaves the source alone");
        let mut h = hist(&r, &src);
        undo_entry(&mut h).unwrap();
        assert!(!copied.exists(), "copy undo removes the copy");
        assert!(src.exists());

        // --- rename + undo
        let src = dir.join("r.txt");
        mk(&src, "payload");
        let r = run_one(
            one_rule(
                "rename",
                cond("extension", "is", "txt"),
                vec![act("rename", &[("pattern", "renamed")])],
            ),
            &dir,
            &src,
        );
        assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
        let renamed = dir.join("renamed.txt");
        assert!(renamed.exists() && !src.exists(), "rename keeps extension");
        let mut h = hist(&r, &src);
        undo_entry(&mut h).unwrap();
        assert!(src.exists() && !renamed.exists());

        // --- trash + undo
        let src = dir.join(format!("trash-{}.txt", std::process::id()));
        mk(&src, "payload");
        let r = run_one(
            one_rule(
                "trash",
                cond("extension", "is", "txt"),
                vec![act("move_to_trash", &[])],
            ),
            &dir,
            &src,
        );
        assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
        assert!(!src.exists(), "trash removes the file from the folder");
        let trashed = r.final_path.clone().unwrap();
        assert!(Path::new(&trashed).exists(), "file sits in ~/.Trash");
        let mut h = hist(&r, &src);
        undo_entry(&mut h).unwrap();
        assert!(src.exists(), "trash undo restores the file");
        assert!(!Path::new(&trashed).exists());

        // --- delete (no undo, by design)
        let src = dir.join("gone.txt");
        mk(&src, "payload");
        let r = run_one(
            one_rule(
                "delete",
                cond("extension", "is", "txt"),
                vec![act("delete", &[])],
            ),
            &dir,
            &src,
        );
        assert_eq!(r.outcome, Outcome::Applied);
        assert!(!src.exists(), "delete removes the file");
        let mut h = hist(&r, &src);
        assert!(!h.reversible, "delete is advertised as permanent");
        assert!(undo_entry(&mut h).is_err());
    }

    #[test]
    fn action_tags_labels_and_their_undo() {
        let dir = scratch("matrix-tags");
        let src = dir.join("t.txt");
        mk(&src, "x");

        let r = run_one(
            one_rule(
                "tag",
                cond("extension", "is", "txt"),
                vec![
                    act("add_tag", &[("tags", "receipt")]),
                    act("set_color_label", &[("label", "green")]),
                ],
            ),
            &dir,
            &src,
        );
        assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
        let tags = read_tags(&src);
        assert!(tags.iter().any(|t| t == "receipt"), "{tags:?}");
        assert!(tags.iter().any(|t| t.starts_with("Green")), "{tags:?}");

        let mut h = hist(&r, &src);
        undo_entry(&mut h).unwrap();
        let tags = read_tags(&src);
        assert!(!tags.iter().any(|t| t == "receipt"), "undo drops the tag: {tags:?}");
        assert!(!tags.iter().any(|t| t.starts_with("Green")), "undo drops the label: {tags:?}");

        // remove_tag
        write_tags(&src, &["keep".into(), "drop".into(), "Red\n6".into()]).unwrap();
        let r = run_one(
            one_rule(
                "untag",
                cond("extension", "is", "txt"),
                vec![act("remove_tag", &[("tags", "drop")])],
            ),
            &dir,
            &src,
        );
        assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
        let tags = read_tags(&src);
        assert!(!tags.iter().any(|t| t == "drop"), "{tags:?}");
        assert!(tags.iter().any(|t| t == "keep"), "{tags:?}");
        assert!(tags.iter().any(|t| t == "Red\n6"), "label survives a tag removal: {tags:?}");

        let mut h = hist(&r, &src);
        undo_entry(&mut h).unwrap();
        let tags = read_tags(&src);
        assert!(tags.iter().any(|t| t == "drop"), "undo puts the tag back: {tags:?}");
    }

    #[test]
    fn action_script_and_shortcut() {
        let dir = scratch("matrix-cmd");
        let src = dir.join("s.txt");
        mk(&src, "x");
        let proof = dir.join("proof.txt");
        let r = run_one(
            one_rule(
                "script",
                cond("extension", "is", "txt"),
                vec![act(
                    "run_script",
                    &[("script", &format!("printf %s \"$RIVERRUN_FILE\" > {}", proof.display()))],
                )],
            ),
            &dir,
            &src,
        );
        assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
        assert!(std::fs::read_to_string(&proof).unwrap().ends_with("s.txt"));

        // a shortcut that does not exist must fail loudly, not silently pass
        let r = run_one(
            one_rule(
                "shortcut",
                cond("extension", "is", "txt"),
                vec![act("run_shortcut", &[("shortcut_name", "Riverrun Nope Shortcut")])],
            ),
            &dir,
            &src,
        );
        assert!(
            matches!(r.outcome, Outcome::Failed(_)),
            "missing shortcut should fail: {:?}",
            r.outcome
        );
    }

    #[test]
    fn action_zip_unzip_and_undo() {
        let dir = scratch("matrix-zip");
        let src = dir.join("doc.txt");
        mk(&src, "payload");
        let r = run_one(
            one_rule(
                "zip",
                cond("extension", "is", "txt"),
                vec![act("compress", &[("archive_name", "{name}.zip")])],
            ),
            &dir,
            &src,
        );
        assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
        let zip = dir.join("doc.zip");
        assert!(zip.exists() && src.exists());
        let mut h = hist(&r, &src);
        undo_entry(&mut h).unwrap();
        assert!(!zip.exists(), "undo removes the archive");
        assert!(src.exists());

        // rebuild the zip, then unzip it
        let _ = std::fs::remove_file(&zip);
        let _ = std::process::Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(&src)
            .arg(&zip)
            .status();
        let r = run_one(
            one_rule(
                "unzip",
                cond("extension", "is", "zip"),
                vec![act("uncompress", &[])],
            ),
            &dir,
            &zip,
        );
        assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
        let out_dir = r
            .copies
            .iter()
            .find(|p| p.contains("riverrun-uncompress"))
            .expect("extraction folder")
            .clone();
        assert!(Path::new(&out_dir).join("doc.txt").exists(), "file extracted flat");
        let mut h = hist(&r, &zip);
        undo_entry(&mut h).unwrap();
        assert!(!Path::new(&out_dir).exists(), "undo removes the extracted folder");
    }

    #[test]
    fn action_import_and_open_report_real_errors() {
        let dir = scratch("matrix-ext");
        let src = dir.join("x.txt");
        mk(&src, "x");

        let r = run_one(
            one_rule(
                "import",
                cond("extension", "is", "txt"),
                vec![act("import_to_library", &[("library_type", "music"), ("target_playlist", "Riverrun Test")])],
            ),
            &dir,
            &src,
        );
        // Music is either not running or rejects the file: either way we want a
        // definite answer, never a silent "applied".
        assert!(
            matches!(r.outcome, Outcome::Applied | Outcome::Failed(_)),
            "{:?}",
            r.outcome
        );
        if let Outcome::Failed(m) = &r.outcome {
            let low = m.to_lowercase();
            assert!(
                low.contains("import") || low.contains("automation"),
                "failure must explain itself: {m}"
            );
        }

        let r = run_one(
            one_rule(
                "open",
                cond("extension", "is", "txt"),
                vec![act("open_application", &[("application_path", "/Applications/Nope.app")])],
            ),
            &dir,
            &src,
        );
        match r.outcome {
            Outcome::Failed(m) => assert!(m.contains("not found"), "{m}"),
            other => panic!("missing app should fail, got {other:?}"),
        }

        // a real path that is not an app must surface open(1)'s complaint
        let r = run_one(
            one_rule(
                "open2",
                cond("extension", "is", "txt"),
                vec![act("open_application", &[("application_path", "/bin/ls")])],
            ),
            &dir,
            &src,
        );
        match r.outcome {
            Outcome::Failed(m) => assert!(!m.is_empty(), "message from open(1) kept"),
            other => panic!("non-app path should fail, got {other:?}"),
        }

        // pass_file_to_application builds the same command, with the file attached
        let r = run_one(
            one_rule(
                "pass",
                cond("extension", "is", "txt"),
                vec![act(
                    "pass_file_to_application",
                    &[("application_path", "/Applications/Nope.app")],
                )],
            ),
            &dir,
            &src,
        );
        match r.outcome {
            Outcome::Failed(m) => assert!(m.contains("not found"), "{m}"),
            other => panic!("missing app should fail, got {other:?}"),
        }
    }

    #[test]
    fn pipeline_move_then_rename_then_tag_undoes_cleanly() {
        let dir = scratch("matrix-pipeline");
        let dest = dir.join("out");
        std::fs::create_dir_all(&dest).unwrap();
        let src = dir.join("Report Final.txt");
        mk(&src, "payload");
        let r = run_one(
            one_rule(
                "pipeline",
                cond("extension", "is", "txt"),
                vec![
                    act("move_to_folder", &[("destination", dest.to_str().unwrap())]),
                    act("rename", &[("pattern", "quarterly-report")]),
                    act("add_tag", &[("tags", "finance")]),
                ],
            ),
            &dir,
            &src,
        );
        assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
        let final_path = dir.join("out/quarterly-report.txt");
        assert!(final_path.exists(), "moved + renamed: {:?}", r.final_path);
        assert!(read_tags(&final_path).iter().any(|t| t == "finance"));

        let mut h = hist(&r, &src);
        undo_entry(&mut h).unwrap();
        assert!(src.exists(), "undo returns the file to its original name and folder");
        assert!(!final_path.exists());
        assert!(
            !read_tags(&src).iter().any(|t| t == "finance"),
            "undo also reverts the tag"
        );
    }

    #[test]
    fn walk_skips_dotfiles_partials_and_respects_depth() {
        let dir = scratch("walk");
        mk(&dir.join("keep.txt"), "x");
        mk(&dir.join(".hidden"), "x");
        mk(&dir.join("movie.mp4.part"), "x");
        let sub = dir.join("sub");
        std::fs::create_dir_all(sub.join("deeper")).unwrap();
        mk(&sub.join("one.txt"), "x");
        mk(&sub.join("deeper/two.txt"), "x");

        let shallow = walk(&dir, 0);
        assert_eq!(shallow.len(), 1, "depth 0 sees only the root file");
        let deep = walk(&dir, u32::MAX);
        assert_eq!(deep.len(), 3, "all levels, still without dotfiles/partials");
    }

    #[test]
    fn validator_rejects_the_things_the_ui_promises() {
        let mut rule = Rule::new("f", 0);
        rule.name = "".into();
        rule.actions = vec![
            act("move_to_folder", &[("destination", "")]),
            act("rename", &[("pattern", "bad/name")]),
            act("add_tag", &[("tags", " ")]),
            act("run_shortcut", &[("shortcut_name", "")]),
            act("import_to_library", &[("library_type", "podcasts")]),
        ];
        let issues = validate_rule(&rule);
        assert!(issues.iter().any(|i| i.contains("Rule name")));
        assert!(issues.iter().any(|i| i.contains("Destination path")));
        assert!(issues.iter().any(|i| i.contains("'/'")));
        assert!(issues.iter().any(|i| i.contains("tag")));
        assert!(issues.iter().any(|i| i.contains("shortcut_name")));
        assert!(issues.iter().any(|i| i.contains("library_type")));

        let mut ok = Rule::new("f", 0);
        ok.name = "fine".into();
        ok.actions = vec![act(
            "move_to_folder",
            &[("destination", "~/Archive"), ("conflict", "rename")],
        )];
        assert!(validate_rule(&ok).is_empty());
    }

    #[test]
    fn tokens() {
        let p = Path::new("/tmp/report.pdf");
        let s = expand_tokens("{name}-{current_date}.{extension}", p, 0);
        assert_eq!(s, "report-1970-01-01.pdf");
        let s2 = expand_tokens("{name}-{timestamp}.zip", p, 0);
        assert_eq!(s2, "report-1970-01-01_00-00-00.zip");
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}