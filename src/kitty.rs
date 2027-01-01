//! Kitty graphics protocol support for full-resolution image previews.
//!
//! Images are transmitted as PNG with `a=t,f=100,t=d`, then placed over the
//! preview rectangle with `a=p`. Inside tmux the same sequences are wrapped in
//! tmux's DCS passthrough when `allow-passthrough` is on. When the terminal or
//! tmux setup cannot carry the protocol the caller falls back to chafa art.

use ratatui::layout::Rect;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const IMAGE_ID: u32 = 1;
const PLACEMENT_ID: u32 = 1;

struct TmuxMode {
    in_tmux: bool,
}

fn tmux_mode() -> TmuxMode {
    static MODE: OnceLock<TmuxMode> = OnceLock::new();
    let mode = MODE.get_or_init(|| TmuxMode {
        // Kitty can set `TMUX=` to an empty string in kitty.conf; only a
        // non-empty value means this process really runs inside tmux.
        in_tmux: tmux_env_active(std::env::var_os("TMUX").as_deref()),
    });
    TmuxMode {
        in_tmux: mode.in_tmux,
    }
}

/// An empty `TMUX=` (set by kitty.conf `env TMUX=`) is not tmux.
fn tmux_env_active(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

fn tmux_target_args() -> Vec<String> {
    if let Ok(pane) = std::env::var("TMUX_PANE") {
        if !pane.is_empty() {
            return vec!["-t".into(), pane];
        }
    }
    Vec::new()
}

fn tmux_display(format: &str) -> Option<String> {
    let mut cmd = Command::new("tmux");
    cmd.args(["display-message", "-p"]);
    cmd.args(tmux_target_args());
    cmd.arg(format);
    let out = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

pub(crate) fn tmux_passthrough_enabled() -> bool {
    // Check the effective value first, so a pane-level
    // `set -p allow-passthrough on` also counts.
    let value = tmux_display("#{allow-passthrough}")
        .map(|value| value.to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            Command::new("tmux")
                .args(["show-options", "-gv", "allow-passthrough"])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_ascii_lowercase())
        });
    matches!(value.as_deref(), Some("on" | "all"))
}

pub(crate) fn tmux_client_term() -> String {
    tmux_display("#{client_termname}").unwrap_or_default()
}

/// Cell size of the attached tmux client. tmux does not answer `CSI 16 t`,
/// so ask tmux instead of falling back to a too-large generic cell size.
pub(crate) fn tmux_client_cell_size() -> Option<(f32, f32)> {
    let text = tmux_display("#{client_cell_width}x#{client_cell_height}")?;
    let (w, h) = text.split_once('x')?;
    let w: f32 = w.trim().parse().ok()?;
    let h: f32 = h.trim().parse().ok()?;
    (w > 0.0 && h > 0.0).then_some((w, h))
}

/// True when tmux itself draws Sixel (tmux 3.8 built with Sixel) and the
/// attached client advertised Sixel. Plain Sixel then goes to tmux directly.
pub(crate) fn tmux_native_sixel() -> bool {
    static NATIVE: OnceLock<bool> = OnceLock::new();
    *NATIVE.get_or_init(|| {
        if !tmux_mode().in_tmux {
            return false;
        }
        let support = tmux_display("#{sixel_support}").unwrap_or_default();
        let features = tmux_display("#{client_termfeatures}").unwrap_or_default();
        support.trim() == "1"
            && features
                .split(',')
                .any(|feature| feature.trim() == "sixel")
    })
}

/// Enable pane passthrough only for a Kitty-family tmux client and only when
/// it is effectively off. Returns a guard that restores the earlier pane
/// option when dropped.
pub(crate) struct TmuxPassthrough {
    original: Option<String>,
    restored: bool,
}

impl TmuxPassthrough {
    pub(crate) fn restore(mut self) {
        self.restore_inner();
    }

    fn restore_inner(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;
        let mut cmd = Command::new("tmux");
        match &self.original {
            None => {
                cmd.args(["set", "-pu"]);
                cmd.args(tmux_target_args());
                cmd.arg("allow-passthrough");
            }
            Some(value) => {
                cmd.args(["set", "-p"]);
                cmd.args(tmux_target_args());
                cmd.args(["allow-passthrough", value]);
            }
        }
        let _ = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

impl Drop for TmuxPassthrough {
    fn drop(&mut self) {
        self.restore_inner();
    }
}

pub(crate) fn prepare_tmux_passthrough() -> Option<TmuxPassthrough> {
    if !tmux_mode().in_tmux {
        return None;
    }
    if !looks_like_kitty_terminal(&tmux_client_term()) {
        return None;
    }
    if tmux_passthrough_enabled() {
        return None;
    }
    let mut show = Command::new("tmux");
    show.args(["show-options", "-p", "-v"]);
    show.args(tmux_target_args());
    show.arg("allow-passthrough");
    let output = show
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let original = if output.status.success() {
        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!value.is_empty()).then_some(value)
    } else {
        None
    };
    let mut set = Command::new("tmux");
    set.args(["set", "-p"]);
    set.args(tmux_target_args());
    set.args(["allow-passthrough", "on"]);
    if !set
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
    {
        return None;
    }
    Some(TmuxPassthrough {
        original,
        restored: false,
    })
}

fn looks_like_kitty_terminal(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    // foot uses Sixel, not the Kitty graphics protocol.
    ["ghostty", "kitty", "wezterm", "rio", "contour"]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// True when this process runs inside Herdr, which renders Kitty graphics for
/// its panes. Herdr sets `TERM_PROGRAM=herdr` and a generic `TERM`, so the
/// terminal name checks alone miss the outer Ghostty/Kitty client.
fn herdr_active() -> bool {
    ["HERDR_ENV", "HERDR_PANE_ID", "HERDR_SOCKET_PATH"]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()))
}

fn looks_like_sixel_terminal(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("foot") || lower.contains("sixel")
}

/// True when the outer terminal can show Kitty graphics and tmux (if present)
/// lets the escape sequences pass through.
pub fn supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        if tmux_mode().in_tmux {
            if !tmux_passthrough_enabled() {
                return false;
            }
            let client = tmux_client_term();
            return looks_like_kitty_terminal(&client);
        }
        // Kitty-family env vars are set by the terminal itself, even when TERM
        // was overridden. The CSI 16 t reply is a second proof.
        for var in [
            "KITTY_WINDOW_ID",
            "KITTY_PID",
            "KITTY_LISTEN_ON",
            "KITTY_INSTALLATION_DIR",
        ] {
            if std::env::var_os(var).is_some() {
                return true;
            }
        }
        let term = std::env::var("TERM").unwrap_or_default();
        let program = std::env::var("TERM_PROGRAM").unwrap_or_default();
        if looks_like_kitty_terminal(&format!("{term} {program}")) {
            return true;
        }
        // Herdr is a multiplexer: its client renders Kitty graphics for the
        // pane, while TERM/TERM_PROGRAM describe Herdr itself.
        if herdr_active() {
            return true;
        }
        // Ghostty started from another terminal keeps this variable; only
        // trust it when the terminal does not say it is a Sixel terminal.
        if !looks_like_sixel_terminal(&format!("{term} {program}"))
            && std::env::var_os("GHOSTTY_RESOURCES_DIR").is_some_and(|value| !value.is_empty())
        {
            return true;
        }
        false
    })
}

pub fn in_tmux() -> bool {
    tmux_mode().in_tmux
}

// Cell width / cell height, stored as f32 bits. Zero means "not detected".
static CELL_ASPECT_BITS: AtomicU32 = AtomicU32::new(0);
static CELL_W: AtomicU32 = AtomicU32::new(0);
static CELL_H: AtomicU32 = AtomicU32::new(0);
static CELL_REPORTED: AtomicBool = AtomicBool::new(false);
static SIXEL_REPORTED: AtomicBool = AtomicBool::new(false);

/// Cell size in pixels, used to size preview images for crisp rendering.
/// Falls back to a typical 10x20 cell when the terminal did not answer.
pub fn cell_pixels() -> (u32, u32) {
    let w = CELL_W.load(Ordering::Relaxed);
    let h = CELL_H.load(Ordering::Relaxed);
    if w > 0 && h > 0 {
        (w, h)
    } else {
        (10, 20)
    }
}

fn cell_aspect() -> f32 {
    let bits = CELL_ASPECT_BITS.load(Ordering::Relaxed);
    if bits == 0 {
        0.5
    } else {
        f32::from_bits(bits)
    }
}

fn set_cell_aspect(aspect: f32) {
    if aspect.is_finite() && aspect > 0.1 && aspect < 2.0 {
        CELL_ASPECT_BITS.store(aspect.to_bits(), Ordering::Relaxed);
    }
}

/// Ask the terminal for its cell pixel size with `CSI 16 t` so placements can
/// keep the image's aspect ratio. Safe to call once after raw mode is on.
/// Ask the terminal for its cell pixel size (`CSI 16 t`) and device attributes
/// (`CSI c`) so placements keep the image's aspect ratio and Sixel support is
/// detected. Safe to call once after raw mode is on.
pub fn detect_cell_aspect() {
    // tmux does not answer the cell-size query and its DA1 reply reflects how
    // tmux itself was built, not the outer terminal. Ask tmux for the attached
    // client's cell size and skip the terminal queries inside tmux.
    if tmux_mode().in_tmux {
        if let Some((width, height)) = tmux_client_cell_size() {
            CELL_W.store(width.round() as u32, Ordering::Relaxed);
            CELL_H.store(height.round() as u32, Ordering::Relaxed);
            set_cell_aspect(width / height);
            CELL_REPORTED.store(true, Ordering::Relaxed);
        }
        return;
    }
    let mut out = io::stdout();
    if out.write_all(b"\x1b[16t\x1b[c").is_err() || out.flush().is_err() {
        return;
    }
    let deadline = Instant::now() + Duration::from_millis(150);
    let mut buf = Vec::new();
    let mut got_cells = false;
    let mut got_da1 = false;
    while Instant::now() < deadline && !(got_cells && got_da1) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let mut pfd = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut pfd, 1, remaining.as_millis().min(150) as i32) };
        if ready <= 0 {
            break;
        }
        let mut chunk = [0u8; 64];
        let n = unsafe { libc::read(0, chunk.as_mut_ptr() as *mut libc::c_void, chunk.len()) };
        if n <= 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n as usize]);
        if !got_cells {
            if let Some((width, height)) = parse_cell_size(&buf) {
                CELL_W.store(width.round() as u32, Ordering::Relaxed);
                CELL_H.store(height.round() as u32, Ordering::Relaxed);
                set_cell_aspect(width / height);
                CELL_REPORTED.store(true, Ordering::Relaxed);
                got_cells = true;
            }
        }
        if !got_da1 {
            if let Some(is_sixel) = parse_da1_sixel(&buf) {
                got_da1 = true;
                if is_sixel {
                    SIXEL_REPORTED.store(true, Ordering::Relaxed);
                }
            }
        }
    }
}

/// True when the terminal's DA1 reply (`ESC [ ? ... c`) listed attribute 4.
pub fn sixel_reported() -> bool {
    SIXEL_REPORTED.load(Ordering::Relaxed)
}

/// Parse `CSI ? ... c` and return whether it lists attribute 4 (Sixel).
pub fn parse_da1_sixel(bytes: &[u8]) -> Option<bool> {
    let start = bytes.windows(3).position(|w| w == b"\x1b[?")?;
    let rest = &bytes[start + 3..];
    let end = rest.iter().position(|&b| b == b'c')?;
    let body = std::str::from_utf8(&rest[..end]).ok()?;
    Some(body.split(';').any(|part| part.trim() == "4"))
}

/// Parse `CSI 6 ; height ; width t` into cell width and height pixels.
pub fn parse_cell_size(bytes: &[u8]) -> Option<(f32, f32)> {
    let start = bytes.windows(3).position(|w| w == b"\x1b[6")?;
    let rest = &bytes[start + 2..];
    let end = rest.iter().position(|&b| b == b't')?;
    let body = std::str::from_utf8(&rest[..end]).ok()?;
    let mut parts = body.split(';');
    let code = parts.next()?;
    if code != "6" {
        return None;
    }
    let height: f32 = parts.next()?.trim().parse().ok()?;
    let width: f32 = parts.next()?.trim().parse().ok()?;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some((width, height))
}

#[cfg(test)]
pub fn parse_cell_aspect(bytes: &[u8]) -> Option<f32> {
    let (width, height) = parse_cell_size(bytes)?;
    Some(width / height)
}

/// State of the image currently shown by the terminal.
#[derive(Default)]
pub struct Graphics {
    shown: Option<PathBuf>,
    rect: Option<(u16, u16, u16, u16)>,
    has_image: bool,
    dims: Option<(u32, u32)>,
}

impl Graphics {
    /// Show `wanted`, or remove the current image when it is `None`.
    pub fn sync(&mut self, wanted: Option<(&Path, Rect)>) {
        let Some((path, rect)) = wanted else {
            self.hide();
            return;
        };
        if rect.width == 0 || rect.height == 0 {
            self.hide();
            return;
        }
        if self.shown.as_deref() != Some(path) {
            self.hide();
            // Only the PNG header is needed for placement; the pixel data
            // stays on disk when the terminal can read a local file.
            let Ok(mut file) = std::fs::File::open(path) else {
                return;
            };
            let mut header = [0u8; 24];
            if !matches!(file.read(&mut header), Ok(24)) {
                return;
            }
            self.dims = png_dims(&header);
            if !transmit_file(path) {
                drop(file);
                let Ok(bytes) = std::fs::read(path) else {
                    return;
                };
                transmit(&bytes);
            }
            self.shown = Some(path.to_path_buf());
            self.has_image = true;
            self.rect = None;
        }
        let key = (rect.x, rect.y, rect.width, rect.height);
        if self.rect != Some(key) {
            let (cols, rows, x, y) = fit_placement(rect, self.dims);
            place(x, y, cols, rows);
            self.rect = Some(key);
        }
    }

    /// Delete the image and every placement from the terminal.
    pub fn hide(&mut self) {
        if self.has_image {
            let seq = format!("\x1b_Ga=d,d=i,i={IMAGE_ID},q=2\x1b\\");
            write_all(&seq);
        }
        self.has_image = false;
        self.shown = None;
        self.rect = None;
        self.dims = None;
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        self.hide();
    }
}

pub(crate) fn wrap(seq: &str) -> Vec<u8> {
    if !in_tmux() {
        return seq.as_bytes().to_vec();
    }
    let mut out = String::with_capacity(seq.len() * 2 + 12);
    out.push_str("\x1bPtmux;");
    for ch in seq.chars() {
        if ch == '\x1b' {
            out.push('\x1b');
        }
        out.push(ch);
    }
    out.push_str("\x1b\\");
    out.into_bytes()
}

fn write_all(seq: &str) {
    let mut out = io::stdout();
    let _ = out.write_all(&wrap(seq));
    let _ = out.flush();
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// True when the outer terminal can read a local file with `t=f` (Ghostty,
/// kitty). This keeps even a large PNG read off the pty and out of tmux
/// passthrough.
fn file_transfer_supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        // Herdr (and tmux) parse the graphics commands from the pane pty
        // themselves; send the PNG in chunks instead of asking for a file.
        if herdr_active() {
            return false;
        }
        if tmux_mode().in_tmux {
            let client = tmux_client_term().to_ascii_lowercase();
            return client.contains("ghostty") || client.contains("kitty");
        }
        let term = std::env::var("TERM").unwrap_or_default().to_ascii_lowercase();
        let program = std::env::var("TERM_PROGRAM")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if term.contains("foot") || program.contains("foot") {
            return false;
        }
        if term.contains("ghostty")
            || term.contains("kitty")
            || program.contains("ghostty")
            || program.contains("kitty")
        {
            return true;
        }
        let nonempty = |key: &str| std::env::var(key).is_ok_and(|value| !value.is_empty());
        nonempty("KITTY_WINDOW_ID") || nonempty("GHOSTTY_RESOURCES_DIR")
    })
}

fn transmit_file(path: &Path) -> bool {
    if !file_transfer_supported() {
        return false;
    }
    let payload = base64(path.to_string_lossy().as_bytes());
    let seq = format!("\x1b_Ga=t,f=100,t=f,i={IMAGE_ID},q=2;{payload}\x1b\\");
    write_all(&seq);
    true
}

fn transmit(png: &[u8]) {
    if png.is_empty() {
        return;
    }
    let chunks: Vec<&[u8]> = png.chunks(2048).collect();
    let total = chunks.len();
    let mut out = io::stdout();
    let tmux = in_tmux();
    let mut buffer = Vec::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let payload = base64(chunk);
        let more = if i + 1 < total { "m=1" } else { "m=0" };
        let control = if i == 0 {
            format!("a=t,f=100,t=d,i={IMAGE_ID},q=2,{more}")
        } else {
            more.to_string()
        };
        let seq = format!("\x1b_G{control};{payload}\x1b\\");
        let wrapped = wrap(&seq);
        if tmux {
            // One passthrough sequence per write: a single huge write can be
            // dropped or stall tmux's output buffer.
            let _ = out.write_all(&wrapped);
        } else {
            buffer.extend_from_slice(&wrapped);
        }
    }
    if !tmux {
        let _ = out.write_all(&buffer);
    }
    let _ = out.flush();
}

fn png_dims(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let w = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(png[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Fit the image inside `rect` (in cells) without distortion. Kitty stretches
/// an image when both c and r are given, so both are computed from the image
/// aspect ratio and the terminal's cell aspect ratio. The result is centered.
fn fit_placement(rect: Rect, dims: Option<(u32, u32)>) -> (u16, u16, u16, u16) {
    let Some((w, h)) = dims else {
        return (rect.width, rect.height, rect.x, rect.y);
    };
    let image_aspect = w as f32 / h as f32;
    let cell_ratio = cell_aspect();
    let max_cols = rect.width as f32;
    let max_rows = rect.height as f32;
    let rows_at_full_width = max_cols * cell_ratio / image_aspect;
    let (cols, rows) = if rows_at_full_width <= max_rows {
        (max_cols, rows_at_full_width)
    } else {
        (max_rows * image_aspect / cell_ratio, max_rows)
    };
    let cols = cols.round().max(1.0).min(max_cols.max(1.0)) as u16;
    let rows = rows.round().max(1.0).min(max_rows.max(1.0)) as u16;
    let x = rect.x + rect.width.saturating_sub(cols) / 2;
    let y = rect.y + rect.height.saturating_sub(rows) / 2;
    (cols, rows, x, y)
}

fn place(x: u16, y: u16, cols: u16, rows: u16) {
    let seq = format!(
        "\x1b7\x1b[{};{}H\x1b_Ga=p,i={IMAGE_ID},p={PLACEMENT_ID},c={},r={},C=1,q=2\x1b\\\x1b8",
        y + 1,
        x + 1,
        cols,
        rows
    );
    write_all(&seq);
}

#[cfg(test)]
mod tests {
    use super::{base64, fit_placement, parse_cell_aspect, tmux_env_active};
    use ratatui::layout::Rect;
    use std::ffi::OsStr;

    #[test]
    fn empty_tmux_variable_is_not_tmux() {
        assert!(!tmux_env_active(None));
        assert!(!tmux_env_active(Some(OsStr::new(""))));
        assert!(tmux_env_active(Some(OsStr::new("/tmp/tmux-1000/default,1,0"))));
    }

    #[test]
    fn base64_encodes_known_values() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"hello world"), "aGVsbG8gd29ybGQ=");
    }

    #[test]
    fn parses_da1_sixel_attribute() {
        assert_eq!(super::parse_da1_sixel(b"\x1b[?62;22c"), Some(false));
        assert_eq!(super::parse_da1_sixel(b"\x1b[?62;4;22c"), Some(true));
        assert_eq!(super::parse_da1_sixel(b"\x1b[6;32;16t"), None);
    }

    #[test]
    fn parses_cell_size_response() {
        let aspect = parse_cell_aspect(b"\x1b[6;32;16t").unwrap();
        assert!((aspect - 0.5).abs() < 0.001);
        assert!(parse_cell_aspect(b"\x1b[4;1280;2240t").is_none());
    }

    #[test]
    fn placement_fits_without_distortion() {
        let rect = Rect::new(10, 5, 60, 30);
        // 16:9 image in a 0.5 cell aspect terminal: full width -> ~17 rows.
        let (cols, rows, x, y) = fit_placement(rect, Some((1600, 900)));
        assert_eq!(cols, 60);
        assert!((rows as i32 - 17).abs() <= 1);
        assert_eq!(x, 10);
        assert!(y >= 5);
        // Tall image fills height instead.
        let (cols, rows, _, _) = fit_placement(rect, Some((500, 2000)));
        assert_eq!(rows, 30);
        assert!(cols < 60);
    }
}
