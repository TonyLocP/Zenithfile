//! Sixel graphics support for terminals such as foot.
//!
//! Foot does not support the Kitty graphics protocol, so images are painted
//! directly on the terminal grid as Sixel data instead. The fitted image from
//! the background worker is quantized to an adaptive 255/256-colour palette
//! with Wu's quantizer (the same encoder Yazi uses) and emitted as Sixel
//! strips. tmux drops any DCS larger than 1 MiB and tmux 3.8 draws Sixel
//! itself, so strips are split at cell-row boundaries under that limit and are
//! sent plain to tmux when it supports native Sixel, or through passthrough on
//! older tmux builds.

use image::DynamicImage;
use quantette::color_map::IndexedColorMap;
use quantette::deps::palette::Srgb;
use quantette::wu::{BinnerU8x3, WuU8x3};
use quantette::PaletteSize;
use ratatui::layout::Rect;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// One Sixel DCS image positioned `row` cells below the preview rect.
pub struct Strip {
    pub row: u16,
    pub data: Vec<u8>,
}

/// Keep each DCS well under tmux's 1 MiB input buffer limit.
const MAX_DCS_BYTES: usize = 850_000;

fn term_hint(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["foot", "sixel", "mlterm", "yaft", "contour", "wezterm", "rio"]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// True when the terminal can show Sixel images. Inside tmux that means tmux
/// 3.8 native Sixel, or passthrough with a Sixel-capable tmux client.
pub fn supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        if crate::kitty::in_tmux() {
            if crate::kitty::tmux_native_sixel() {
                return true;
            }
            if !crate::kitty::tmux_passthrough_enabled() {
                return false;
            }
            let client = crate::kitty::tmux_client_term();
            return term_hint(&client) || crate::kitty::sixel_reported();
        }
        let term = std::env::var("TERM").unwrap_or_default();
        let program = std::env::var("TERM_PROGRAM").unwrap_or_default();
        term_hint(&format!("{term} {program}")) || crate::kitty::sixel_reported()
    })
}

/// True when Sixel needs the tmux passthrough wrapper (tmux without native
/// Sixel). Native tmux Sixel must NOT be wrapped, otherwise tmux treats it as
/// passthrough and skips its own pane image grid.
fn wrap_tmux() -> bool {
    crate::kitty::in_tmux() && !crate::kitty::tmux_native_sixel()
}

fn transparent(w: u32, h: u32) -> Vec<u8> {
    format!("\x1bP9;1q\"1;1;{w};{h}\x1b\\").into_bytes()
}

/// Quantized image: palette indices per pixel (`u16::MAX` = transparent) and
/// the palette. Palette index 0 is left free for transparency when the image
/// has alpha, so opaque pixels are shifted by one.
struct Indexed {
    width: usize,
    height: usize,
    indices: Vec<u16>,
    palette: Vec<Srgb<u8>>,
    offset: u8,
}

fn index_image(img: &DynamicImage) -> Option<Indexed> {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let has_alpha = rgba.pixels().any(|p| p[3] < 128);

    let mut sample: Vec<Srgb<u8>> = Vec::new();
    for p in rgba.pixels() {
        if p[3] >= 128 {
            sample.push(Srgb::new(p[0], p[1], p[2]));
        }
    }
    if sample.is_empty() {
        return Some(Indexed {
            width: w,
            height: h,
            indices: vec![u16::MAX; w * h],
            palette: Vec::new(),
            offset: 0,
        });
    }

    let colors = 256u16 - u16::from(has_alpha);
    let wu = WuU8x3::run_slice(&sample, BinnerU8x3::rgb()).ok()?;
    let color_map = wu.color_map(PaletteSize::try_from(colors).ok()?);
    let mapped = color_map.map_to_indices(&sample);
    let palette = color_map.into_palette().into_vec();

    let offset = u8::from(has_alpha);
    let mut indices = Vec::with_capacity(w * h);
    let mut next = 0usize;
    for p in rgba.pixels() {
        if p[3] < 128 {
            indices.push(u16::MAX);
        } else {
            indices.push(u16::from(mapped[next]) + u16::from(offset));
            next += 1;
        }
    }
    Some(Indexed {
        width: w,
        height: h,
        indices,
        palette,
        offset,
    })
}

fn palette_defs(palette: &[Srgb<u8>], offset: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(palette.len() * 20);
    for (i, c) in palette.iter().enumerate() {
        let _ = write!(
            out,
            "#{};2;{};{};{}",
            i + usize::from(offset),
            u16::from(c.red) * 100 / 255,
            u16::from(c.green) * 100 / 255,
            u16::from(c.blue) * 100 / 255
        );
    }
    out
}

/// Encode an RGBA image as one or more sixel strips. Transparent pixels are
/// left unpainted (`?` runs advance the sixel cursor without drawing).
pub fn encode(img: &DynamicImage, cell_height: u32) -> Vec<Strip> {
    encode_with_limit(img, cell_height, MAX_DCS_BYTES)
}

fn encode_with_limit(img: &DynamicImage, cell_height: u32, max_dcs: usize) -> Vec<Strip> {
    let Some(idx) = index_image(img) else {
        return Vec::new();
    };
    let (w, h) = (idx.width, idx.height);
    if idx.palette.is_empty() {
        return vec![Strip {
            row: 0,
            data: transparent(w as u32, h as u32),
        }];
    }
    let defs = palette_defs(&idx.palette, idx.offset);

    // Encode every row once at its global band position. One DCS is enough
    // unless it would exceed the terminal's buffer limit (tmux).
    let mut rows = Vec::new();
    for y in 0..h {
        push_row(
            &mut rows,
            &idx.indices[y * w..(y + 1) * w],
            b'?' + (1 << (y % 6)),
        );
        rows.push(b'$');
        if y % 6 == 5 && y + 1 < h {
            rows.push(b'-');
        }
    }
    let header = format!("\x1bP9;1q\"1;1;{w};{h}");
    if header.len() + defs.len() + rows.len() + 2 <= max_dcs {
        let mut data = Vec::with_capacity(header.len() + defs.len() + rows.len() + 2);
        data.extend_from_slice(header.as_bytes());
        data.extend_from_slice(&defs);
        data.extend_from_slice(&rows);
        data.extend_from_slice(b"\x1b\\");
        return vec![Strip { row: 0, data }];
    }

    // Too big for a single DCS: split at cell-row boundaries so each strip
    // can be placed at the matching cell row.
    let cell_rows = cell_height.max(1) as usize;
    let mut strips = Vec::new();
    let mut start = 0usize;
    while start < h {
        let mut end = start;
        let mut band: Vec<u8> = Vec::new();
        while end < h {
            let chunk_end = (end + cell_rows).min(h);
            let mut chunk = Vec::new();
            for y in end..chunk_end {
                let local = y - start;
                push_row(
                    &mut chunk,
                    &idx.indices[y * w..(y + 1) * w],
                    b'?' + (1 << (local % 6)),
                );
                chunk.push(b'$');
                if local % 6 == 5 && y + 1 < h {
                    chunk.push(b'-');
                }
            }
            // Keep the palette overhead inside the limit too.
            if end > start && band.len() + chunk.len() + defs.len() + 40 > max_dcs {
                break;
            }
            band.extend_from_slice(&chunk);
            end = chunk_end;
        }
        while band.last() == Some(&b'-') {
            band.pop();
        }
        let band_h = end - start;
        let mut data = Vec::with_capacity(band.len() + defs.len() + 40);
        let _ = write!(data, "\x1bP9;1q\"1;1;{w};{band_h}");
        data.extend_from_slice(&defs);
        data.extend_from_slice(&band);
        data.extend_from_slice(b"\x1b\\");
        strips.push(Strip {
            row: (start / cell_rows) as u16,
            data,
        });
        start = end;
    }
    strips
}

fn push_usize(out: &mut Vec<u8>, mut n: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[i..]);
}

fn push_row(out: &mut Vec<u8>, row: &[u16], c: u8) {
    let mut x = 0usize;
    while x < row.len() {
        let value = row[x];
        let mut end = x + 1;
        while end < row.len() && row[end] == value {
            end += 1;
        }
        let count = end - x;
        if value == u16::MAX {
            if count > 1 {
                out.push(b'!');
                push_usize(out, count);
            }
            out.push(b'?');
        } else {
            out.push(b'#');
            push_usize(out, usize::from(value));
            if count > 1 {
                out.push(b'!');
                push_usize(out, count);
            }
            out.push(c);
        }
        x = end;
    }
}

/// Wrap one complete strip (cursor save, move, sixel DCS, restore) in tmux
/// passthrough. The cursor move must be inside the passthrough DCS so the
/// outer terminal, not tmux, positions the strip.
fn wrap_tmux_block(inner: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(inner.len() + 16);
    out.extend_from_slice(b"\x1bPtmux;");
    for &b in inner {
        if b == 0x1b {
            out.push(0x1b);
        }
        out.push(b);
    }
    out.extend_from_slice(b"\x1b\\");
    out
}

/// Paint ready sixel strips at `rect` (cell coordinates), saving and restoring
/// the text cursor so ratatui's cursor tracking stays valid. When `wrap_tmux`
/// is true (tmux without native Sixel), each strip and its cursor move travel
/// inside one tmux passthrough DCS.
pub fn draw(rect: Rect, strips: &[Strip], wrap_tmux: bool) -> io::Result<()> {
    let mut seq = Vec::new();
    for strip in strips {
        let mut block = Vec::with_capacity(strip.data.len() + 32);
        block.extend_from_slice(b"\x1b7");
        let _ = write!(
            block,
            "\x1b[{};{}H",
            u32::from(rect.y) + u32::from(strip.row) + 1,
            u32::from(rect.x) + 1
        );
        block.extend_from_slice(&strip.data);
        block.extend_from_slice(b"\x1b8");
        if wrap_tmux {
            seq.extend_from_slice(&wrap_tmux_block(&block));
        } else {
            seq.extend_from_slice(&block);
        }
    }
    let mut out = io::stdout().lock();
    out.write_all(&seq)?;
    out.flush()
}

/// Erase a previously painted sixel by writing spaces over its cells. Foot
/// (and tmux's image grid) drop the image when the cells are overwritten.
pub fn clear(rect: Rect) -> io::Result<()> {
    if rect.width == 0 || rect.height == 0 {
        return Ok(());
    }
    let mut out = io::stdout().lock();
    out.write_all(b"\x1b7\x1b[0m")?;
    let spaces = " ".repeat(rect.width as usize);
    for y in rect.y..rect.y + rect.height {
        write!(out, "\x1b[{};{}H{}", y + 1, rect.x + 1, spaces)?;
    }
    out.write_all(b"\x1b8")?;
    out.flush()
}

/// State of the sixel image currently painted on the terminal grid.
#[derive(Default)]
pub struct SixelGraphics {
    drawn: Option<(PathBuf, Rect)>,
    cache: Option<(PathBuf, Arc<Vec<Strip>>)>,
}

impl SixelGraphics {
    pub fn drawn(&self) -> Option<(&Path, Rect)> {
        self.drawn
            .as_ref()
            .map(|(path, rect)| (path.as_path(), *rect))
    }

    /// Erase the painted sixel, if any.
    pub fn clear(&mut self) {
        if let Some((_, rect)) = self.drawn.take() {
            let _ = clear(rect);
        }
    }

    /// Keep encoded sixel data that the image worker already prepared, so the
    /// UI thread only has to write the bytes.
    pub fn preload(&mut self, path: PathBuf, data: Vec<Strip>) {
        self.cache = Some((path, Arc::new(data)));
    }

    /// Paint `wanted`, or remove the current image when it is `None`.
    pub fn sync(&mut self, wanted: Option<(&Path, Rect)>) {
        match wanted {
            Some((path, rect)) if rect.width > 0 && rect.height > 0 => {
                if self
                    .drawn
                    .as_ref()
                    .is_some_and(|(drawn, drawn_rect)| drawn == path && *drawn_rect == rect)
                {
                    return;
                }
                self.clear();
                let Some(data) = self.data_for(path) else {
                    return;
                };
                if draw(rect, &data, wrap_tmux()).is_ok() {
                    self.drawn = Some((path.to_path_buf(), rect));
                }
            }
            _ => self.clear(),
        }
    }

    fn data_for(&mut self, path: &Path) -> Option<Arc<Vec<Strip>>> {
        if let Some((cached, data)) = &self.cache {
            if cached == path {
                return Some(Arc::clone(data));
            }
        }
        let img = image::open(path).ok()?;
        let cell_h = crate::kitty::cell_pixels().1;
        let bytes = Arc::new(encode(&img, cell_h));
        self.cache = Some((path.to_path_buf(), Arc::clone(&bytes)));
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgba, RgbaImage};

    #[test]
    fn encodes_pixels_and_transparency() {
        let mut img = RgbaImage::new(4, 7);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(3, 0, Rgba([255, 0, 0, 255]));
        let strips = encode(&DynamicImage::ImageRgba8(img), 1);
        assert_eq!(strips.len(), 1);
        let text = String::from_utf8(strips[0].data.clone()).unwrap();
        assert!(text.starts_with("\x1bP9;1q\"1;1;4;7"));
        assert!(text.contains(";2;"));
        assert!(text.contains('$'));
        assert!(text.contains('-'));
        assert!(text.contains('?'), "transparent gaps must be emitted: {text:?}");
        assert!(text.ends_with("\x1b\\"));
    }

    #[test]
    fn splits_strips_at_cell_row_boundaries() {
        let mut img = RgbaImage::new(64, 30);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = Rgba([
                (x * 37 % 256) as u8,
                (y * 53 % 256) as u8,
                ((x + y) * 29 % 256) as u8,
                255,
            ]);
        }
        let strips = encode_with_limit(&DynamicImage::ImageRgba8(img), 2, 6000);
        assert!(strips.len() > 1);
        assert_eq!(strips[0].row, 0);
        let mut next_row = 0;
        for s in &strips {
            assert!(s.data.len() <= 7000, "strip too big: {}", s.data.len());
            assert!(s.data.starts_with(b"\x1bP9;1q\"1;1;64;"));
            assert!(s.data.ends_with(b"\x1b\\"));
            assert_eq!(s.row as usize, next_row / 2);
            let head = String::from_utf8_lossy(&s.data[..s.data.len().min(40)]).into_owned();
            let h: usize = head
                .split("\"1;1;64;")
                .nth(1)
                .map(|v| v.chars().take_while(|c| c.is_ascii_digit()).collect::<String>())
                .and_then(|v| v.parse().ok())
                .unwrap();
            next_row += h;
        }
        assert_eq!(next_row, 30);
    }

    #[test]
    fn tmux_wrapper_doubles_escapes() {
        let inner = b"\x1b7\x1b[5;5H\x1bP9;1q\"1;1;1;1\x1b\\\x1b8";
        let out = wrap_tmux_block(inner);
        assert!(out.starts_with(b"\x1bPtmux;\x1b\x1b7"));
        assert!(out.ends_with(b"\x1b\\"));
    }
}
