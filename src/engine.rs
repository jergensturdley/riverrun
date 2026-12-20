// Condition evaluation, action execution, dry run and undo.
// Semantics are documented in docs/mechanics.md.

use crate::model::*;
use std::collections::{HashSet, VecDeque};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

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
    if !v.is_finite() {
        return None;
    }
    let mult = match unit.trim_end_matches(['b', ' ']).trim() {
        "" | "byte" | "bytes" => 1.0,
        "k" | "kb" => 1024.0,
        "m" | "mb" => 1048576.0,
        "g" | "gb" => 1073741824.0,
        _ => return None,
    };
    let scaled = v * mult;
    if !scaled.is_finite() {
        return None;
    }
    if scaled < 0.0 {
        Some(0)
    } else {
        Some(scaled as u64)
    }
}

fn parse_ymd(s: &str) -> Option<i64> {
    // yyyy-MM-dd -> epoch of that day's local midnight
    let s = s.trim();
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let y: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    let d: i64 = parts[2].parse().ok()?;
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let days = days_from_civil(y, m, d);
    if civil_from_days(days) != (y, m, d) {
        return None;
    }
    let utc = days.checked_mul(86400)?;
    Some(utc - utc_offset(utc))
}

/// Seconds east of UTC in effect at `epoch`.
fn utc_offset(epoch: i64) -> i64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::localtime_r(&epoch, &mut tm) };
    if ok.is_null() {
        0
    } else {
        tm.tm_gmtoff
    }
}

/// Shift an epoch so the UTC calendar helpers below produce local dates and times.
pub fn local(epoch: i64) -> i64 {
    epoch + utc_offset(epoch)
}

/// Seconds since the epoch at which the next local day starts.
pub fn tomorrow(now: u64) -> u64 {
    now + 86_400 - local(now as i64).rem_euclid(86_400) as u64
}

/// "14:02" for today, otherwise "Yesterday 14:02", "Tomorrow 00:00" or "2026-03-09 14:02".
pub fn friendly_time(epoch: u64, now: u64) -> String {
    let (t, n) = (local(epoch as i64), local(now as i64));
    let clock = format!("{:02}:{:02}", t.rem_euclid(86_400) / 3600, t.rem_euclid(3600) / 60);
    match t.div_euclid(86_400) - n.div_euclid(86_400) {
        0 => clock,
        -1 => format!("Yesterday {}", clock),
        1 => format!("Tomorrow {}", clock),
        _ => format!("{} {}", format_ts(t).split('_').next().unwrap_or(""), clock),
    }
}

/// Last part of a path.
pub fn file_name(p: &str) -> String {
    p.rsplit('/').find(|x| !x.is_empty()).unwrap_or(p).to_string()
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
    let n: i64 = it.next()?.parse().ok().filter(|n| *n >= 0)?;
    let unit = it.next().unwrap_or("").trim_end_matches('s');
    if it.next().is_some() {
        return None;
    }
    let secs = match unit {
        "min" | "minute" => 60,
        "hour" => 3600,
        "day" => 86400,
        "week" => 7 * 86400,
        "month" => 30 * 86400,
        "year" => 365 * 86400,
        _ => return None,
    };
    now.checked_sub(n.checked_mul(secs)?)
}

pub fn epoch_to_ymd(epoch: i64) -> String {
    let days = epoch.div_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

fn file_epoch(path: &Path, m: &std::fs::Metadata, which: &str) -> Option<i64> {
    if which == "date_added" {
        if let Some(ns) = added_ns(path) {
            return Some(ns / 1_000_000_000);
        }
    }
    let t = match which {
        "date_modified" => m.modified().ok(),
        "created_at" | "date_added" => m.created().ok().or_else(|| m.modified().ok()),
        _ => None,
    }?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

fn c_path(path: &Path) -> Option<std::ffi::CString> {
    std::ffi::CString::new(path.as_os_str().as_bytes()).ok()
}

/// When the file landed in its current folder (Finder's "Date Added"). None where
/// the filesystem doesn't record it.
fn added_ns(path: &Path) -> Option<i64> {
    #[repr(C, packed(4))]
    struct Reply {
        len: u32,
        added: libc::timespec,
    }
    let c = c_path(path)?;
    let mut want: libc::attrlist = unsafe { std::mem::zeroed() };
    want.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    want.commonattr = libc::ATTR_CMN_ADDEDTIME;
    let mut reply: Reply = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::getattrlist(
            c.as_ptr(),
            (&mut want as *mut libc::attrlist).cast(),
            (&mut reply as *mut Reply).cast(),
            std::mem::size_of::<Reply>(),
            0,
        )
    };
    let (len, t) = (reply.len as usize, reply.added);
    (rc == 0 && len >= std::mem::size_of::<Reply>() && t.tv_sec > 0)
        .then(|| t.tv_sec * 1_000_000_000 + t.tv_nsec)
}

pub fn mtime_ns(m: &std::fs::Metadata) -> i64 {
    m.mtime() * 1_000_000_000 + m.mtime_nsec()
}

/// Latest moment this file could have become news for its folder: added to it, or written.
pub fn arrived_ns(path: &Path, m: &std::fs::Metadata) -> i64 {
    let added = added_ns(path).unwrap_or(m.ctime() * 1_000_000_000 + m.ctime_nsec());
    added.max(mtime_ns(m))
}

// ---------- token expansion ----------

pub fn expand_tokens(tpl: &str, file: &Path, now: i64) -> String {
    let now = local(now);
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
        .and_then(|m| file_epoch(file, m, "created_at"))
        .map(local)
        .map(epoch_to_ymd)
        .unwrap_or_else(|| format!("{}-{}-{}", y, m, d));
    let date_modified = md
        .as_ref()
        .and_then(|m| file_epoch(file, m, "date_modified"))
        .map(local)
        .map(epoch_to_ymd)
        .unwrap_or_else(|| format!("{}-{}-{}", y, m, d));
    // {fyear}/{fmonth}/{fday}: file creation date;
    // {year}/{month}/{day}: current date — both used in destination patterns
    let fc_date = md
        .as_ref()
        .and_then(|m| file_epoch(file, m, "created_at"))
        .map(local)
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

// ---------- extended attributes ----------

const XATTR_TAGS: &str = "com.apple.metadata:_kMDItemUserTags";
const XATTR_WHERE_FROM: &str = "com.apple.metadata:kMDItemWhereFroms";

fn get_xattr(path: &Path, name: &str) -> Option<Vec<u8>> {
    let (p, n) = (c_path(path)?, std::ffi::CString::new(name).ok()?);
    let len = unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), std::ptr::null_mut(), 0, 0, 0) };
    if len <= 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    let got = unsafe {
        libc::getxattr(p.as_ptr(), n.as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, 0)
    };
    if got < 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

/// Strings of a plist-array xattr, the format Finder uses for tags and download sources.
fn xattr_strings(path: &Path, name: &str) -> Vec<String> {
    let Some(bytes) = get_xattr(path, name) else {
        return vec![];
    };
    let xml = if bytes.starts_with(b"bplist") {
        match plist_convert(&bytes, "xml1") {
            Some(x) => x,
            None => return vec![],
        }
    } else {
        bytes
    };
    let xml = String::from_utf8_lossy(&xml).to_string();
    let mut out = vec![];
    let mut rest = xml.as_str();
    while let Some(a) = rest.find("<string>") {
        let Some(b) = rest[a..].find("</string>") else {
            break;
        };
        out.push(xml_unescape(&rest[a + 8..a + b]));
        rest = &rest[a + b + 9..];
    }
    out
}

fn quarantine_app(path: &Path) -> Option<String> {
    let raw = get_xattr(path, "com.apple.quarantine")?;
    // format: "flag;timestamp;app-bundle-or-path;uuid"
    String::from_utf8_lossy(&raw)
        .split(';')
        .nth(2)
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
}

// ---------- subprocesses ----------

/// Run a helper to completion, or kill its whole process group after `secs`.
/// Nothing the watcher starts may block it forever.
fn run(cmd: &mut Command, secs: u64) -> Result<Output, String> {
    use std::os::unix::process::CommandExt;
    let child = cmd
        .stdin(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| e.to_string())?;
    let pid = child.id() as i32;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(child.wait_with_output()));
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(out) => out.map_err(|e| e.to_string()),
        Err(_) => {
            if pid > 0 {
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
            Err(format!("timed out after {} s", secs))
        }
    }
}

fn run_captured(cmd: &mut Command, secs: u64) -> Result<Output, String> {
    run(cmd.stdout(Stdio::piped()).stderr(Stdio::piped()), secs)
}

/// Files some process currently has open for writing, as (device, inode).
/// Best effort: an lsof failure reads as "nothing is open".
pub fn open_for_writing(paths: &[PathBuf]) -> HashSet<(u64, u64)> {
    let mut busy = HashSet::new();
    for chunk in paths.chunks(200) {
        let mut cmd = Command::new("/usr/sbin/lsof");
        cmd.args(["-nP", "-F", "aDi", "--"]).args(chunk);
        let Ok(out) = run_captured(&mut cmd, 20) else {
            continue;
        };
        let (mut writing, mut dev) = (false, 0);
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            match line.split_at_checked(1) {
                Some(("a", mode)) => writing = matches!(mode, "w" | "u"),
                Some(("D", d)) => {
                    dev = u64::from_str_radix(d.trim_start_matches("0x"), 16).unwrap_or(0)
                }
                Some(("i", ino)) if writing => {
                    busy.insert((dev, ino.parse().unwrap_or(0)));
                }
                _ => {}
            }
        }
    }
    busy
}

// ---------- text extraction for `contents` ----------

/// Text of a file, or None when it has none we can read.
fn file_text(path: &Path, ext: &str) -> Option<String> {
    let text = match ext {
        "pdf" => {
            const JXA: &str = "ObjC.import('PDFKit'); function run(a) { \
                const d = $.PDFDocument.alloc.initWithURL($.NSURL.fileURLWithPath(a[0])); \
                return d.isNil() ? '' : ObjC.unwrap(d.string) || '' }";
            let mut cmd = Command::new("/usr/bin/osascript");
            cmd.args(["-l", "JavaScript", "-e", JXA]).arg(path);
            stdout_text(&mut cmd)?
        }
        "doc" | "docx" | "rtf" | "odt" | "webarchive" => {
            let mut cmd = Command::new("/usr/bin/textutil");
            cmd.args(["-convert", "txt", "-stdout"]).arg(path);
            stdout_text(&mut cmd)?
        }
        "xlsx" | "pptx" => {
            let mut cmd = Command::new("/usr/bin/unzip");
            cmd.arg("-p").arg(path).args(["xl/sharedStrings.xml", "ppt/slides/*.xml"]);
            let xml = stdout_text(&mut cmd)?;
            static TAG_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
            let re = TAG_RE.get_or_init(|| regex::Regex::new("<[^>]+>").expect("valid regex"));
            xml_unescape(&re.replace_all(&xml, " "))
        }
        _ => {
            use std::io::Read;
            const MAX_TEXT: u64 = 100 * 1024 * 1024;
            let mut f = std::fs::File::open(path).ok()?;
            let mut bytes = vec![0u8; 8192];
            let n = f.read(&mut bytes).ok()?;
            bytes.truncate(n);
            if bytes.contains(&0) {
                return None; // binary
            }
            f.take(MAX_TEXT.saturating_sub(bytes.len() as u64))
                .read_to_end(&mut bytes)
                .ok()?;
            return Some(String::from_utf8_lossy(&bytes).into_owned());
        }
    };
    (!text.trim().is_empty()).then_some(text)
}

fn stdout_text(cmd: &mut Command) -> Option<String> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    const MAX_EXTRACTED: u64 = 32 * 1024 * 1024;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let pid = child.id() as i32;
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(MAX_EXTRACTED).read_to_end(&mut buf);
        // stop the helper if it still had more to emit beyond the cap
        let _ = child.kill();
        let _ = child.wait();
        let _ = tx.send(buf);
    });
    match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(buf) => Some(String::from_utf8_lossy(&buf).into_owned()),
        Err(_) => {
            if pid > 0 {
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
            None
        }
    }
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

/// "is not a, b" has to exclude both; every other operator needs just one hit.
fn is_negative(op: &str) -> bool {
    matches!(op, "is_not" | "does_not_contain" | "not_starts_with" | "not_ends_with")
}

pub fn eval_condition(c: &Condition, path: &Path, cx: &Ctx) -> bool {
    if c.operator == "matches_regex" {
        return eval_one(c, &c.value, path, cx); // commas belong to the pattern
    }
    let values = value_variants(&c.value);
    let mut hits = values.iter().map(|v| eval_one(c, v, path, cx));
    if is_negative(&c.operator) {
        hits.all(|h| h)
    } else {
        hits.any(|h| h)
    }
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
            let Ok(actual) = path.metadata().map(|m| m.len()) else {
                return false;
            };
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
            // Finder stores "name\n<color index>"; people type just the name
            let tags: Vec<String> = read_tags(path).iter().map(|t| tag_name(t).into()).collect();
            match_any(&tags, val, op)
        }
        "color_label" => {
            // Finder color labels are stored as "<Name>\n<index>" tags.
            let labels = read_tags(path);
            let want = color_alias(val);
            let found = labels.iter().any(|t| {
                color_alias(tag_name(t)) == want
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
            const LIMIT: u64 = 100 * 1024 * 1024;
            match path.metadata() {
                Ok(m) if m.is_file() && m.len() <= LIMIT => {}
                _ => return false,
            }
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let Some(body) = file_text(path, &ext) else {
                return false;
            };
            if op == "matches_regex" {
                regex::Regex::new(val).map(|re| re.is_match(&body)).unwrap_or(false)
            } else {
                let body = body.to_lowercase();
                let v = val.to_lowercase();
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
            let Some(t) = file_epoch(path, &md, c.kind.as_str()) else {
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
        "downloaded_from" | "where_from" => {
            match_any(&xattr_strings(path, XATTR_WHERE_FROM), val, op)
        }
        "downloaded_with" => {
            let Some(app) = quarantine_app(path) else {
                return is_negative(op);
            };
            // "is Chrome" should match "Google Chrome"
            let op = match op {
                "is" => "contains",
                "is_not" => "does_not_contain",
                o => o,
            };
            match_str(&app, val, op, true)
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
    use std::os::unix::process::CommandExt;
    let mut child = Command::new("/usr/bin/plutil")
        .args(["-convert", to, "-o", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let pid = child.id() as i32;
    let mut stdin = child.stdin.take()?;
    let payload = bytes.to_vec();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let wrote = stdin.write_all(&payload).is_ok();
        drop(stdin);
        let out = child.wait_with_output().ok();
        let _ = tx.send(wrote.then_some(out).flatten());
    });
    match rx.recv_timeout(Duration::from_secs(15)) {
        Ok(Some(out)) if out.status.success() => Some(out.stdout),
        Ok(_) => None,
        Err(_) => {
            if pid > 0 {
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
            None
        }
    }
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub fn read_tags(path: &Path) -> Vec<String> {
    xattr_strings(path, XATTR_TAGS)
}

fn tag_name(tag: &str) -> &str {
    tag.split('\n').next().unwrap_or("").trim()
}

fn write_tags(path: &Path, tags: &[String]) -> Result<(), String> {
    let (p, n) = c_path(path)
        .zip(std::ffi::CString::new(XATTR_TAGS).ok())
        .ok_or("invalid path")?;
    let rc = if tags.is_empty() {
        unsafe { libc::removexattr(p.as_ptr(), n.as_ptr(), 0) }
    } else {
        let xml = plist_array(tags);
        // Finder can't read XML here, so failing is better than writing it
        let bytes = plist_convert(&xml, "binary1").ok_or("could not encode tags")?;
        unsafe { libc::setxattr(p.as_ptr(), n.as_ptr(), bytes.as_ptr().cast(), bytes.len(), 0, 0) }
    };
    let err = io::Error::last_os_error();
    if rc == 0 || (tags.is_empty() && err.raw_os_error() == Some(libc::ENOATTR)) {
        Ok(())
    } else {
        Err(format!("Could not write tags: {}", err))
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
    /// files this run created (copies, archives, extracted folders)
    pub copies: Vec<String>,
    /// failed before changing anything, for a reason that can clear up by itself
    /// (drive unplugged, disk full): worth trying again later
    pub retry: bool,
    /// rules already finished with this file; a retry starts after them
    pub done: Vec<String>,
}

/// A file to evaluate, plus the rules that must not see it: the ones that already
/// handled it, or handled the file it was made from.
pub struct Job {
    pub path: PathBuf,
    pub done: Vec<String>,
}

/// The skip reason when a rule finds the file already where it would put it.
pub const ALREADY: &str = "already in place";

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

pub fn in_depth(rule: &Rule, root: &Path, path: &Path) -> bool {
    depth_of(path, root) <= rule.max_depth() as usize
}

pub fn rule_matches(rule: &Rule, path: &Path, cx: &Ctx) -> (bool, Vec<(String, bool)>) {
    let mut preview = Vec::new();
    if rule.mandatory.is_empty() && rule.optional.is_empty() {
        return (true, preview);
    }

    // Mandatory conditions are ANDed *across* different fields but OR'd within the
    // same field + operator, so "extension is .stl / .3mf / .step" means any of them
    // instead of an impossible all-at-once test. Negated rows stay ANDed: "is not pdf"
    // plus "is not docx" excludes both.
    let groups = mandatory_groups(rule);
    for (kind, op, conds) in &groups {
        let hit = group_hit(op, conds, path, cx);
        let label = if conds.len() > 1 {
            format!(
                "{} {} {} {}",
                if is_negative(op) { "MUST" } else { "ANY" },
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
        if !hit {
            return (false, preview); // later groups may open the file: don't bother
        }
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
    (opt_any, preview)
}

type Group<'a> = (&'a str, &'a str, Vec<&'a Condition>);

/// Conditions that need a subprocess or have to read the file.
fn is_costly(kind: &str) -> bool {
    matches!(
        kind,
        "contents" | "tags" | "color_label" | "downloaded_from" | "where_from"
    )
}

fn mandatory_groups(rule: &Rule) -> Vec<Group<'_>> {
    let mut groups: Vec<Group> = Vec::new();
    for c in &rule.mandatory {
        match groups
            .iter_mut()
            .find(|(k, o, _)| *k == c.kind && *o == c.operator)
        {
            Some((_, _, list)) => list.push(c),
            None => groups.push((&c.kind, &c.operator, vec![c])),
        }
    }
    groups.sort_by_key(|(k, _, _)| is_costly(k));
    groups
}

fn group_hit(op: &str, conds: &[&Condition], path: &Path, cx: &Ctx) -> bool {
    let mut hits = conds.iter().map(|c| eval_condition(c, path, cx));
    if is_negative(op) {
        hits.all(|h| h)
    } else {
        hits.any(|h| h)
    }
}

/// Cheap pre-check: false only when no automatic rule can possibly want this file.
pub fn may_match(rules: &[Rule], root: &Path, path: &Path) -> bool {
    let cx = Ctx { now: now_epoch() };
    rules.iter().any(|r| {
        r.enabled
            && r.auto_run
            && in_depth(r, root, path)
            && mandatory_groups(r)
                .iter()
                .filter(|(k, _, _)| !is_costly(k))
                .all(|(_, op, conds)| group_hit(op, conds, path, &cx))
    })
}

fn conflict_mode(params: &std::collections::BTreeMap<String, String>) -> &str {
    params.get("conflict").map(|s| s.as_str()).unwrap_or("rename")
}

fn exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok() // unlike Path::exists, sees broken symlinks
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

fn unique_dest(dest: &Path) -> PathBuf {
    if !exists(dest) {
        return dest.to_path_buf();
    }
    let (stem, ext) = split_extension(&dest.file_name().unwrap_or_default().to_string_lossy());
    (1u64..)
        .map(|n| {
            dest.with_file_name(if ext.is_empty() {
                format!("{} ({})", stem, n)
            } else {
                format!("{} ({}).{}", stem, n, ext)
            })
        })
        .find(|c| !exists(c))
        .expect("unbounded range")
}

/// Name of the external drive `path` lives on, when that drive isn't connected.
pub fn missing_drive(path: &Path) -> Option<String> {
    let name = path.strip_prefix("/Volumes").ok()?.components().next()?;
    let mount = Path::new("/Volumes").join(name);
    let is_link = std::fs::symlink_metadata(&mount).is_ok_and(|m| m.is_symlink());
    let mounted = match (std::fs::metadata(&mount), std::fs::metadata("/Volumes")) {
        // a leftover plain folder in /Volumes is not the drive
        (Ok(m), Ok(v)) => is_link || m.dev() != v.dev(),
        _ => false,
    };
    (!mounted).then(|| name.as_os_str().to_string_lossy().into_owned())
}

fn ensure_dir(dir: &Path) -> Result<(), String> {
    if let Some(drive) = missing_drive(dir) {
        return Err(format!("Drive \u{201c}{}\u{201d} isn't connected", drive));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Can't use {}: {}", dir.display(), e))
}

/// rename(2) that refuses to overwrite, atomically where the filesystem can.
fn rename_excl(src: &Path, dst: &Path) -> io::Result<()> {
    let (Some(a), Some(b)) = (c_path(src), c_path(dst)) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) } == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::ENOTSUP | libc::EINVAL) if exists(dst) => {
            Err(io::ErrorKind::AlreadyExists.into())
        }
        Some(libc::ENOTSUP | libc::EINVAL) => std::fs::rename(src, dst),
        _ => Err(e),
    }
}

fn remove_any(p: &Path) -> io::Result<()> {
    if std::fs::symlink_metadata(p)?.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

/// Copy to a hidden sibling of `target`, verify, then rename into place, so a crash,
/// a full disk or a yanked drive never leaves a half-written file under a real name.
fn copy_into_place(src: &Path, target: &Path, replace: bool) -> io::Result<()> {
    let tmp = target.with_file_name(format!(".riverrun-{}-{}.partial", std::process::id(), new_id()));
    let before = std::fs::symlink_metadata(src)?;
    let copied = (|| {
        if before.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(src)?, &tmp)?;
        } else if before.is_dir() {
            let out = run_captured(Command::new("/usr/bin/ditto").arg(src).arg(&tmp), 3600)
                .map_err(io::Error::other)?;
            if !out.status.success() {
                return Err(io::Error::other("could not copy the folder"));
            }
        } else {
            std::fs::copy(src, &tmp)?;
            std::fs::File::open(&tmp)?.sync_all()?;
            let after = std::fs::symlink_metadata(src)?;
            if std::fs::metadata(&tmp)?.len() != before.len()
                || after.len() != before.len()
                || mtime_ns(&after) != mtime_ns(&before)
            {
                return Err(io::Error::other("the file changed while it was being copied"));
            }
        }
        if replace {
            std::fs::rename(&tmp, target)
        } else {
            rename_excl(&tmp, target)
        }
    })();
    if copied.is_err() {
        let _ = remove_any(&tmp);
    }
    copied
}

/// Move a file, across volumes if need be. The source is removed only once a complete
/// copy is in place, and nothing is overwritten unless `replace`.
fn move_file(src: &Path, target: &Path, replace: bool) -> io::Result<()> {
    let renamed = if replace {
        std::fs::rename(src, target)
    } else {
        rename_excl(src, target)
    };
    match renamed {
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
        other => return other,
    }
    copy_into_place(src, target, replace)?;
    remove_any(src).inspect_err(|_| {
        if !replace {
            let _ = remove_any(target); // still have the source: don't leave a duplicate
        }
    })
}

/// Put `src` at `dest`, stepping to "name (n)" when something is already there.
fn place_unique(dest: &Path, put: impl Fn(&Path) -> io::Result<()>) -> Result<PathBuf, String> {
    loop {
        let target = unique_dest(dest);
        match put(&target) {
            Ok(()) => return Ok(target),
            // lost a race for that name: pick the next one
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn move_to_trash(src: &Path) -> Result<PathBuf, String> {
    let trash = PathBuf::from(shellexpand("~/.Trash"));
    ensure_dir(&trash)?;
    let dest = trash.join(src.file_name().unwrap_or_default());
    place_unique(&dest, |t| move_file(src, t, false))
}

// ---------- applying one rule ----------

/// Why a rule stopped partway through its actions.
enum Stop {
    /// `retry`: the cause can clear up by itself (see `RunResult::retry`)
    Fail { msg: String, retry: bool },
    Skip(String),
    /// the file is gone for good
    Deleted,
}

fn fail<T>(msg: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Fail { msg: msg.into(), retry: false })
}

/// For file operations, where a later attempt can succeed.
fn later(msg: impl ToString) -> Stop {
    Stop::Fail { msg: msg.to_string(), retry: true }
}

struct Progress {
    cur: PathBuf,
    summary: Vec<String>,
    undo: UndoInfo,
    has_undo: bool,
    /// something happened (or would happen, in a dry run)
    did: bool,
    /// the original is gone: undo would only make things worse
    irreversible: bool,
    needs_confirm: Option<String>,
    copies: Vec<String>,
}

impl Progress {
    fn did(&mut self, line: String) {
        self.summary.push(line);
        self.did = true;
    }

    fn created(&mut self, path: &Path) {
        let p = path.to_string_lossy().to_string();
        self.undo.created.push(p.clone());
        self.has_undo = true;
        self.copies.push(p);
    }
}

struct Applied {
    summary: Vec<String>,
    outcome: Outcome,
    undo: Option<UndoInfo>,
    /// None once the file is deleted
    path: Option<PathBuf>,
    copies: Vec<String>,
    retry: bool,
}

/// Apply one rule's actions to a file.
fn apply_actions(rule: &Rule, path: &Path, dry_run: bool, cx: &Ctx) -> Applied {
    let mut st = Progress {
        cur: path.to_path_buf(),
        summary: vec![],
        undo: UndoInfo {
            // path the file started at, for undo; never rewritten by later actions
            restored_path: Some(path.to_string_lossy().to_string()),
            ..Default::default()
        },
        has_undo: false,
        did: false,
        irreversible: false,
        needs_confirm: None,
        copies: vec![],
    };
    let mut stop = None;
    for a in &rule.actions {
        if let Err(s) = apply_action(a, &mut st, dry_run, cx) {
            stop = Some(s);
            break;
        }
    }
    let mut retry = false;
    let mut path = Some(st.cur);
    let outcome = match stop {
        Some(Stop::Deleted) => {
            path = None;
            st.irreversible = true;
            Outcome::Applied
        }
        Some(Stop::Fail { msg, retry: r }) => {
            retry = r && !st.did; // a half-applied rule must not start over
            st.summary.push(msg.clone());
            Outcome::Failed(msg)
        }
        Some(Stop::Skip(msg)) => {
            st.summary.push(format!("Skip \u{2014} {}", msg));
            Outcome::Skipped(msg)
        }
        None => match st.needs_confirm {
            Some(m) if dry_run => Outcome::NeedsConfirmation(m),
            _ if st.did => Outcome::Applied,
            _ => Outcome::Skipped(ALREADY.into()),
        },
    };
    Applied {
        summary: st.summary,
        outcome,
        undo: (st.has_undo && !st.irreversible && !dry_run).then_some(st.undo),
        path,
        copies: st.copies,
        retry,
    }
}

fn apply_action(a: &Action, st: &mut Progress, dry_run: bool, cx: &Ctx) -> Result<(), Stop> {
    let param = |k: &str| a.params.get(k).map(|s| s.as_str()).unwrap_or_default();
    let flag = |k: &str| param(k) == "1";
    let cur = st.cur.clone();
    let file_name = cur.file_name().unwrap_or_default().to_os_string();
    let stem = cur.file_stem().unwrap_or_default().to_string_lossy().to_string();

    match a.kind.as_str() {
        "move_to_folder" | "copy_to_folder" => {
            if param("destination").trim().is_empty() {
                return fail("Destination path cannot be empty");
            }
            let moving = a.kind == "move_to_folder";
            let dir = expand_path(param("destination"), &cur, cx.now);
            if !dir.is_absolute() {
                return fail("Destination path must be absolute");
            }
            let dest = dir.join(&file_name);
            let mode = conflict_mode(&a.params);
            if same_file(&cur, &dest) {
                st.summary.push(format!("Already in {}", dir.display()));
                return Ok(());
            }
            if mode == "skip" && exists(&dest) {
                return Err(Stop::Skip(format!("a file already exists at {}", dest.display())));
            }
            if dry_run {
                if let Some(drive) = missing_drive(&dir) {
                    return fail(format!("Drive \u{201c}{}\u{201d} isn't connected", drive));
                }
                st.did(format!("{} to {}", if moving { "Move" } else { "Copy" }, dir.display()));
                return Ok(());
            }
            ensure_dir(&dir).map_err(later)?;
            let replace = mode == "replace";
            if replace && dest.is_dir() {
                return fail(format!("{} is a folder, not replacing it", dest.display()));
            }
            let put = |target: &Path| {
                if moving {
                    move_file(&cur, target, replace)
                } else {
                    copy_into_place(&cur, target, replace)
                }
            };
            let target = if replace {
                put(&dest).map(|_| dest).map_err(later)?
            } else {
                place_unique(&dest, put).map_err(later)?
            };
            if moving {
                st.did(format!("Moved to {}", target.display()));
                st.has_undo = true;
                st.cur = target;
            } else {
                st.did(format!("Copied to {}", target.display()));
                st.created(&target);
            }
        }
        "move_to_trash" => {
            if dry_run {
                st.did("Move to Trash".into());
                return Ok(());
            }
            let target = move_to_trash(&cur).map_err(later)?;
            st.did(format!("Moved to Trash ({})", target.display()));
            st.has_undo = true;
            st.cur = target;
        }
        "delete" => {
            st.needs_confirm = Some("Permanently delete".into());
            if dry_run {
                st.did("Delete permanently".into());
                return Ok(());
            }
            remove_any(&cur).map_err(later)?;
            st.did("Deleted permanently".into());
            return Err(Stop::Deleted);
        }
        "rename" => {
            let tpl = param("pattern");
            if tpl.trim().is_empty() {
                return fail("Rename pattern cannot be empty");
            }
            let mut new_name = expand_tokens(tpl, &cur, cx.now);
            // keep the original extension unless the pattern placed it itself
            if !tpl.contains("{extension}") && !tpl.contains("{ext}") {
                let ext = cur.extension().unwrap_or_default().to_string_lossy().to_string();
                let has_it = new_name
                    .to_lowercase()
                    .ends_with(&format!(".{}", ext.to_lowercase()));
                if !ext.is_empty() && !has_it {
                    new_name = format!("{}.{}", new_name, ext);
                }
            }
            if flag("clean_file_name") {
                new_name = clean_file_name(&new_name);
            }
            if new_name.contains('/') || new_name.contains('\0') || matches!(new_name.as_str(), "" | "." | "..") {
                return fail("rename pattern produced an invalid filename");
            }
            if new_name.len() > 255 {
                return fail("rename pattern produced a filename longer than 255 bytes");
            }
            if file_name.to_string_lossy() == new_name {
                st.summary.push(format!("Already named {}", new_name));
                return Ok(());
            }
            if dry_run {
                st.did(format!("Rename to {}", new_name));
                return Ok(());
            }
            let dest = cur.with_file_name(&new_name);
            let target = if same_file(&cur, &dest) {
                // only the letter case differs, on a case-insensitive volume
                std::fs::rename(&cur, &dest).map(|_| dest).map_err(later)?
            } else {
                place_unique(&dest, |t| rename_excl(&cur, t)).map_err(later)?
            };
            st.did(format!(
                "Renamed to {}",
                target.file_name().unwrap_or_default().to_string_lossy()
            ));
            st.has_undo = true;
            st.cur = target;
        }
        "add_tag" | "remove_tag" | "set_color_label" => {
            let before = read_tags(&cur);
            let mut tags = before.clone();
            let wanted: Vec<String> = param("tags")
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let same = |t: &str, name: &str| tag_name(t).to_lowercase() == name.to_lowercase();
            let label = param("label");
            match a.kind.as_str() {
                "set_color_label" => {
                    if label.trim().is_empty()
                        || (label != "clear" && color_index(label) == 0)
                    {
                        return fail(format!("Unknown color label \u{201c}{}\u{201d}", label));
                    }
                    tags.retain(|t| {
                        !(t.contains('\n')
                            && LABEL_INDEX.iter().any(|(_, i)| t.ends_with(&format!("\n{}", i))))
                    });
                    if label != "clear" {
                        tags.push(format!("{}\n{}", capitalize(label), color_index(label)));
                    }
                }
                _ if wanted.is_empty() => return fail("At least one tag is required"),
                "add_tag" => {
                    for w in wanted {
                        if !tags.iter().any(|t| same(t, &w)) {
                            tags.push(w);
                        }
                    }
                }
                _ => tags.retain(|t| !wanted.iter().any(|w| same(t, w))),
            }
            if tags == before {
                st.summary.push("Tags already set".into());
                return Ok(());
            }
            if !dry_run {
                write_tags(&cur, &tags).map_err(later)?;
            }
            if st.undo.tags_before.is_none() {
                st.undo.tags_before = Some(before.join("\u{1}"));
            }
            st.has_undo = true;
            st.did(match (a.kind.as_str(), label) {
                ("set_color_label", "clear") => "Clear color label".into(),
                ("set_color_label", _) => format!("Set color label to {}", label),
                _ => format!(
                    "Tags: {}",
                    tags.iter().map(|t| tag_name(t)).collect::<Vec<_>>().join(", ")
                ),
            });
        }
        "run_script" => {
            if dry_run {
                st.did("Would run bash script (skipped in Dry Run)".into());
                return Ok(());
            }
            // it may have had side effects even if it fails: never a candidate for retry
            st.did = true;
            run_script(param("script"), &cur).or_else(fail)?;
            st.did("Ran script".into());
        }
        "run_shortcut" => {
            let name = param("shortcut_name");
            if name.is_empty() {
                return fail("RunShortcut requires 'shortcut_name' param");
            }
            if dry_run {
                st.did(format!("Would run shortcut {}", name));
                return Ok(());
            }
            let mut cmd = Command::new("/usr/bin/shortcuts");
            cmd.arg("run").arg(name);
            if flag("pass_file") {
                cmd.arg("--input-path").arg(&cur);
            }
            st.did = true;
            checked(&mut cmd, 60).or_else(|e| fail(format!("Shortcut \u{201c}{}\u{201d}: {}", name, e)))?;
            st.did(format!("Ran shortcut {}", name));
        }
        "compress" => {
            let tpl = param("archive_name");
            let mut base = if tpl.trim().is_empty() {
                stem
            } else {
                expand_tokens(tpl, &cur, cx.now)
            };
            if !base.to_lowercase().ends_with(".zip") {
                base.push_str(".zip");
            }
            if base.contains('/') || base.contains('\0') {
                return fail("Archive name cannot contain '/'");
            }
            if base.len() > 255 {
                return fail("Archive name is too long (maximum 255 bytes including .zip).");
            }
            let dir = if param("destination").trim().is_empty() {
                cur.parent().unwrap_or(Path::new(".")).to_path_buf()
            } else {
                let d = expand_path(param("destination"), &cur, cx.now);
                if !d.is_absolute() {
                    return fail("Destination path must be absolute");
                }
                d
            };
            if dry_run {
                let target = unique_dest(&dir.join(&base));
                st.did(format!("Compress to {}", target.display()));
                return Ok(());
            }
            ensure_dir(&dir).map_err(later)?;
            let partial = dir.join(format!(".riverrun-{}.partial", new_id()));
            let mut cmd = Command::new("/usr/bin/ditto");
            cmd.args(["-c", "-k", "--sequesterRsrc", "--keepParent"])
                .arg(&cur)
                .arg(&partial);
            let archive = checked(&mut cmd, 3600)
                .and_then(|_| place_unique(&dir.join(&base), |t| rename_excl(&partial, t)))
                .map_err(|e| {
                    let _ = std::fs::remove_file(&partial);
                    later(format!("Could not create ZIP archive, the source was kept: {}", e))
                })?;
            st.did(format!("Compressed to {}", archive.display()));
            st.created(&archive);
            if flag("delete_source") {
                if let Err(e) = remove_any(&cur) {
                    return fail(format!("Archived, but the source could not be deleted: {}", e));
                }
                st.did("Source deleted after compression".into());
                st.irreversible = true; // the archive is now the only copy
                st.cur = archive;
            }
        }
        "uncompress" => {
            if cur.extension().is_none_or(|e| !e.eq_ignore_ascii_case("zip")) {
                return Err(Stop::Skip("only ZIP archives can be uncompressed".into()));
            }
            let out_dir = cur.with_file_name(format!(
                "{}.riverrun-uncompress-{}",
                stem,
                format_ts(local(cx.now))
            ));
            if dry_run {
                st.did(format!("Uncompress to {}", out_dir.display()));
                return Ok(());
            }
            let out_dir = place_unique(&out_dir, |d| std::fs::create_dir(d)).map_err(later)?;
            let mut cmd = Command::new("/usr/bin/ditto");
            cmd.args(["-x", "-k"]).arg(&cur).arg(&out_dir);
            if let Err(e) = checked(&mut cmd, 3600) {
                let _ = std::fs::remove_dir_all(&out_dir);
                return fail(format!("Could not uncompress ZIP archive: {}", e));
            }
            // archives are built with --keepParent, so a single-file
            // archive unpacks into one wrapper folder: flatten it
            flatten_single_dir(&out_dir);
            st.did(format!("Uncompressed to {}", out_dir.display()));
            st.created(&out_dir);
        }
        "import_to_library" => {
            let app = match param("library_type") {
                "photos" => "Photos",
                "music" | "" => "Music",
                "tv" => "TV",
                _ => return fail("Import to Library requires a 'library_type' parameter"),
            };
            if dry_run {
                st.did(format!("Would import into {}", app));
                return Ok(());
            }
            let target = param("target_playlist");
            let body = match (app, target.is_empty()) {
                ("Photos", true) => "tell application \"Photos\" to import POSIX file (item 1 of argv)",
                ("Photos", false) => "tell application \"Photos\" to import POSIX file (item 1 of argv) into album (item 2 of argv)",
                ("Music", true) => "tell application \"Music\" to add POSIX file (item 1 of argv)",
                ("Music", false) => "tell application \"Music\" to add POSIX file (item 1 of argv) to playlist (item 2 of argv)",
                (_, true) => "tell application \"TV\" to add POSIX file (item 1 of argv)",
                (_, false) => "tell application \"TV\" to add POSIX file (item 1 of argv) to playlist (item 2 of argv)",
            };
            let mut cmd = Command::new("/usr/bin/osascript");
            cmd.args(["-e", "on run argv", "-e", body, "-e", "end run", "--"])
                .arg(&cur);
            if !target.is_empty() {
                cmd.arg(target);
            }
            st.did = true;
            if let Err(e) = checked(&mut cmd, 120) {
                return fail(if e.contains("-1743") || e.contains("Not authorized") {
                    format!("macOS blocked Apple events to {app}. Allow Riverrun under System Settings \u{2192} Privacy & Security \u{2192} Automation, then retry.")
                } else {
                    format!("Import failed: {e}")
                });
            }
            st.did(format!("Imported into {}", app));
        }
        "open_application" | "pass_file_to_application" => {
            let app = param("application_path");
            if app.trim().is_empty() {
                return fail("Application cannot be empty");
            }
            if dry_run {
                st.did(format!("Would open {}", app));
                return Ok(());
            }
            let app_path = shellexpand(app);
            if app_path.contains('/') && !Path::new(&app_path).exists() {
                return fail(format!("Application not found at {}", app));
            }
            let mut cmd = Command::new("/usr/bin/open");
            cmd.arg("-a").arg(&app_path);
            if a.kind == "pass_file_to_application" || flag("pass_file") {
                cmd.arg(&cur);
            }
            st.did = true;
            checked(&mut cmd, 60).or_else(|e| fail(format!("Could not open {}: {}", app, e)))?;
            st.did(format!("Opened {}", app));
        }
        other => return fail(format!("Unknown action \u{201c}{}\u{201d}", other)),
    }
    Ok(())
}

/// Run a command; on failure return what it said on stderr.
fn checked(cmd: &mut Command, secs: u64) -> Result<(), String> {
    let out = run_captured(cmd, secs)?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if err.is_empty() {
        format!("exited with {}", out.status)
    } else {
        err
    })
}

fn run_script(script: &str, file: &Path) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::OpenOptionsExt;
    // stderr goes to a private temp file, not a pipe: something the script leaves running in the
    // background would hold a pipe open and look like a hang
    let log = std::env::temp_dir().join(format!("riverrun-script-{}-{}", std::process::id(), new_id()));
    let stderr = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&log)
        .map(Stdio::from)
        .unwrap_or(Stdio::null());
    // started at login there is no shell profile, so add the usual tool folders
    let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    let mut cmd = Command::new("/bin/bash");
    cmd.args(["-c", script])
        .env("RIVERRUN_FILE", file)
        .env("PATH", format!("{}:/opt/homebrew/bin:/usr/local/bin", path))
        .stdout(Stdio::null())
        .stderr(stderr);
    let out = run(&mut cmd, 60);
    // cap read to the tail so a runaway script can't blow memory
    const TAIL: u64 = 64 * 1024;
    let said = std::fs::File::open(&log)
        .ok()
        .and_then(|mut f| {
            let len = f.metadata().ok()?.len();
            if len > TAIL {
                let _ = f.seek(SeekFrom::Start(len - TAIL));
            }
            let mut buf = Vec::new();
            f.read_to_end(&mut buf).ok()?;
            Some(buf)
        })
        .unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    let out = out.map_err(|e| format!("script {}", e))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&said);
    let last = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no error output");
    Err(format!("script failed ({}): {}", out.status, last))
}

/// If `dir` holds exactly one real subdirectory (never a symlink), move its contents up one level.
fn flatten_single_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let entries: Vec<_> = entries.flatten().collect();
    if entries.len() != 1 || !entries[0].file_type().is_ok_and(|t| t.is_dir()) {
        return;
    }
    let inner = entries[0].path();
    // rename aside first so a nested directory with the same name (`foo/foo`) can move up cleanly
    let staged = dir.join(format!(".riverrun-flatten-{}", new_id()));
    let src = if rename_excl(&inner, &staged).is_ok() { staged } else { inner };
    if let Ok(children) = std::fs::read_dir(&src) {
        for c in children.flatten() {
            let from = c.path();
            let to = dir.join(c.file_name());
            let _ = rename_excl(&from, &to);
        }
    }
    let _ = std::fs::remove_dir(&src);
}

/// Run rules over a set of candidate files. `manual` allows rules with auto_run = false.
pub fn run_rules(
    rules: &[Rule],
    folder_root: &Path,
    files: &[PathBuf],
    dry_run: bool,
    manual: bool,
) -> Vec<RunResult> {
    let jobs = files
        .iter()
        .map(|f| Job { path: f.clone(), done: vec![] })
        .collect();
    run_jobs(rules, folder_root, jobs, dry_run, manual)
}

pub fn run_jobs(
    rules: &[Rule],
    folder_root: &Path,
    jobs: Vec<Job>,
    dry_run: bool,
    manual: bool,
) -> Vec<RunResult> {
    let cx = Ctx { now: now_epoch() };
    let mut results = vec![];
    let mut queue = VecDeque::from(jobs);
    while let Some(Job { path, mut done }) = queue.pop_front() {
        let depth = depth_of(&path, folder_root);
        for rule in rules {
            if !rule.enabled
                || !(manual || rule.auto_run)
                || depth > rule.max_depth() as usize
                || done.contains(&rule.id)
            {
                continue;
            }
            if !dry_run && !exists(&path) {
                break; // moved or deleted by someone else meanwhile
            }
            let (matched, preview) = rule_matches(rule, &path, &cx);
            if !matched {
                continue;
            }
            let applied = if rule.actions.is_empty() {
                Applied {
                    summary: vec!["No actions configured for this rule.".into()],
                    outcome: Outcome::Skipped("no actions".into()),
                    undo: None,
                    path: Some(path.clone()),
                    copies: vec![],
                    retry: false,
                }
            } else {
                apply_actions(rule, &path, dry_run, &cx)
            };
            if !applied.retry {
                done.push(rule.id.clone());
            }
            // New files inside the folder go through the other rules too. They inherit
            // `done`, so a rule never sees its own output and the queue always drains.
            for made in &applied.copies {
                let made = PathBuf::from(made);
                if !made.starts_with(folder_root) {
                    continue;
                }
                let files = if made.is_dir() { walk(&made, u32::MAX) } else { vec![made] };
                queue.extend(files.into_iter().map(|path| Job { path, done: done.clone() }));
            }
            // Once the file has moved, later rules would be looking at a stale path. While
            // a rule is waiting to retry, lower-priority ones must not grab the file.
            let stop = !dry_run && (applied.retry || applied.path.as_ref() != Some(&path));
            let outcome = match applied.outcome {
                Outcome::Applied if dry_run => Outcome::WouldRun,
                Outcome::Skipped(_) if dry_run => Outcome::WouldSkip,
                other => other,
            };
            results.push(RunResult {
                path: path.to_string_lossy().to_string(),
                rule_id: rule.id.clone(),
                rule_name: rule.name.clone(),
                condition_preview: preview,
                action_summary: applied.summary,
                outcome,
                undo: applied.undo,
                final_path: applied.path.map(|p| p.to_string_lossy().to_string()),
                copies: applied.copies,
                retry: applied.retry,
                done: done.clone(),
            });
            if stop {
                break;
            }
        }
    }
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
            continue;
        }
        if !KINDS.contains(&c.kind.as_str()) {
            issues.push(format!("Unknown condition \u{201c}{}\u{201d}", c.kind));
        }
        // a value that can't be parsed never matches, so say it here instead
        if c.operator != "matches_regex" {
            for v in value_variants(&c.value) {
                let ok = match (c.kind.as_str(), c.operator.as_str()) {
                    ("size_bytes", _) => parse_size(&v).is_some(),
                    ("kind", _) => FILE_KINDS.contains(&v.as_str()),
                    ("color_label", _) => color_index(&v) != 0 || matches!(v.to_ascii_lowercase().as_str(), "grey" | "gray"),
                    (_, "before" | "after") => parse_ymd(&v).is_some(),
                    (_, "older_than" | "within_last") => cutoff_epoch(&v, now_epoch()).is_some(),
                    _ => true,
                };
                if !ok {
                    issues.push(format!(
                        "{}: can't read \u{201c}{}\u{201d} ({})",
                        kind_label(&c.kind),
                        v,
                        value_hint(&c.kind, &c.operator)
                    ));
                }
            }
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
                if a.kind != "compress" {
                    if let Some(c) = p.get("conflict").filter(|s| !s.is_empty()) {
                        if !matches!(c.as_str(), "rename" | "skip" | "replace") {
                            issues.push(format!("Unknown conflict mode \u{201c}{}\u{201d}", c));
                        }
                    }
                } else if let Some(name) = p.get("archive_name").filter(|s| !s.trim().is_empty()) {
                    if name.contains('/') || name.contains('\0') {
                        issues.push("Archive name cannot contain '/'".into());
                    } else if name.len() > 251 {
                        issues.push("Archive name is too long (maximum 255 bytes including .zip)".into());
                    }
                }
            }
            "rename" => {
                let pat = p.get("pattern").cloned().unwrap_or_default();
                let t = pat.trim();
                if t.is_empty() {
                    issues.push("Rename pattern cannot be empty".into());
                } else if pat.contains('/') || pat.contains('\0') {
                    issues.push("Pattern contains '/' which is not allowed in filenames".into());
                } else if t.ends_with('.') || t.ends_with(' ') {
                    issues.push("Rename pattern cannot end with a dot or a space".into());
                } else if t == "." || t == ".." {
                    issues.push("Rename pattern cannot be '.' or '..'".into());
                } else if pat.len() > 255 {
                    issues.push("Rename pattern is too long (maximum 255 bytes)".into());
                }
            }
            "set_color_label" => {
                let label = p.get("label").map(|s| s.as_str()).unwrap_or("");
                if label != "clear" && color_index(label) == 0 {
                    issues.push(format!("Unknown color label \u{201c}{}\u{201d}", label));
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
            "run_script" => {
                if p.get("script").map(|t| t.trim().is_empty()).unwrap_or(true) {
                    issues.push("Script cannot be empty".into());
                }
            }
            k if !ACTIONS.contains(&k) => issues.push(format!("Unknown action \u{201c}{}\u{201d}", k)),
            _ => {}
        }
    }
    issues
}

// ---------- undo ----------

pub fn undo_entry(entry: &mut HistoryEntry) -> Result<String, String> {
    // "failed" counts too: the actions before the failing one did happen
    if !matches!(entry.status.as_str(), "applied" | "failed") {
        return Err("This action is not currently applied.".into());
    }
    let Some(u) = &entry.undo else {
        return Err("This action cannot be undone.".into());
    };
    let mut msg = String::new();
    if let Some(restored) = &u.restored_path {
        let src = Path::new(&entry.result_path);
        let dest = Path::new(restored);
        for p in [src, dest] {
            if let Some(drive) = missing_drive(p) {
                return Err(format!("Drive \u{201c}{}\u{201d} isn't connected.", drive));
            }
        }
        if !exists(src) {
            return Err("The file no longer exists at its expected location.".into());
        }
        if src != dest {
            if exists(dest) && !same_file(src, dest) {
                return Err(format!("Another file is now at {}", restored));
            }
            if let Some(parent) = dest.parent() {
                ensure_dir(parent)?;
            }
            if same_file(src, dest) {
                std::fs::rename(src, dest) // letter case only
            } else {
                move_file(src, dest, false)
            }
            .map_err(|e| e.to_string())?;
            msg = format!("Restored {}", restored);
        }
        if let Some(before) = &u.tags_before {
            let tags: Vec<String> = before
                .split('\u{1}')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect();
            write_tags(dest, &tags)?;
            msg = format!("{} \u{00b7} tags restored", msg);
        }
    }
    // Trash, not delete: the user may have worked in a copy or extracted folder since
    for made in u.created.iter().chain(&u.copy_created) {
        let made = Path::new(made);
        if exists(made) {
            move_to_trash(made)?;
            msg = format!("{} \u{00b7} {} moved to Trash", msg, made.display());
        }
    }
    entry.status = "undone".into();
    Ok(msg.trim_start_matches(" \u{00b7} ").to_string())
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

/// Folders Finder presents as a single file. Pulling files out of one breaks it.
const PACKAGES: &[&str] = &[
    "app", "appex", "band", "bundle", "dsym", "fcpbundle", "framework", "imovielibrary",
    "key", "kext", "lproj", "logicx", "musiclibrary", "numbers", "pages", "photoslibrary",
    "pkg", "playground", "plugin", "rtfd", "scptd", "sparsebundle", "tvlibrary", "vst", "vst3",
    "component", "workflow", "xcassets", "xcodeproj", "xcworkspace",
];

fn is_package(dir: &Path) -> bool {
    dir.extension()
        .is_some_and(|e| PACKAGES.contains(&e.to_string_lossy().to_ascii_lowercase().as_str()))
}

/// Would `walk(root)` descend to this path? Same rules, for a single path.
pub fn in_scope(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    let mut at = root.to_path_buf();
    let mut parts = rel.components().peekable();
    while let Some(c) = parts.next() {
        at.push(c);
        if is_excluded(&at) || (parts.peek().is_some() && is_package(&at)) {
            return false;
        }
    }
    true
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

/// Everything `walk(root)` would list below one of its subfolders.
pub fn walk_from(root: &Path, dir: &Path) -> Vec<PathBuf> {
    if in_scope(root, dir) && !is_package(dir) {
        walk(dir, u32::MAX)
    } else {
        vec![]
    }
}

/// Network volumes don't report changes made by other machines.
pub fn is_local_volume(path: &Path) -> bool {
    let Some(c) = c_path(path) else { return true };
    let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(c.as_ptr(), &mut fs) };
    rc != 0 || fs.f_flags & libc::MNT_LOCAL as u32 != 0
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
        let Ok(kind) = e.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if depth < max_depth && !is_package(&p) {
                walk_inner(&p, depth + 1, max_depth, out);
            }
        } else if !kind.is_symlink() || !p.is_dir() {
            // never follow symlinked folders: a cycle would scan forever
            out.push(p);
        }
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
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
        let out = run_rules(&[rule], &dir, &files, true, true);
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
        let out = run_rules(&[rule], &dir, &files, false, true);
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
        let out = run_rules(&[rule], &dir, &files, false, true);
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
        assert!(!eval_condition(&cond("size_bytes", "greater_than", "1 kb"), &f, &cx));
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
        let out = run_rules(&[rule], &dir, &files, false, true);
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
        let out = run_rules(&[rule], &dir, &files, false, true);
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
        let out = run_rules(&[rule], &dir, &files, true, true);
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
        let out = run_rules(&[rule], &dir, &files, false, true);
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
        let out = run_rules(&[unzip_rule], &dir, &files, false, true);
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
        let out = run_rules(&[rule], &dir, &files, false, true);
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
        let mut out = run_rules(&[rule], dir, &files, false, true);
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
    #[ignore = "drives the real Music app"]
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

    // ---------- regressions: data loss and silent misfires ----------

    fn dest_act(kind: &str, dest: &Path, conflict: &str) -> Action {
        act(kind, &[("destination", dest.to_str().unwrap()), ("conflict", conflict)])
    }

    #[test]
    fn moving_or_copying_a_file_onto_itself_is_a_no_op() {
        for kind in ["move_to_folder", "copy_to_folder"] {
            for mode in ["replace", "rename", "skip"] {
                let dir = scratch(&format!("self-{kind}-{mode}"));
                let f = dir.join("a.txt");
                mk(&f, "precious");
                let rule = one_rule("r", cond("extension", "is", "txt"), vec![dest_act(kind, &dir, mode)]);
                run_one(rule, &dir, &f);
                assert_eq!(std::fs::read_to_string(&f).ok().as_deref(), Some("precious"), "{kind}/{mode}");
                assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "{kind}/{mode} must not duplicate");
            }
        }
    }

    #[test]
    fn a_rule_never_feeds_on_its_own_output() {
        let dir = scratch("feedback");
        let dest = dir.join("out");
        let f = dir.join("a.txt");
        mk(&f, "x");
        let mut rule = one_rule("copy", cond("extension", "is", "txt"), vec![dest_act("copy_to_folder", &dest, "rename")]);
        rule.recursion_depth = u32::MAX;
        let out = run_rules(&[rule], &dir, &[f], false, true);
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 1);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn negative_conditions_exclude_every_listed_value() {
        let cx = Ctx { now: 0 };
        let pdf = Path::new("/x/a.pdf");
        assert!(!eval_condition(&cond("extension", "is_not", "pdf, docx"), pdf, &cx));
        assert!(eval_condition(&cond("extension", "is_not", "zip, docx"), pdf, &cx));
        let mut r = one_rule("r", cond("extension", "is_not", "pdf"), vec![]);
        r.mandatory.push(cond("extension", "is_not", "docx"));
        assert!(!rule_matches(&r, pdf, &cx).0, "two is-not rows must both hold");
    }

    #[test]
    fn regex_quantifiers_survive_the_list_splitter() {
        let cx = Ctx { now: 0 };
        assert!(eval_condition(&cond("name", "matches_regex", r"^IMG_\d{1,4}$"), Path::new("/x/IMG_12"), &cx));
    }

    #[test]
    fn renaming_to_the_current_name_leaves_the_file_alone() {
        let dir = scratch("rename-self");
        let f = dir.join("a.txt");
        mk(&f, "x");
        run_one(one_rule("r", cond("extension", "is", "txt"), vec![act("rename", &[("pattern", "{name}")])]), &dir, &f);
        assert!(f.exists(), "{:?}", std::fs::read_dir(&dir).unwrap().flatten().collect::<Vec<_>>());
    }

    #[test]
    fn undo_never_turns_an_archive_into_the_deleted_source() {
        let dir = scratch("zip-del");
        let f = dir.join("a.txt");
        mk(&f, "x");
        let r = run_one(one_rule("z", cond("extension", "is", "txt"), vec![act("compress", &[("delete_source", "1")])]), &dir, &f);
        let mut h = hist(&r, &f);
        let _ = undo_entry(&mut h);
        assert!(dir.join("a.zip").exists(), "the archive is the only copy left");
        assert!(!f.exists(), "a.txt would be a zip with the wrong name");
    }

    #[test]
    fn walk_treats_bundles_as_opaque() {
        let dir = scratch("bundle");
        std::fs::create_dir_all(dir.join("Foo.app/Contents")).unwrap();
        mk(&dir.join("Foo.app/Contents/icon.png"), "x");
        assert!(walk(&dir, u32::MAX).is_empty(), "files inside an app are not loose files");
    }

    #[test]
    fn a_failed_later_action_still_allows_undo_of_the_move() {
        let dir = scratch("partial");
        let f = dir.join("a.txt");
        mk(&f, "x");
        let out = dir.join("out");
        let r = run_one(
            one_rule("p", cond("extension", "is", "txt"), vec![dest_act("move_to_folder", &out, "rename"), act("run_script", &[("script", "exit 3")])]),
            &dir,
            &f,
        );
        assert!(matches!(r.outcome, Outcome::Failed(_)));
        let mut h = hist(&r, &f);
        undo_entry(&mut h).unwrap();
        assert!(f.exists());
    }

    #[test]
    fn an_unplugged_drive_is_a_retryable_failure_that_changes_nothing() {
        let dir = scratch("nodrive");
        let f = dir.join("a.txt");
        mk(&f, "x");
        let gone = Path::new("/Volumes/Riverrun No Such Drive/in");
        let first = one_rule("to drive", cond("extension", "is", "txt"), vec![dest_act("move_to_folder", gone, "rename")]);
        let second = one_rule("fallback", cond("extension", "is", "txt"), vec![dest_act("move_to_folder", &dir.join("out"), "rename")]);
        let out = run_rules(&[first, second], &dir, std::slice::from_ref(&f), false, true);
        assert_eq!(out.len(), 1, "a lower-priority rule must not grab the waiting file");
        assert!(out[0].retry && out[0].done.is_empty());
        assert!(matches!(&out[0].outcome, Outcome::Failed(m) if m.contains("isn't connected")));
        assert!(f.exists());
    }

    #[test]
    #[ignore = "set RIVERRUN_OTHER_VOLUME to a writable folder on another volume"]
    fn moves_and_undo_work_across_volumes() {
        let other = PathBuf::from(std::env::var("RIVERRUN_OTHER_VOLUME").unwrap()).join("rr-test");
        let _ = std::fs::remove_dir_all(&other);
        for mode in ["rename", "replace"] {
            let dir = scratch(&format!("xvol-{mode}"));
            let f = dir.join("a.txt");
            mk(&f, mode);
            write_tags(&f, &["keep".into()]).unwrap();
            let before = mtime_ns(&std::fs::metadata(&f).unwrap());
            let r = run_one(one_rule("x", cond("extension", "is", "txt"), vec![dest_act("move_to_folder", &other, mode)]), &dir, &f);
            assert_eq!(r.outcome, Outcome::Applied, "{:?}", r.action_summary);
            assert!(!f.exists());
            assert_eq!(std::fs::read_dir(&other).unwrap().count(), 1, "no partial files");
            assert_eq!(read_tags(&other.join("a.txt")), vec!["keep".to_string()]);
            let mut h = hist(&r, &f);
            undo_entry(&mut h).unwrap();
            assert_eq!(std::fs::read_to_string(&f).unwrap(), mode);
            assert!((mtime_ns(&std::fs::metadata(&f).unwrap()) - before).abs() < 1_000_000);
            mk(&other.join("a.txt"), "already there"); // the next round replaces it
        }
        std::fs::remove_dir_all(&other).unwrap();
    }

    #[test]
    fn a_retry_skips_rules_that_already_ran() {
        let dir = scratch("retrydone");
        let f = dir.join("a.txt");
        mk(&f, "x");
        let copy = one_rule("copy", cond("extension", "is", "txt"), vec![dest_act("copy_to_folder", &dir.join("bak"), "rename")]);
        let jobs = vec![Job { path: f, done: vec![copy.id.clone()] }];
        assert!(run_jobs(&[copy], &dir, jobs, false, true).is_empty());
    }

    #[test]
    fn undo_refuses_to_claim_success_when_the_old_spot_is_taken() {
        let dir = scratch("undo-taken");
        let f = dir.join("a.txt");
        mk(&f, "old");
        let r = run_one(one_rule("m", cond("extension", "is", "txt"), vec![dest_act("move_to_folder", &dir.join("out"), "rename")]), &dir, &f);
        mk(&f, "a new download with the same name");
        let mut h = hist(&r, &f);
        assert!(undo_entry(&mut h).is_err());
        assert!(dir.join("out/a.txt").exists());
    }

    #[test]
    fn replace_swaps_the_file_and_keeps_the_new_contents() {
        let dir = scratch("replace");
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        mk(&out.join("a.txt"), "old");
        for kind in ["copy_to_folder", "move_to_folder"] {
            let f = dir.join("a.txt");
            mk(&f, kind);
            run_one(one_rule("r", cond("extension", "is", "txt"), vec![dest_act(kind, &out, "replace")]), &dir, &f);
            assert_eq!(std::fs::read_to_string(out.join("a.txt")).unwrap(), kind);
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1, "no leftovers");
        }
    }

    #[test]
    fn open_files_are_detected_until_the_writer_closes() {
        let dir = scratch("busy");
        let f = dir.join("na\u{202f}me.txt"); // macOS screenshots have this space in their names
        let writer = std::fs::File::create(&f).unwrap();
        let m = std::fs::metadata(&f).unwrap();
        let id = (m.dev(), m.ino());
        assert!(open_for_writing(std::slice::from_ref(&f)).contains(&id));
        drop(writer);
        let _reader = std::fs::File::open(&f).unwrap();
        assert!(!open_for_writing(&[f]).contains(&id), "a reader doesn't count");
    }

    #[test]
    fn contents_reads_office_documents() {
        let dir = scratch("office");
        let txt = dir.join("t.txt");
        mk(&txt, "quarterly invoice for zebra");
        let docx = dir.join("t.docx");
        let made = Command::new("/usr/bin/textutil").args(["-convert", "docx"]).arg(&txt).arg("-output").arg(&docx).status();
        assert!(made.unwrap().success());
        let cx = Ctx { now: 0 };
        assert!(eval_condition(&cond("contents", "contains", "zebra"), &docx, &cx));
        assert!(!eval_condition(&cond("contents", "contains", "giraffe"), &docx, &cx));
    }

    #[test]
    fn download_source_is_read_from_the_file_itself() {
        let dir = scratch("wherefrom");
        let f = dir.join("a.zip");
        mk(&f, "x");
        let url = "https://example.com/a,b.zip".to_string();
        let plist = plist_convert(&plist_array(&[url]), "binary1").unwrap();
        let (p, n) = (c_path(&f).unwrap(), std::ffi::CString::new(XATTR_WHERE_FROM).unwrap());
        assert_eq!(unsafe { libc::setxattr(p.as_ptr(), n.as_ptr(), plist.as_ptr().cast(), plist.len(), 0, 0) }, 0);
        assert!(eval_condition(&cond("downloaded_from", "contains", "example.com"), &f, &Ctx { now: 0 }));
    }

    #[test]
    fn added_date_is_about_the_folder_not_the_file() {
        let dir = scratch("added");
        let f = dir.join("a.txt");
        mk(&f, "x");
        let touched = Command::new("/usr/bin/touch").args(["-t", "202001010000"]).arg(&f).status();
        assert!(touched.unwrap().success());
        let m = std::fs::metadata(&f).unwrap();
        let hour_ago = (now_epoch() - 3600) * 1_000_000_000;
        assert!(mtime_ns(&m) < hour_ago);
        assert!(arrived_ns(&f, &m) > hour_ago, "an old file that just arrived is news");
    }

    #[test]
    fn validator_flags_values_that_could_never_match() {
        for (kind, op, bad, good) in [
            ("date_modified", "older_than", "a month", "30 days"),
            ("created_at", "before", "01/02/2024", "2024-02-01"),
            ("size_bytes", "greater_than", "big", "10 MB"),
        ] {
            assert!(!validate_rule(&one_rule("r", cond(kind, op, bad), vec![])).is_empty(), "{bad}");
            assert!(validate_rule(&one_rule("r", cond(kind, op, good), vec![])).is_empty(), "{good}");
        }
    }

    #[test]
    fn finder_tag_suffix_is_ignored_when_matching() {
        let dir = scratch("tagsuffix");
        let f = dir.join("a.txt");
        mk(&f, "x");
        write_tags(&f, &["Red\n6".into()]).unwrap();
        assert!(eval_condition(&cond("tags", "is", "red"), &f, &Ctx { now: 0 }));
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
        let now = 1_700_000_000;
        let stamp = std::process::Command::new("/bin/date")
            .args(["-r", &now.to_string(), "+%Y-%m-%d_%H-%M-%S"])
            .output()
            .unwrap();
        let stamp = String::from_utf8(stamp.stdout).unwrap().trim().to_string();
        let s = expand_tokens("{name}-{current_date}.{extension}", p, now);
        assert_eq!(s, format!("report-{}.pdf", &stamp[..10]));
        let s2 = expand_tokens("{name}-{timestamp}.zip", p, now);
        assert_eq!(s2, format!("report-{stamp}.zip"), "tokens use local time");
    }

    #[test]
    fn hardening_parsers_validation_and_flatten() {
        // invalid calendar dates and trailing tokens are rejected
        assert!(parse_ymd("2024-02-29").is_some());
        assert!(parse_ymd("2023-02-29").is_none());
        assert!(parse_ymd("2024-02-30").is_none());
        assert!(parse_ymd("999999999999999-01-01").is_none());
        assert!(cutoff_epoch("30 days extra", 1_000_000).is_none());
        assert!(parse_size(&"9".repeat(320)).is_none());

        // missing file does not match size_bytes less_than as 0
        let cx = Ctx { now: now_epoch() };
        assert!(!eval_condition(&cond("size_bytes", "less_than", "10 kb"), Path::new("/nonexistent-riverrun-file"), &cx));

        // validator catches long rename patterns, bad kinds/colors/conflict modes
        let mut r = Rule::new("f", 0);
        r.name = "check".into();
        r.mandatory = vec![cond("kind", "is", "notakind"), cond("color_label", "is", "magenta")];
        r.actions = vec![
            act("rename", &[("pattern", &"a".repeat(260))]),
            act("set_color_label", &[("label", "magenta")]),
            act("move_to_folder", &[("destination", "/tmp"), ("conflict", "explode")]),
            act("compress", &[("archive_name", "bad/name.zip")]),
        ];
        let issues = validate_rule(&r);
        assert!(issues.iter().any(|i| i.contains("notakind")));
        assert!(issues.iter().any(|i| i.contains("magenta")));
        assert!(issues.iter().any(|i| i.contains("255")));
        assert!(issues.iter().any(|i| i.contains("conflict")));
        assert!(issues.iter().any(|i| i.contains("Archive name")));

        // relative destination rejected at execution time too
        let dir = scratch("rel-dest");
        let f = dir.join("a.txt");
        mk(&f, "hi");
        let res = run_one(one_rule("rel", cond("extension", "is", "txt"), vec![act("move_to_folder", &[("destination", "relative/dir")])]), &dir, &f);
        assert!(matches!(res.outcome, Outcome::Failed(m) if m.contains("absolute")));
        assert!(f.exists());

        // flatten_single_dir handles nested same-name dirs (foo/foo) and refuses symlinks
        let flat = scratch("flatten");
        let same = flat.join("same");
        std::fs::create_dir_all(same.join("foo/foo")).unwrap();
        mk(&same.join("foo/foo/item.txt"), "ok");
        flatten_single_dir(&same);
        assert!(same.join("foo/item.txt").exists());

        let sym_outside = flat.join("outside");
        std::fs::create_dir_all(&sym_outside).unwrap();
        mk(&sym_outside.join("secret.txt"), "stay");
        let sym_wrap = flat.join("sym_wrap");
        std::fs::create_dir_all(&sym_wrap).unwrap();
        std::os::unix::fs::symlink(&sym_outside, sym_wrap.join("link")).unwrap();
        flatten_single_dir(&sym_wrap);
        assert!(sym_outside.join("secret.txt").exists(), "symlinked dir must never be flattened");
        assert!(!sym_wrap.join("secret.txt").exists());
    }
}