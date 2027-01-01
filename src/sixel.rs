//! Sixel graphics support for terminals such as foot.
//!
//! Foot does not support the Kitty graphics protocol, so images are painted
//! directly on the terminal grid as Sixel data instead. The fitted PNG from
//! the background worker is quantized to an adaptive 255/256-colour palette
//! with Floyd-Steinberg dithering and emitted as Sixel bands. Inside tmux the
//! same passthrough wrapper as Kitty is used.

use color_quant::NeuQuant;
use image::DynamicImage;
use ratatui::layout::Rect;
use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

fn term_hint(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["foot", "sixel", "mlterm", "yaft", "contour", "wezterm", "rio"]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// True when the terminal can show Sixel images and tmux (if present) lets the
/// escape sequences pass through.
pub fn supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        if crate::kitty::in_tmux() {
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

/// Encode an RGBA image as a sixel sequence. Transparent pixels are left
/// unpainted (`?` runs advance the sixel cursor without drawing).
pub fn encode(img: &DynamicImage, is_tmux: bool) -> Vec<u8> {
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
        return wrap_tmux(&transparent(w as u32, h as u32), is_tmux);
    }

    // Index 0 is kept free for transparency when the image has alpha.
    let colors = if has_alpha { 255 } else { 256 };
    let samplefac = if sample.len() / 4 > 250_000 { 20 } else { 10 };
    let quant = NeuQuant::new(samplefac, colors, &sample);
    let palette = quant.color_map_rgb();
    let lut = palette_lut(&palette, colors);
    let offset = u8::from(has_alpha);

    // Map every pixel through the palette with Floyd-Steinberg dithering so
    // smooth gradients do not band. `None` is a transparent pixel.
    let mut pixels: Vec<Option<u8>> = vec![None; w * h];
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
            pixels[y * w + x] = Some(ci as u8 + offset);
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

    let mut out = String::with_capacity(1024 + w * h / 4);
    let _ = write!(out, "\x1bP9;1q\"1;1;{w};{h}");
    for i in 0..colors {
        let (r, g, b) = (palette[i * 3], palette[i * 3 + 1], palette[i * 3 + 2]);
        let _ = write!(
            out,
            "#{};2;{};{};{}",
            i + usize::from(offset),
            u16::from(r) * 100 / 255,
            u16::from(g) * 100 / 255,
            u16::from(b) * 100 / 255
        );
    }

    let mut masks: Vec<Option<Vec<u8>>> = (0..256).map(|_| None).collect();
    let mut band_start = 0;
    while band_start < h {
        let band_rows = (h - band_start).min(6);
        for slot in masks.iter_mut() {
            *slot = None;
        }
        for dy in 0..band_rows {
            let row = &pixels[(band_start + dy) * w..(band_start + dy + 1) * w];
            for (x, px) in row.iter().enumerate() {
                let Some(c) = px else { continue };
                let mask = masks[*c as usize].get_or_insert_with(|| vec![0u8; w]);
                mask[x] |= 1u8 << dy;
            }
        }
        for (c, mask) in masks.iter().enumerate() {
            let Some(mask) = mask else { continue };
            let _ = write!(out, "#{c}");
            let mut x = 0;
            while x < w {
                let bits = mask[x];
                let mut end = x + 1;
                while end < w && mask[end] == bits {
                    end += 1;
                }
                let count = end - x;
                if count > 1 {
                    let _ = write!(out, "!{count}");
                }
                out.push((b'?' + bits) as char);
                x = end;
            }
            out.push('$');
        }
        band_start += band_rows;
        if band_start < h {
            out.push('-');
        }
    }
    out.push_str("\x1b\\");
    wrap_tmux(out.as_bytes(), is_tmux)
}

fn wrap_tmux(inner: &[u8], is_tmux: bool) -> Vec<u8> {
    if !is_tmux {
        return inner.to_vec();
    }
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

/// Paint a ready sixel at `rect` (cell coordinates), saving and restoring the
/// text cursor so ratatui's cursor tracking stays valid.
pub fn draw(rect: Rect, data: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(b"\x1b7")?;
    write!(out, "\x1b[{};{}H", rect.y + 1, rect.x + 1)?;
    out.write_all(data)?;
    out.write_all(b"\x1b8")?;
    out.flush()
}

/// Erase a previously painted sixel by writing spaces over its cells. Foot
/// (and other sixel terminals) drop the image when the cells are overwritten.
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
    cache: Option<(PathBuf, Arc<Vec<u8>>)>,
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
    pub fn preload(&mut self, path: PathBuf, data: Vec<u8>) {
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
                if draw(rect, &data).is_ok() {
                    self.drawn = Some((path.to_path_buf(), rect));
                }
            }
            _ => self.clear(),
        }
    }

    fn data_for(&mut self, path: &Path) -> Option<Arc<Vec<u8>>> {
        if let Some((cached, data)) = &self.cache {
            if cached == path {
                return Some(Arc::clone(data));
            }
        }
        let img = image::open(path).ok()?;
        let bytes = Arc::new(encode(&img, crate::kitty::in_tmux()));
        self.cache = Some((path.to_path_buf(), Arc::clone(&bytes)));
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::encode;
    use image::{DynamicImage, Rgba, RgbaImage};

    #[test]
    fn encodes_pixels_and_transparency() {
        let mut img = RgbaImage::new(4, 7);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(3, 0, Rgba([255, 0, 0, 255]));
        let out = encode(&DynamicImage::ImageRgba8(img), false);
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("\x1bP9;1q\"1;1;4;7"));
        assert!(text.contains(";2;"));
        assert!(text.contains('$'));
        assert!(text.contains('-'));
        assert!(text.contains("@!2?@$"), "transparent gaps must be emitted: {text:?}");
        assert!(text.ends_with("\x1b\\"));
    }
}
