//! Shared image preview cache with Yazi.
//!
//! Yazi stores downscaled previews in a flat temp directory, with each file
//! named by a 128-bit xxHash of its path and `stat` signature encoded as
//! unpadded base32. We read from that cache first and write new previews into
//! it, so Yazi and Zenithfile share one set of decoded images.
//!
//! The layout mirrors Yazi v26.9.1 (`FileSig` + `ChaSig` + `skip`).

use std::collections::hash_map::DefaultHasher;
use std::env;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};
use twox_hash::XxHash3_128;

/// Directory Yazi uses for previews (`$TMPDIR/yazi-$UID` by default).
pub fn cache_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(resolve_cache_dir).clone()
}

fn resolve_cache_dir() -> PathBuf {
    let yazi_home = env::var_os("YAZI_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let config_dir = yazi_home.or_else(default_yazi_config_dir);
    let configured = config_dir
        .as_deref()
        .map(|dir| dir.join("yazi.toml"))
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| parse_preview_cache_dir(&text));
    let dir = configured.unwrap_or_else(|| {
        let uid = unsafe { libc::getuid() };
        env::temp_dir().join(format!("yazi-{uid}"))
    });
    let _ = fs::create_dir_all(&dir);
    dir
}

fn default_yazi_config_dir() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("yazi"))
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".config/yazi"))
        })
}

/// Preview limits from Yazi's `[preview]` config: (max_width, max_height, quality).
pub fn preview_settings() -> (u32, u32, u8) {
    static SETTINGS: OnceLock<(u32, u32, u8)> = OnceLock::new();
    *SETTINGS.get_or_init(|| {
        let text = default_yazi_config_dir()
            .map(|dir| dir.join("yazi.toml"))
            .and_then(|path| fs::read_to_string(path).ok())
            .unwrap_or_default();
        let (w, h, q) = parse_preview_settings(&text);
        (w.min(3840), h.min(2160), q.clamp(1, 100))
    })
}

fn parse_preview_cache_dir(text: &str) -> Option<PathBuf> {
    let value = preview_value(text, "cache_dir")?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn parse_preview_settings(text: &str) -> (u32, u32, u8) {
    let max_width = preview_value(text, "max_width")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1920);
    let max_height = preview_value(text, "max_height")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1080);
    let quality = preview_value(text, "image_quality")
        .and_then(|v| v.parse().ok())
        .unwrap_or(90);
    (max_width, max_height, quality)
}

fn preview_value(text: &str, key: &str) -> Option<String> {
    let mut in_preview = false;
    for line in text.lines() {
        let line = strip_comment(line).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            in_preview = rest
                .split(']')
                .next()
                .is_some_and(|s| s.trim() == "preview");
            continue;
        }
        if !in_preview {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim() != key {
            continue;
        }
        let v = unquote(v.trim());
        return Some(v);
    }
    None
}

fn strip_comment(value: &str) -> &str {
    let mut quote = None;
    for (i, c) in value.char_indices() {
        match c {
            '"' | '\'' if quote.is_none() => quote = Some(c),
            c if quote == Some(c) => quote = None,
            '#' if quote.is_none() => return &value[..i],
            _ => {}
        }
    }
    value
}

fn unquote(value: &str) -> String {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        let inner = &value[1..value.len() - 1];
        return if bytes[0] == b'"' {
            inner.replace("\\\"", "\"").replace("\\\\", "\\")
        } else {
            inner.to_owned()
        };
    }
    value.to_owned()
}

fn ctime(meta: &fs::Metadata) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::new(meta.ctime() as u64, meta.ctime_nsec() as u32))
}

/// Yazi's cache path for `path`, or `None` when its metadata cannot be read.
pub fn target(path: &Path) -> Option<PathBuf> {
    let meta = fs::metadata(path).ok()?;
    let name = entry_name(
        path,
        meta.len(),
        meta.created().ok(),
        ctime(&meta),
        meta.modified().ok(),
    );
    Some(cache_dir().join(name))
}

/// Yazi's key: `Url::Regular` discriminant, `Path::hash`, then its `ChaSig`
/// (length, birth/change/modified times), then the preview `skip` offset.
fn entry_name(
    path: &Path,
    len: u64,
    btime: Option<SystemTime>,
    ctime: Option<SystemTime>,
    mtime: Option<SystemTime>,
) -> String {
    struct Hash128(XxHash3_128);

    impl Hasher for Hash128 {
        fn write(&mut self, bytes: &[u8]) {
            self.0.write(bytes);
        }

        fn finish(&self) -> u64 {
            self.0.finish_128() as u64
        }
    }

    let mut h = Hash128(XxHash3_128::new());
    0usize.hash(&mut h);
    path.hash(&mut h);
    len.hash(&mut h);
    btime.hash(&mut h);
    ctime.hash(&mut h);
    mtime.hash(&mut h);
    0usize.hash(&mut h);
    base32(&h.0.finish_128().to_be_bytes())
}

/// RFC 4648 base32 without padding (Yazi's `BASE32_NOPAD`).
fn base32(data: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::with_capacity(data.len().div_ceil(5) * 8);
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for &byte in data {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Ensure a Yazi cache entry for a video thumbnail exists and return its path.
pub fn ensure_video(path: &Path) -> Option<PathBuf> {
    let target = target(path)?;
    if nonempty(&target) {
        return Some(target);
    }
    let dir = cache_dir();
    fs::create_dir_all(&dir).ok()?;
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".zenithfile-video-{}-{seq}.jpg", std::process::id()));
    let (max_w, max_h, _) = preview_settings();
    let attempt = |seek: &str| -> bool {
        let scale = format!(
            "scale=min({max_w}\\,iw):min({max_h}\\,ih):force_original_aspect_ratio=decrease"
        );
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-ss", seek, "-i"])
            .arg(path)
            .args(["-frames:v", "1", "-an", "-q:v", "2", "-vf", &scale])
            .arg(&tmp)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        status.map(|s| s.success()).unwrap_or(false) && nonempty(&tmp)
    };
    let ok = attempt("0") || attempt("1");
    if !ok {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    if fs::rename(&tmp, &target).is_err() {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    Some(target)
}

/// Decode a source image, apply its EXIF orientation, and resize to fit
/// `max_w` x `max_h` only when it is larger.
fn decode_source(path: &Path) -> Option<DynamicImage> {
    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    if orientation != Orientation::NoTransforms {
        img.apply_orientation(orientation);
    }
    Some(img)
}

fn cap_size(img: &DynamicImage, max_w: u32, max_h: u32) -> DynamicImage {
    let (iw, ih) = (img.width().max(1), img.height().max(1));
    if iw <= max_w && ih <= max_h {
        return img.clone();
    }
    let scale = (max_w as f32 / iw as f32).min(max_h as f32 / ih as f32);
    let nw = ((iw as f32 * scale).round() as u32).max(1);
    let nh = ((ih as f32 * scale).round() as u32).max(1);
    // thumbnail_exact uses a fast box filter for downscaling; it is several
    // times faster than a general Triangle/Lanczos resize and still smooth.
    img.thumbnail_exact(nw, nh)
}

fn fit_image(img: &DynamicImage, max_w: u32, max_h: u32) -> DynamicImage {
    let (iw, ih) = (img.width().max(1), img.height().max(1));
    let scale = (max_w as f32 / iw as f32)
        .min(max_h as f32 / ih as f32)
        .min(1.0);
    if scale < 0.999 {
        let nw = ((iw as f32 * scale).round() as u32).max(1);
        let nh = ((ih as f32 * scale).round() as u32).max(1);
        img.thumbnail_exact(nw, nh)
    } else {
        img.clone()
    }
}

fn encode(img: &DynamicImage, ext: &str, quality: u8) -> io::Result<Vec<u8>> {
    use image::codecs::jpeg::JpegEncoder;
    use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
    let mut buf = Vec::new();
    if ext == "png" {
        // Fast + Sub is about 5x faster than the default adaptive filter and
        // only a few percent larger, which keeps Kitty transmit quick too.
        img.write_with_encoder(PngEncoder::new_with_quality(
            &mut buf,
            CompressionType::Fast,
            PngFilter::Sub,
        ))
        .map_err(io::Error::other)?;
    } else {
        img.write_with_encoder(JpegEncoder::new_with_quality(&mut buf, quality))
            .map_err(io::Error::other)?;
    }
    Ok(buf)
}

fn write_entry(target: &Path, bytes: &[u8]) -> io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = target
        .parent()
        .ok_or_else(|| io::Error::other("cache target has no parent"))?;
    fs::create_dir_all(dir)?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other("cache target has no file name"))?
        .to_string_lossy();
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.{}.{n}.tmp", std::process::id()));
    if let Err(err) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if target.parent() == Some(fitted_dir().as_path()) {
        prune_fitted(fitted_dir().as_path(), MAX_FITTED_FILES, MAX_FITTED_BYTES);
    }
    Ok(())
}

/// Folder for the images fitted to the preview cell size.
fn fitted_dir() -> PathBuf {
    env::temp_dir().join("zenithfile-kitty")
}

const MAX_FITTED_FILES: usize = 512;
const MAX_FITTED_BYTES: u64 = 64 * 1024 * 1024;

/// Best-effort eviction so the fitted preview cache cannot grow without
/// bound: delete the oldest files until the folder has at most `max_files`
/// files and at most `max_bytes` bytes.
fn prune_fitted(dir: &Path, max_files: usize, max_bytes: u64) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, SystemTime, u64)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("tmp") {
                return None;
            }
            let meta = e.metadata().ok()?;
            Some((p, meta.modified().ok()?, meta.len()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, _, len)| *len).sum();
    if files.len() <= max_files && total <= max_bytes {
        return;
    }
    files.sort_by_key(|(_, t, _)| *t);
    let mut count = files.len();
    for (path, _, len) in files {
        if count <= max_files && total <= max_bytes {
            break;
        }
        let _ = fs::remove_file(path);
        count -= 1;
        total = total.saturating_sub(len);
    }
}

/// Extract one frame from a video at `seek` seconds, scaled to fit the box.
fn extract_video_frame(source: &Path, seek: f64, max_w: u32, max_h: u32, tmp: &Path) -> bool {
    let scale = format!(
        "scale=min({max_w}\\,iw):min({max_h}\\,ih):force_original_aspect_ratio=decrease"
    );
    let status = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-ss", &format!("{seek:.3}"), "-i"])
        .arg(source)
        .args(["-frames:v", "1", "-an", "-q:v", "2", "-vf", &scale])
        .arg(tmp)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    status.map(|s| s.success()).unwrap_or(false) && nonempty(tmp)
}

/// Render the first page of a PDF with pdftoppm. Returns the rendered image.
fn render_pdf(source: &Path, max_w: u32, max_h: u32, out_png: &Path) -> Option<DynamicImage> {
    let prefix = out_png.with_extension("");
    let _ = fs::remove_file(out_png);
    let scale = max_w.max(max_h).to_string();
    let status = std::process::Command::new("pdftoppm")
        .args([
            "-png",
            "-f",
            "1",
            "-l",
            "1",
            "-singlefile",
            "-scale-to",
            &scale,
        ])
        .arg(source)
        .arg(&prefix)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    decode_cached(out_png)
}

/// Encode a fitted image for disk. Sixel only needs the pixels, so opaque
/// images are stored as JPEG (about 8x smaller than PNG and faster to decode).
/// Kitty transmits PNG, so `jpeg` is false there and PNG is always used.
fn fitted_format(fitted: &DynamicImage, jpeg: bool) -> (&'static str, Vec<u8>) {
    if jpeg && !fitted.color().has_alpha() {
        ("jpg", encode(fitted, "jpg", 92).unwrap_or_default())
    } else {
        ("png", encode(fitted, "png", 90).unwrap_or_default())
    }
}

/// Build (or reuse) an image sized to fit `max_w` x `max_h` pixels for the
/// preview. This runs on the image worker thread; the resulting path is cached
/// under the temp directory so repeated views are instant. When `jpeg` is true
/// (Sixel terminals), opaque previews are stored as JPEG to save space.
pub fn prepare_png(
    source: &Path,
    video: bool,
    pdf: bool,
    seek: f64,
    max_w: u32,
    max_h: u32,
    jpeg: bool,
) -> Option<PathBuf> {
    let target = target(source)?;
    let max_w = max_w.max(16);
    let max_h = max_h.max(16);
    let dir = fitted_dir();
    fs::create_dir_all(&dir).ok()?;
    // Key the fitted image by the source signature, media kind, seek position,
    // box size and format, so a repeated view returns without decoding.
    let mut hasher = DefaultHasher::new();
    1u8.hash(&mut hasher);
    target.hash(&mut hasher);
    if let Ok(meta) = fs::metadata(source) {
        meta.len().hash(&mut hasher);
        meta.modified().ok().hash(&mut hasher);
    }
    video.hash(&mut hasher);
    pdf.hash(&mut hasher);
    if video {
        seek.to_bits().hash(&mut hasher);
    }
    max_w.hash(&mut hasher);
    max_h.hash(&mut hasher);
    jpeg.hash(&mut hasher);
    let hash = hasher.finish();
    let base = dir.join(format!("{hash:016x}"));
    for ext in ["jpg", "png"] {
        let hit = base.with_extension(ext);
        if nonempty(&hit) {
            return Some(hit);
        }
    }

    if pdf {
        // Reuse the shared Yazi cache when it already holds this page.
        let cached = if nonempty(&target) {
            decode_cached(&target)
        } else {
            None
        };
        let img = match cached {
            Some(img) => img,
            None => {
                let rendered_path = dir.join(format!(".pdf-{hash:016x}.png"));
                let rendered = render_pdf(source, max_w, max_h, &rendered_path)?;
                let _ = fs::remove_file(&rendered_path);
                let (preview_w, preview_h, quality) = preview_settings();
                let capped = cap_size(&rendered, preview_w, preview_h);
                let ext = if capped.color().has_alpha() { "png" } else { "jpg" };
                if let Ok(bytes) = encode(&capped, ext, quality) {
                    let _ = write_entry(&target, &bytes);
                }
                rendered
            }
        };
        let fitted = fit_image(&img, max_w, max_h);
        let (ext, bytes) = fitted_format(&fitted, jpeg);
        if bytes.is_empty() {
            return None;
        }
        let out = base.with_extension(ext);
        write_entry(&out, &bytes).ok()?;
        return Some(out);
    }

    if video {
        if seek > 0.001 {
            let tmp = dir.join(format!(".vid-{hash:016x}.jpg"));
            let ok = extract_video_frame(source, seek, max_w, max_h, &tmp);
            let img = if ok { decode_cached(&tmp) } else { None };
            let _ = fs::remove_file(&tmp);
            let img = img?;
            let fitted = fit_image(&img, max_w, max_h);
            let (ext, bytes) = fitted_format(&fitted, jpeg);
            if bytes.is_empty() {
                return None;
            }
            let out = base.with_extension(ext);
            write_entry(&out, &bytes).ok()?;
            return Some(out);
        }
        let cached = if nonempty(&target) {
            target
        } else {
            ensure_video(source)?
        };
        let img = decode_cached(&cached)?;
        let fitted = fit_image(&img, max_w, max_h);
        let (ext, bytes) = fitted_format(&fitted, jpeg);
        if bytes.is_empty() {
            return None;
        }
        let out = base.with_extension(ext);
        write_entry(&out, &bytes).ok()?;
        return Some(out);
    }

    // Reuse an existing Yazi cache entry whenever it decodes cleanly.
    let cached = if nonempty(&target) {
        match decode_cached(&target) {
            Some(img) => Some(img),
            None => {
                let _ = fs::remove_file(&target);
                None
            }
        }
    } else {
        None
    };
    if let Some(img) = cached {
        let fitted = fit_image(&img, max_w, max_h);
        let (ext, bytes) = fitted_format(&fitted, jpeg);
        if bytes.is_empty() {
            return None;
        }
        let out = base.with_extension(ext);
        write_entry(&out, &bytes).ok()?;
        return Some(out);
    }

    // Cold image: decode the source once, resize once for Yazi's shared cache,
    // then build the fitted PNG from that same decoded image while the Yazi
    // cache JPEG encodes in parallel on another core.
    let source_img = decode_source(source)?;
    let (preview_w, preview_h, quality) = preview_settings();
    let capped = cap_size(&source_img, preview_w, preview_h);
    let ext = if capped.color().has_alpha() { "png" } else { "jpg" };
    let fitted_bytes = std::thread::scope(|scope| {
        let cache_writer = scope.spawn(|| {
            if let Ok(bytes) = encode(&capped, ext, quality) {
                let _ = write_entry(&target, &bytes);
            }
        });
        let fitted = fit_image(&capped, max_w, max_h);
        let (fitted_ext, bytes) = fitted_format(&fitted, jpeg);
        let _ = cache_writer.join();
        (fitted_ext, bytes)
    });
    let (fitted_ext, bytes) = fitted_bytes;
    if bytes.is_empty() {
        return None;
    }
    let out = base.with_extension(fitted_ext);
    write_entry(&out, &bytes).ok()?;
    Some(out)
}

fn decode_cached(path: &Path) -> Option<DynamicImage> {
    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    reader.decode().ok()
}

fn nonempty(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_existing_yazi_cache_entry() {
        let dir = env::temp_dir().join(format!("zenithfile-yazi-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source.png");
        let black = DynamicImage::new_rgb8(64, 64);
        fs::write(&src, encode(&black, "png", 90).unwrap()).unwrap();
        let target = target(&src).unwrap();
        let _ = fs::remove_file(&target);

        let first = prepare_png(&src, false, false, 0.0, 32, 32, false).unwrap();
        assert!(nonempty(&target));
        // Replace Yazi's cache entry with a blue image. A second preview must
        // read that entry instead of re-encoding the black source file.
        let blue = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            64,
            image::Rgba([0, 0, 255, 255]),
        ));
        fs::write(&target, encode(&blue, "png", 90).unwrap()).unwrap();
        let _ = fs::remove_file(&first);
        let out = prepare_png(&src, false, false, 0.0, 32, 32, false).unwrap();
        let decoded = image::open(&out).unwrap().to_rgb8();
        let pixel = decoded.get_pixel(0, 0);
        assert!(pixel[2] > 200 && pixel[0] < 40, "expected blue cache image, got {pixel:?}");
        let _ = fs::remove_file(&out);
        let _ = fs::remove_file(&target);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sixel_mode_stores_opaque_previews_as_jpeg() {
        let dir = env::temp_dir().join(format!("zenithfile-jpeg-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source.png");
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(64, 64, image::Rgb([10, 20, 30])));
        fs::write(&src, encode(&img, "png", 90).unwrap()).unwrap();
        let target = target(&src).unwrap();
        let _ = fs::remove_file(&target);
        let out = prepare_png(&src, false, false, 0.0, 64, 64, true).expect("sixel preview");
        assert_eq!(out.extension().and_then(|e| e.to_str()), Some("jpg"));
        assert!(nonempty(&out));
        let _ = fs::remove_file(&out);
        let _ = fs::remove_file(&target);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn renders_pdf_and_seeks_video_frames() {
        let has = |name: &str| {
            std::process::Command::new(name)
                .arg("-version")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
                || std::process::Command::new(name)
                    .arg("--version")
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
        };
        let dir = env::temp_dir().join(format!("zenithfile-media-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        if has("pdftoppm") {
            // Minimal one-page PDF with a blue square.
            let content = b"0.1 0.3 0.8 rg 20 20 160 160 re f\n";
            let comp = deflate_test(content);
            let mut pdf = b"%PDF-1.4\n".to_vec();
            let mut offsets = Vec::new();
            for obj in [
                b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n".to_vec(),
                b"2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n".to_vec(),
                b"3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << >> >> endobj\n".to_vec(),
                {
                    let mut o = format!(
                        "4 0 obj << /Length {} /Filter /FlateDecode >> stream\n",
                        comp.len()
                    )
                    .into_bytes();
                    o.extend_from_slice(&comp);
                    o.extend_from_slice(b"\nendstream\nendobj\n");
                    o
                },
            ] {
                offsets.push(pdf.len());
                pdf.extend_from_slice(&obj);
            }
            let xref = pdf.len();
            pdf.extend_from_slice(format!("xref\n0 5\n0000000000 65535 f \n").as_bytes());
            for off in offsets {
                pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
            }
            pdf.extend_from_slice(
                format!("trailer << /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
            );
            let src = dir.join("sample.pdf");
            fs::write(&src, &pdf).unwrap();
            let target = target(&src).unwrap();
            let _ = fs::remove_file(&target);
            let out = prepare_png(&src, false, true, 0.0, 64, 64, false).expect("pdf preview png");
            assert!(nonempty(&out));
            assert!(nonempty(&target), "pdf preview should fill the shared Yazi cache");
            let img = image::open(&out).unwrap();
            assert!(img.width() <= 64 && img.height() <= 64);
            let _ = fs::remove_file(&out);
            let _ = fs::remove_file(&target);
        }

        if has("ffmpeg") {
            let video = dir.join("clip.mp4");
            let status = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
                .arg("testsrc=duration=2:size=96x64:rate=5")
                .args(["-pix_fmt", "yuv420p"])
                .arg(&video)
                .status()
                .unwrap();
            if status.success() {
                let first = prepare_png(&video, true, false, 0.0, 96, 64, false).expect("video frame 0");
                let later = prepare_png(&video, true, false, 1.0, 96, 64, false).expect("video frame 1s");
                assert!(nonempty(&first) && nonempty(&later));
                assert_ne!(first, later);
                assert_ne!(
                    fs::read(&first).unwrap(),
                    fs::read(&later).unwrap(),
                    "seeking must produce a different frame"
                );
                let _ = fs::remove_file(&first);
                let _ = fs::remove_file(&later);
                if let Some(target) = target(&video) {
                    let _ = fs::remove_file(&target);
                }
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// Tiny zlib stream (stored blocks) for the PDF test; avoids a flate dependency.
    fn deflate_test(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x78, 0x01];
        let blocks: Vec<&[u8]> = data.chunks(65535).collect();
        for (i, block) in blocks.iter().enumerate() {
            let last = i + 1 == blocks.len();
            out.push(if last { 1 } else { 0 });
            let len = block.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(block);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        out.extend_from_slice(&((b << 16) | a).to_be_bytes());
        out
    }

    #[test]
    fn prunes_oldest_fitted_files() {
        let dir = env::temp_dir().join(format!("zenithfile-prune-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..6 {
            let p = dir.join(format!("{i}.png"));
            fs::write(&p, b"x").unwrap();
            // Give each file a distinct mtime: 0 is the oldest, 5 the newest.
            let t = UNIX_EPOCH + Duration::from_secs(1_700_000_000 + i);
            let ft = fs::FileTimes::new().set_modified(t);
            fs::OpenOptions::new().write(true).open(&p).unwrap().set_times(ft).unwrap();
        }
        prune_fitted(&dir, 4, u64::MAX);
        assert!(dir.join("0.png").exists() == false);
        assert!(dir.join("1.png").exists() == false);
        for i in 2..6 {
            assert!(dir.join(format!("{i}.png")).exists());
        }
        // Byte cap deletes the oldest remaining files too.
        prune_fitted(&dir, 4, 2);
        assert!(dir.join("2.png").exists() == false);
        assert!(dir.join("3.png").exists() == false);
        assert!(dir.join("4.png").exists());
        assert!(dir.join("5.png").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn base32_matches_rfc4648() {
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32(&[0; 16]).len(), 26);
        assert_eq!(base32(&[0xff; 16]), "77777777777777777777777774");
    }

    #[test]
    fn entry_name_matches_yazi() {
        let path = Path::new("/tmp/nnnyaz-yazi-test.png");
        let ctime = UNIX_EPOCH.checked_add(Duration::new(1_700_000_000, 123_456_789));
        let mtime = UNIX_EPOCH.checked_add(Duration::new(1_700_000_001, 987_654_321));
        assert_eq!(
            entry_name(path, 123_456, None, ctime, mtime),
            "226IEUXULL74CUWKP65W2HPH3Q"
        );
    }

    #[test]
    fn parses_preview_config() {
        let text = "[preview]\nmax_width = 1600\nmax_height = 900\nimage_quality = 80\ncache_dir = \"/tmp/yazi-cache\" # note\n";
        assert_eq!(parse_preview_settings(text), (1600, 900, 80));
        assert_eq!(
            parse_preview_cache_dir(text),
            Some(PathBuf::from("/tmp/yazi-cache"))
        );
        assert_eq!(parse_preview_cache_dir("[preview]\ncache_dir = \"\"\n"), None);
        assert_eq!(
            parse_preview_cache_dir("[other]\ncache_dir = \"/nope\"\n"),
            None
        );
    }
}
