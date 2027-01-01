//! Sixel graphics support for terminals such as foot.
//!
//! Foot does not support the Kitty graphics protocol, so images are painted
//! directly on the terminal grid as Sixel data instead. The fitted image from
//! the background worker is quantized to an adaptive 255/256-colour palette
//! with Floyd-Steinberg dithering and emitted as Sixel strips. tmux drops any
//! DCS larger than 1 MiB and tmux 3.8 draws Sixel itself, so strips are split
//! at cell-row boundaries under that limit and are sent plain to tmux when it
//! supports native Sixel, or through passthrough on older tmux builds.

use color_quant::NeuQuant;
use image::DynamicImage;
use ratatui::layout::Rect;
use std::fmt::Write as _;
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

/// 32x32x32 nearest-palette lookup (5 bits per channel).
fn palette_lut(palette: &[u8], colors: usize) -> Vec<u8> {
    let mut lut = vec![0u8; 32 * 32 * 32];
    for r in 0..32usize {
        let rv = (r * 8 + 4) as i32;
        for g in 0..32usize {
            let gv = (g * 8 + 4) as i32;
            for b in 0..32usize {
                let bv = (b * 8 + 4) as i32;
                let mut best = 0usize;
                let mut bestd = i32::MAX;
                for i in 0..colors {
                    let dr = rv - i32::from(palette[i * 3]);
                    let dg = gv - i32::from(palette[i * 3 + 1]);
                    let db = bv - i32::from(palette[i * 3 + 2]);
                    let d = dr * dr + dg * dg + db * db;
                    if d < bestd {
                        bestd = d;
                        best = i;
                    }
                }
                lut[(r << 10) | (g << 5) | b] = best as u8;
            }
        }
    }
    lut
}

fn transparent(w: u32, h: u32) -> Vec<u8> {
    format!("\x1bP9;1q\"1;1;{w};{h}\x1b\\").into_bytes()
}

/// Encode an RGBA image as one or more sixel strips. Transparent pixels are
/// left unpainted (`?` runs advance the sixel cursor without drawing).
pub fn encode(img: &DynamicImage, cell_height: u32) -> Vec<Strip> {
    encode_with_limit(img, cell_height, MAX_DCS_BYTES)
}

fn encode_with_limit(img: &DynamicImage, cell_height: u32, max_dcs: usize) -> Vec<Strip> {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let (w, h) = (w as usize, h as usize);

    let has_alpha = rgba.pixels().any(|p| p[3] < 128);
    let mut sample = Vec::with_capacity(rgba.len());
    for p in rgba.pixels() {
        if p[3] >= 128 {
            sample.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
    }
    if sample.is_empty() {
        return vec![Strip {
            row: 0,
            data: transparent(w as u32, h as u32),
        }];
    }

    // Index 0 is kept free for transparency when the image has alpha.
    let colors = if has_alpha { 255 } else { 256 };
    let samplefac = if sample.len() / 4 > 250_000 { 20 } else { 10 };
    let quant = NeuQuant::new(samplefac, colors, &sample);
    let palette = quant.color_map_rgb();
    let lut = palette_lut(&palette, colors);
    let offset = u8::from(has_alpha);

    // Map every pixel through the palette with Floyd-Steinberg dithering so
    // smooth gradients do not band. `u16::MAX` is a transparent pixel.
    let mut pixels: Vec<u16> = vec![u16::MAX; w * h];
    let mut err_cur = vec![[0f32; 3]; w + 2];
    let mut err_next = vec![[0f32; 3]; w + 2];
    for y in 0..h {
        err_next.fill([0.0; 3]);
        for x in 0..w {
            let p = rgba.get_pixel(x as u32, y as u32);
            if p[3] < 128 {
                err_cur[x + 1] = [0.0; 3];
                continue;
            }
            let e = err_cur[x + 1];
            let r = (f32::from(p[0]) + e[0]).clamp(0.0, 255.0);
            let g = (f32::from(p[1]) + e[1]).clamp(0.0, 255.0);
            let b = (f32::from(p[2]) + e[2]).clamp(0.0, 255.0);
            let key = ((r as usize >> 3) << 10) | ((g as usize >> 3) << 5) | (b as usize >> 3);
            let ci = usize::from(lut[key]);
            pixels[y * w + x] = u16::from(ci as u8 + offset);
            let dr = r - f32::from(palette[ci * 3]);
            let dg = g - f32::from(palette[ci * 3 + 1]);
            let db = b - f32::from(palette[ci * 3 + 2]);
            let right = [dr * 7.0 / 16.0, dg * 7.0 / 16.0, db * 7.0 / 16.0];
            err_cur[x + 2][0] += right[0];
            err_cur[x + 2][1] += right[1];
            err_cur[x + 2][2] += right[2];
            let down_left = [dr * 3.0 / 16.0, dg * 3.0 / 16.0, db * 3.0 / 16.0];
            err_next[x][0] += down_left[0];
            err_next[x][1] += down_left[1];
            err_next[x][2] += down_left[2];
            err_next[x + 1][0] += dr * 5.0 / 16.0;
            err_next[x + 1][1] += dg * 5.0 / 16.0;
            err_next[x + 1][2] += db * 5.0 / 16.0;
            err_next[x + 2][0] += dr / 16.0;
            err_next[x + 2][1] += dg / 16.0;
            err_next[x + 2][2] += db / 16.0;
        }
        std::mem::swap(&mut err_cur, &mut err_next);
    }

    let mut palette_defs = String::new();
    for i in 0..colors {
        let (r, g, b) = (palette[i * 3], palette[i * 3 + 1], palette[i * 3 + 2]);
        let _ = write!(
            palette_defs,
            "#{};2;{};{};{}",
            i + usize::from(offset),
            u16::from(r) * 100 / 255,
            u16::from(g) * 100 / 255,
            u16::from(b) * 100 / 255
        );
    }

    // Split at cell-row boundaries so each strip can be placed at the matching
    // cell row. Pixel rows use local band positions, so every strip starts at
    // sixel band row 0 regardless of where the previous strip ended.
    let cell_rows = cell_height.max(1) as usize;
    let mut strips = Vec::new();
    let mut start = 0usize;
    while start < h {
        let mut end = start;
        let mut size = palette_defs.len() + 64;
        while end < h {
            let cell_end = (end + cell_rows).min(h);
            let mut cell_size = 0usize;
            for y in end..cell_end {
                cell_size += row_size(&pixels[y * w..(y + 1) * w]);
            }
            if end > start && size + cell_size > max_dcs {
                break;
            }
            size += cell_size;
            end = cell_end;
        }
        let band_h = end - start;
        let mut band = String::with_capacity(size + 32);
        let _ = write!(band, "\x1bP9;1q\"1;1;{w};{band_h}");
        band.push_str(&palette_defs);
        for y in start..end {
            let local = y - start;
            let row = &pixels[y * w..(y + 1) * w];
            push_row(&mut band, row, (b'?' + (1 << (local % 6))) as char);
            band.push('$');
            if local % 6 == 5 && y + 1 < end {
                band.push('-');
            }
        }
        band.push_str("\x1b\\");
        strips.push(Strip {
            row: (start / cell_rows) as u16,
            data: band.into_bytes(),
        });
        start = end;
    }
    strips
}

fn digits(mut n: usize) -> usize {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

/// Exact encoded size of one row, including its trailing `$` and possible `-`.
fn row_size(row: &[u16]) -> usize {
    let mut len = 2;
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
                len += 1 + digits(count);
            }
            len += 1;
        } else {
            len += 1 + digits(usize::from(value));
            if count > 1 {
                len += 1 + digits(count);
            }
            len += 1;
        }
        x = end;
    }
    len
}

fn push_row(out: &mut String, row: &[u16], c: char) {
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
                let _ = write!(out, "!{count}");
            }
            out.push('?');
        } else {
            let _ = write!(out, "#{value}");
            if count > 1 {
                let _ = write!(out, "!{count}");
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
