use std::fs;
use std::io;
use std::path::{Path, PathBuf};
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
    pub readonly: bool,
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
        let (is_dir, size, modified, mode, readonly) = match meta {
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
                (
                    m.is_dir(),
                    m.len(),
                    m.modified().ok(),
                    mode,
                    m.permissions().readonly(),
                )
            }
            None => (false, 0, None, 0, false),
        };
        out.push(Entry {
            name,
            path,
            is_dir,
            is_symlink,
            size,
            modified,
            mode,
            readonly,
        });
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} B", bytes)
    } else {
        format!("{:.1} {}", v, UNITS[unit])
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
    std::process::Command::new("date")
        .arg("+%Y-%m-%dT%H:%M:%S")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "1970-01-01T00:00:00".to_string())
}

fn percent_encode(s: &str) -> String {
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

fn unique_dest(dir: &Path, name: &str) -> PathBuf {
    let mut candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string());
    let ext = Path::new(name)
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let mut n = 1;
    loop {
        candidate = dir.join(format!("{} copy{}{}", stem, if n == 1 { String::new() } else { format!(" {}", n) }, ext));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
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

pub fn trash_paths(paths: &[PathBuf]) -> io::Result<Vec<TrashItem>> {
    let base = home_dir().join(".local/share/Trash");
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
        let info = home_dir()
            .join(".local/share/Trash/info")
            .join(format!("{}.trashinfo", name.to_string_lossy()));
        let _ = fs::remove_file(info);
    }
    Ok(())
}

/// Copy paths into `dest_dir`, returning the created paths.
pub fn copy_paths(paths: &[PathBuf], dest_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut created = Vec::new();
    for src in paths {
        if !src.exists() {
            continue;
        }
        if src.is_dir() && dest_dir.starts_with(src) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot paste a directory into itself",
            ));
        }
        let name = src
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "unnamed".to_string());
        let dest = unique_dest(dest_dir, &name);
        if src.is_dir() {
            copy_dir_recursive(src, &dest)?;
        } else {
            fs::copy(src, &dest)?;
        }
        created.push(dest);
    }
    Ok(created)
}

/// Move paths into `dest_dir`, returning (from, to) pairs.
pub fn move_paths(paths: &[PathBuf], dest_dir: &Path) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    let mut moved = Vec::new();
    for src in paths {
        if !src.exists() {
            continue;
        }
        if src.is_dir() && dest_dir.starts_with(src) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot paste a directory into itself",
            ));
        }
        let name = src
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "unnamed".to_string());
        let dest = unique_dest(dest_dir, &name);
        move_path(src, &dest)?;
        moved.push((src.clone(), dest));
    }
    Ok(moved)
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
