use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::config::home_dir;

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub mode: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Time,
    Ext,
    Natural,
}

impl SortKey {
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Size => "size",
            SortKey::Time => "time",
            SortKey::Ext => "type",
            SortKey::Natural => "natural",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "name" => Some(SortKey::Name),
            "size" => Some(SortKey::Size),
            "time" | "mtime" | "date" => Some(SortKey::Time),
            "ext" | "extension" | "type" => Some(SortKey::Ext),
            "natural" => Some(SortKey::Natural),
            _ => None,
        }
    }
}

fn natural_cmp(a: &str, b: &str, case_sensitive: bool) -> std::cmp::Ordering {
    let a = if case_sensitive {
        a.to_string()
    } else {
        a.to_lowercase()
    };
    let b = if case_sensitive {
        b.to_string()
    } else {
        b.to_lowercase()
    };
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        let ac = ai.peek().copied();
        let bc = bi.peek().copied();
        match (ac, bc) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(ad), Some(bd)) if ad.is_ascii_digit() && bd.is_ascii_digit() => {
                let mut an = String::new();
                while let Some(c) = ai.peek().copied().filter(|c| c.is_ascii_digit()) {
                    an.push(c);
                    ai.next();
                }
                let mut bn = String::new();
                while let Some(c) = bi.peek().copied().filter(|c| c.is_ascii_digit()) {
                    bn.push(c);
                    bi.next();
                }
                let an = an.trim_start_matches('0');
                let bn = bn.trim_start_matches('0');
                let ord = an.len().cmp(&bn.len()).then_with(|| an.cmp(bn));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            (Some(ad), Some(bd)) => {
                if ad != bd {
                    return ad.cmp(&bd);
                }
                ai.next();
                bi.next();
            }
        }
    }
}

pub fn sort_entries(entries: &mut [Entry], key: SortKey, reverse: bool, case_sensitive: bool) {
    let ext = |e: &Entry| {
        e.name
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_lowercase())
            .unwrap_or_default()
    };
    entries.sort_by(|a, b| {
        let dirs = b.is_dir.cmp(&a.is_dir);
        if dirs != std::cmp::Ordering::Equal {
            return dirs;
        }
        let name_cmp = |a: &Entry, b: &Entry| {
            if case_sensitive {
                a.name.cmp(&b.name)
            } else {
                a.name.to_lowercase().cmp(&b.name.to_lowercase())
            }
        };
        let ord = match key {
            SortKey::Name => name_cmp(a, b),
            SortKey::Size => b.size.cmp(&a.size),
            SortKey::Time => b.modified.cmp(&a.modified),
            SortKey::Ext => ext(a).cmp(&ext(b)).then_with(|| name_cmp(a, b)),
            SortKey::Natural => natural_cmp(&a.name, &b.name, case_sensitive),
        };
        if reverse {
            ord.reverse()
        } else {
            ord
        }
    });
}

pub fn list_dir(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for ent in fs::read_dir(dir)? {
        let ent = match ent {
            Ok(e) => e,
            Err(_) => continue,
        };
        let name = ent.file_name().to_string_lossy().to_string();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let path = ent.path();
        let link_meta = ent.metadata().ok();
        let is_symlink = link_meta
            .as_ref()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        let meta = fs::metadata(&path).ok().or(link_meta);
        let (is_dir, size, modified, mode) = match meta {
            Some(m) => {
                let mode = {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        m.permissions().mode()
                    }
                    #[cfg(not(unix))]
                    {
                        0
                    }
                };
                (m.is_dir(), m.len(), m.modified().ok(), mode)
            }
            None => (false, 0, None, 0),
        };
        out.push(Entry {
            name,
            path,
            is_dir,
            is_symlink,
            size,
            modified,
            mode,
        });
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

/// Total byte size of all files under `path`, without following symlinks.
/// Unreadable entries are skipped. Returns `None` when `cancel` is set.
pub fn dir_size(path: &Path, cancel: &AtomicBool) -> Option<u64> {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let Ok(entry) = entry else {
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Some(total)
}

pub fn human_size_with(bytes: u64, si: bool) -> String {
    let base = if si { 1000.0 } else { 1024.0 };
    let units: [&str; 7] = if si {
        ["B", "kB", "MB", "GB", "TB", "PB", "EB"]
    } else {
        ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"]
    };
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= base && unit < units.len() - 1 {
        v /= base;
        unit += 1;
    }
    if unit == 0 {
        format!("{} B", bytes)
    } else {
        format!("{:.2} {}", v, units[unit])
    }
}

pub fn mode_string(mode: u32) -> String {
    let mut s = String::new();
    let flags = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    for (bit, ch) in flags {
        s.push(if mode & bit != 0 { ch } else { '-' });
    }
    s
}

#[derive(Debug, Clone)]
pub struct TrashItem {
    pub original: PathBuf,
    pub trashed: PathBuf,
}

fn timestamp() -> String {
    let (y, m, d, h, mi, s) = local_parts(SystemTime::now());
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}")
}

/// Format a local timestamp for the UI as `YYYY-MM-DD HH:MM`.
pub fn format_system_time(t: SystemTime) -> String {
    let (y, m, d, h, mi, _) = local_parts(t);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}")
}

pub fn format_system_time_long(t: SystemTime) -> String {
    let (y, m, d, h, mi, s) = local_parts(t);
    let nanos = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let offset = local_offset_secs();
    let off = offset.abs();
    format!(
        "{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}.{nanos:09} {}{:02}{:02} {}",
        if offset < 0 { '-' } else { '+' },
        off / 3600,
        (off % 3600) / 60,
        local_tz_name()
    )
}

fn local_tz_name() -> String {
    use std::sync::OnceLock;
    static TZ: OnceLock<String> = OnceLock::new();
    TZ.get_or_init(|| {
        std::process::Command::new("date")
            .arg("+%Z")
            .output()
            .ok()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default()
    })
    .clone()
}

fn local_parts(t: SystemTime) -> (i64, u32, u32, i64, i64, i64) {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + local_offset_secs();
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    (y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

fn local_offset_secs() -> i64 {
    use std::sync::OnceLock;
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        let out = std::process::Command::new("date").arg("+%z").output();
        let Ok(out) = out else {
            return 0;
        };
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let bytes = raw.as_bytes();
        if bytes.len() != 5 {
            return 0;
        }
        let sign = if bytes[0] == b'-' { -1 } else { 1 };
        let hh = raw[1..3].parse::<i64>().unwrap_or(0);
        let mm = raw[3..5].parse::<i64>().unwrap_or(0);
        sign * (hh * 3600 + mm * 60)
    })
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn unique_name(dir: &Path, name: &str) -> (PathBuf, String) {
    let mut candidate = name.to_string();
    let mut n = 1;
    loop {
        let p = dir.join(&candidate);
        if !p.exists() {
            return (p, candidate);
        }
        candidate = format!("{}.{}", name, n);
        n += 1;
    }
}

/// Superfile's duplicate naming: `file.txt`, `file(1).txt`, `file(2).txt`.
/// An existing numeric suffix is honoured, so `file(3).txt` becomes `file(4).txt`.
pub fn unique_dest(dir: &Path, name: &str) -> PathBuf {
    let mut candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(name);
    let mut stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string());
    let ext = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let mut counter = 1u32;
    if let Some(open) = stem.rfind('(') {
        if stem.ends_with(')') {
            let digits = &stem[open + 1..stem.len() - 1];
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(n) = digits.parse::<u32>() {
                    stem.truncate(open);
                    counter = n + 1;
                }
            }
        }
    }
    loop {
        candidate = dir.join(format!("{stem}({counter}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
        counter += 1;
    }
}

pub fn move_path(src: &Path, dest: &Path) -> io::Result<()> {
    if fs::rename(src, dest).is_ok() {
        return Ok(());
    }
    if src.is_dir() {
        copy_dir_recursive(src, dest)?;
        fs::remove_dir_all(src)?;
    } else {
        fs::copy(src, dest)?;
        fs::remove_file(src)?;
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> io::Result<()> {
    fs::create_dir_all(dest)?;
    for ent in fs::read_dir(src)? {
        let ent = ent?;
        let to = dest.join(ent.file_name());
        let from = ent.path();
        if fs::symlink_metadata(&from)?.file_type().is_symlink() {
            #[cfg(unix)]
            {
                let target = fs::read_link(&from)?;
                std::os::unix::fs::symlink(target, &to)?;
            }
            #[cfg(not(unix))]
            {
                fs::copy(&from, &to)?;
            }
        } else if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Copy a single path to an exact destination, creating parent directories only
/// when the caller created them. Used to redo a paste.
pub fn copy_to(src: &Path, dst: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(src)?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, dst)?;
            return Ok(());
        }
        #[cfg(not(unix))]
        {
            let _ = target;
        }
    }
    if meta.is_dir() {
        copy_dir_recursive(src, dst)
    } else {
        fs::copy(src, dst)?;
        Ok(())
    }
}

pub fn trash_paths(paths: &[PathBuf]) -> io::Result<Vec<TrashItem>> {
    let base = crate::config::xdg_data_home().join("Trash");
    fs::create_dir_all(base.join("files"))?;
    fs::create_dir_all(base.join("info"))?;
    let date = timestamp();
    let mut out = Vec::new();
    for p in paths {
        if !p.exists() {
            continue;
        }
        let name = p
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "unnamed".to_string());
        let (dest, dest_name) = unique_name(&base.join("files"), &name);
        move_path(p, &dest)?;
        let info = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            percent_encode(&p.to_string_lossy()),
            date
        );
        fs::write(base.join("info").join(format!("{dest_name}.trashinfo")), info)?;
        out.push(TrashItem {
            original: p.clone(),
            trashed: dest,
        });
    }
    Ok(out)
}

/// Decode the percent escapes used by the freedesktop trash info files.
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if let Some(hex) = s.get(i + 1..i + 3) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Restore one item from the local trash back to the path recorded in its
/// `.trashinfo` file. Returns the restored path.
pub fn trash_restore(path: &Path) -> io::Result<PathBuf> {
    let base = crate::config::xdg_data_home().join("Trash");
    let files = base.join("files");
    if !path.starts_with(&files) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a trash file",
        ));
    }
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let info_path = base.join("info").join(format!("{name}.trashinfo"));
    let info = fs::read_to_string(&info_path)?;
    let original = info
        .lines()
        .find_map(|line| line.strip_prefix("Path="))
        .map(|value| PathBuf::from(percent_decode(value.trim())))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "trash info has no Path"))?;
    if original.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", original.display()),
        ));
    }
    if let Some(parent) = original.parent() {
        fs::create_dir_all(parent)?;
    }
    move_path(path, &original)?;
    let _ = fs::remove_file(info_path);
    Ok(original)
}

pub fn restore_item(item: &TrashItem) -> io::Result<()> {
    if item.original.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", item.original.display()),
        ));
    }
    if let Some(parent) = item.original.parent() {
        fs::create_dir_all(parent)?;
    }
    move_path(&item.trashed, &item.original)?;
    if let Some(name) = item.trashed.file_name() {
        let info = crate::config::xdg_data_home()
            .join("Trash/info")
            .join(format!("{}.trashinfo", name.to_string_lossy()));
        let _ = fs::remove_file(info);
    }
    Ok(())
}

pub fn delete_paths(paths: &[PathBuf]) -> io::Result<usize> {
    let trash_files = crate::config::xdg_data_home().join("Trash/files");
    let mut removed = 0;
    for path in paths {
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_dir() {
            fs::remove_dir_all(path)?;
        } else {
            fs::remove_file(path)?;
        }
        if path.starts_with(&trash_files) {
            if let Some(name) = path.file_name() {
                let info = crate::config::xdg_data_home()
                    .join("Trash/info")
                    .join(format!("{}.trashinfo", name.to_string_lossy()));
                let _ = fs::remove_file(info);
            }
        }
        removed += 1;
    }
    Ok(removed)
}

pub fn remove_created(path: &Path) -> io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

pub fn create_dir(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let p = dir.join(name);
    fs::create_dir(&p)?;
    Ok(p)
}

pub fn create_file(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let p = dir.join(name);
    fs::OpenOptions::new().write(true).create_new(true).open(&p)?;
    Ok(p)
}

pub fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        home_dir().join(rest)
    } else if path == "~" {
        home_dir()
    } else {
        PathBuf::from(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn entry(name: &str, is_dir: bool, size: u64, age: u64) -> Entry {
        Entry {
            name: name.to_string(),
            path: PathBuf::from(name),
            is_dir,
            is_symlink: false,
            size,
            modified: Some(UNIX_EPOCH + Duration::from_secs(1_000_000 - age)),
            mode: 0o644,
        }
    }

    #[test]
    fn duplicate_names_follow_superfile_style() {
        let dir = std::env::temp_dir().join(format!("spf-uniq-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_dest(&dir, "file.txt"), dir.join("file.txt"));
        std::fs::write(dir.join("file.txt"), b"x").unwrap();
        assert_eq!(unique_dest(&dir, "file.txt"), dir.join("file(1).txt"));
        std::fs::write(dir.join("file(1).txt"), b"x").unwrap();
        assert_eq!(unique_dest(&dir, "file.txt"), dir.join("file(2).txt"));
        std::fs::write(dir.join("team(3).txt"), b"x").unwrap();
        assert_eq!(unique_dest(&dir, "team(3).txt"), dir.join("team(4).txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sort_keeps_dirs_first() {
        let mut entries = vec![
            entry("b.txt", false, 30, 1),
            entry("dir", true, 0, 2),
            entry("a.txt", false, 10, 3),
        ];
        sort_entries(&mut entries, SortKey::Name, false, false);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["dir", "a.txt", "b.txt"]);

        sort_entries(&mut entries, SortKey::Name, true, false);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["dir", "b.txt", "a.txt"]);
    }

    #[test]
    fn sort_size_and_time() {
        let mut entries = vec![
            entry("small", false, 10, 3),
            entry("large", false, 40, 1),
            entry("mid", false, 20, 2),
        ];
        sort_entries(&mut entries, SortKey::Size, false, false);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["large", "mid", "small"]);

        sort_entries(&mut entries, SortKey::Time, false, false);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["large", "mid", "small"]);
    }

    #[test]
    fn sort_keys_parse() {
        assert_eq!(SortKey::parse("MTIME"), Some(SortKey::Time));
        assert_eq!(SortKey::parse("nope"), None);
    }
}
