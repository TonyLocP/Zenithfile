//! Clipboard writes with the smallest possible dependency footprint.
//!
//! Wayland/X11 helpers are used when installed; otherwise the text is sent to
//! the terminal with OSC 52, which works in most modern terminals (including
//! tmux with passthrough enabled).

use std::io::Write;
use std::process::{Command, Stdio};

pub fn copy(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Err("nothing to copy".to_string());
    }

    if pipe_to("wl-copy", &[], text) {
        return Ok(());
    }
    if pipe_to("xclip", &["-selection", "clipboard"], text) {
        return Ok(());
    }
    if pipe_to("xsel", &["--clipboard", "--input"], text) {
        return Ok(());
    }

    osc52(text)
}

/// Clear the system clipboard (Wayland/X11 helpers, then OSC 52).
pub fn clear() -> Result<(), String> {
    if Command::new("wl-copy")
        .arg("--clear")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return Ok(());
    }
    if pipe_to("xclip", &["-selection", "clipboard"], "") {
        return Ok(());
    }
    if Command::new("xsel")
        .args(["--clipboard", "--clear"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return Ok(());
    }
    osc52("")
}

fn pipe_to(program: &str, args: &[&str], text: &str) -> bool {
    if text.is_empty() {
        let child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        return child
            .map(|mut c| c.wait().map(|s| s.success()).unwrap_or(false))
            .unwrap_or(false);
    }
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };
    if let Some(stdin) = child.stdin.as_mut() {
        if stdin.write_all(text.as_bytes()).is_err() {
            let _ = child.kill();
            return false;
        }
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

fn osc52(text: &str) -> Result<(), String> {
    let payload = base64(text.as_bytes());
    let sequence = format!("\x1b]52;c;{payload}\x07");
    let mut out = std::io::stdout();
    let result = if std::env::var_os("TMUX").is_some() {
        // tmux passthrough: ESC bytes inside the DCS payload are doubled.
        let escaped = sequence.replace('\x1b', "\x1b\x1b");
        write!(out, "\x1bPtmux;{escaped}\x1b\\")
    } else {
        write!(out, "{sequence}")
    };
    result
        .and_then(|()| out.flush())
        .map_err(|e| format!("cannot write to the terminal: {e}"))
}

fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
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

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn encodes_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(b"/tmp/a b"), "L3RtcC9hIGI=");
    }
}
