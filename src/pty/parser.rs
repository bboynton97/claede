//! Streaming ANSI rewriter.
//!
//! We pass every byte from Claude Code through to the user's terminal verbatim
//! except for SGR (Select Graphic Rendition) sequences, which we parse and
//! rewrite so that CC's colors are remapped through the active theme's palette.
//!
//! The tokenizer is a minimal byte-level state machine. It only understands
//! enough structure to locate CSI/OSC/DCS boundaries; anything that isn't SGR
//! is re-emitted byte-for-byte.

use crate::themes::Theme;
use std::io::Write;
use std::sync::Arc;
use std::sync::RwLock;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

/// Holds the active theme behind a RwLock so hot-reload / picker swaps it live.
pub type SharedTheme = Arc<RwLock<Theme>>;

pub struct AnsiRewriter {
    theme: SharedTheme,
    /// Bytes from an escape sequence that got split across chunk boundaries.
    partial: Vec<u8>,
}

impl AnsiRewriter {
    pub fn new(theme: SharedTheme) -> Self {
        Self {
            theme,
            partial: Vec::with_capacity(64),
        }
    }

    /// Transform `input` and append the result to `out`.
    pub fn transform(&mut self, input: &[u8], out: &mut Vec<u8>) {
        let mut buf: Vec<u8>;
        let bytes: &[u8] = if self.partial.is_empty() {
            input
        } else {
            buf = std::mem::take(&mut self.partial);
            buf.extend_from_slice(input);
            &buf[..]
        };

        let theme = self.theme.read().expect("theme poisoned");

        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] != ESC {
                let end = memchr_esc(&bytes[i..]).map(|p| p + i).unwrap_or(bytes.len());
                out.extend_from_slice(&bytes[i..end]);
                i = end;
                continue;
            }

            match classify_escape(&bytes[i..]) {
                Parsed::Complete { end, kind } => {
                    match kind {
                        EscKind::Sgr(params) => emit_remapped_sgr(&params, &theme, out),
                        EscKind::Passthrough => out.extend_from_slice(&bytes[i..i + end]),
                    }
                    i += end;
                }
                Parsed::Incomplete => {
                    self.partial.extend_from_slice(&bytes[i..]);
                    return;
                }
            }
        }
    }
}

fn memchr_esc(bytes: &[u8]) -> Option<usize> {
    bytes.iter().position(|&b| b == ESC)
}

enum Parsed {
    Complete { end: usize, kind: EscKind },
    Incomplete,
}

enum EscKind {
    /// CSI `...m` — SGR, pre-parsed into tokens.
    Sgr(Vec<SgrToken>),
    /// Anything else we don't rewrite.
    Passthrough,
}

/// Classify the escape sequence starting at `bytes[0] == ESC`.
fn classify_escape(bytes: &[u8]) -> Parsed {
    if bytes.len() < 2 {
        return Parsed::Incomplete;
    }
    match bytes[1] {
        b'[' => parse_csi(bytes),
        b']' => parse_string_terminated(bytes, 2),
        b'P' | b'X' | b'^' | b'_' => parse_string_terminated(bytes, 2),
        _ => Parsed::Complete {
            end: 2,
            kind: EscKind::Passthrough,
        },
    }
}

/// CSI = ESC `[` params intermediates final(0x40-0x7E).
fn parse_csi(bytes: &[u8]) -> Parsed {
    let mut i = 2;
    while i < bytes.len() {
        let b = bytes[i];
        if (0x40..=0x7E).contains(&b) {
            let end = i + 1;
            if b == b'm' {
                let params = parse_sgr_params(&bytes[2..i]);
                return Parsed::Complete {
                    end,
                    kind: EscKind::Sgr(params),
                };
            }
            return Parsed::Complete {
                end,
                kind: EscKind::Passthrough,
            };
        }
        i += 1;
    }
    Parsed::Incomplete
}

/// String-type sequences (OSC, DCS, SOS, PM, APC) terminate with BEL or ST (ESC `\`).
fn parse_string_terminated(bytes: &[u8], start: usize) -> Parsed {
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == BEL {
            return Parsed::Complete {
                end: i + 1,
                kind: EscKind::Passthrough,
            };
        }
        if bytes[i] == ESC && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
            return Parsed::Complete {
                end: i + 2,
                kind: EscKind::Passthrough,
            };
        }
        if bytes[i] == ESC && i + 1 >= bytes.len() {
            return Parsed::Incomplete;
        }
        i += 1;
    }
    Parsed::Incomplete
}

// ---- SGR parameter parsing ----

#[derive(Debug, Clone)]
pub enum SgrToken {
    /// Plain numeric param (attributes like bold, italic, named colors, resets).
    Raw(u16),
    /// 24-bit RGB foreground (`38;2;r;g;b`).
    FgRgb(u8, u8, u8),
    /// 24-bit RGB background (`48;2;r;g;b`).
    BgRgb(u8, u8, u8),
    /// 256-color indexed foreground (`38;5;n`).
    Fg256(u8),
    /// 256-color indexed background (`48;5;n`).
    Bg256(u8),
}

fn parse_sgr_params(bytes: &[u8]) -> Vec<SgrToken> {
    // Empty `\e[m` means reset (same as `\e[0m`).
    if bytes.is_empty() {
        return vec![SgrToken::Raw(0)];
    }

    let nums: Vec<u16> = bytes
        .split(|&b| b == b';' || b == b':')
        .map(|s| std::str::from_utf8(s).unwrap_or("").parse::<u16>().unwrap_or(0))
        .collect();

    let mut out = Vec::with_capacity(nums.len());
    let mut i = 0;
    while i < nums.len() {
        match nums[i] {
            38 if i + 4 < nums.len() && nums[i + 1] == 2 => {
                out.push(SgrToken::FgRgb(
                    nums[i + 2] as u8,
                    nums[i + 3] as u8,
                    nums[i + 4] as u8,
                ));
                i += 5;
            }
            48 if i + 4 < nums.len() && nums[i + 1] == 2 => {
                out.push(SgrToken::BgRgb(
                    nums[i + 2] as u8,
                    nums[i + 3] as u8,
                    nums[i + 4] as u8,
                ));
                i += 5;
            }
            38 if i + 2 < nums.len() && nums[i + 1] == 5 => {
                out.push(SgrToken::Fg256(nums[i + 2] as u8));
                i += 3;
            }
            48 if i + 2 < nums.len() && nums[i + 1] == 5 => {
                out.push(SgrToken::Bg256(nums[i + 2] as u8));
                i += 3;
            }
            n => {
                out.push(SgrToken::Raw(n));
                i += 1;
            }
        }
    }
    out
}

// ---- Emission ----

fn emit_remapped_sgr(params: &[SgrToken], theme: &Theme, out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b[");
    let mut first = true;
    for tok in params {
        if !first {
            out.push(b';');
        }
        first = false;
        match tok {
            SgrToken::Raw(n) => {
                let _ = write!(out, "{n}");
            }
            SgrToken::FgRgb(r, g, b) => {
                let (r2, g2, b2) = theme.remap_fg_rgb(*r, *g, *b);
                let _ = write!(out, "38;2;{r2};{g2};{b2}");
            }
            SgrToken::BgRgb(r, g, b) => {
                let (r2, g2, b2) = theme.remap_bg_rgb(*r, *g, *b);
                let _ = write!(out, "48;2;{r2};{g2};{b2}");
            }
            SgrToken::Fg256(n) => {
                let (r, g, b) = xterm_256_to_rgb(*n);
                let (r2, g2, b2) = theme.remap_fg_rgb(r, g, b);
                let _ = write!(out, "38;2;{r2};{g2};{b2}");
            }
            SgrToken::Bg256(n) => {
                let (r, g, b) = xterm_256_to_rgb(*n);
                let (r2, g2, b2) = theme.remap_bg_rgb(r, g, b);
                let _ = write!(out, "48;2;{r2};{g2};{b2}");
            }
        }
    }
    out.push(b'm');
}

/// Convert an xterm-256 palette index to approximate RGB.
pub fn xterm_256_to_rgb(n: u8) -> (u8, u8, u8) {
    match n {
        // 16 ANSI base colors — rough sRGB values matching most terminals.
        0 => (0, 0, 0),
        1 => (205, 49, 49),
        2 => (13, 188, 121),
        3 => (229, 229, 16),
        4 => (36, 114, 200),
        5 => (188, 63, 188),
        6 => (17, 168, 205),
        7 => (229, 229, 229),
        8 => (102, 102, 102),
        9 => (241, 76, 76),
        10 => (35, 209, 139),
        11 => (245, 245, 67),
        12 => (59, 142, 234),
        13 => (214, 112, 214),
        14 => (41, 184, 219),
        15 => (255, 255, 255),
        // 6x6x6 color cube
        16..=231 => {
            let i = n - 16;
            let r_idx = i / 36;
            let g_idx = (i % 36) / 6;
            let b_idx = i % 6;
            (cube_step(r_idx), cube_step(g_idx), cube_step(b_idx))
        }
        // 24-level grayscale ramp
        232..=255 => {
            let v = 8 + (n - 232) * 10;
            (v, v, v)
        }
    }
}

fn cube_step(i: u8) -> u8 {
    // xterm's 6-step ramp: 0, 95, 135, 175, 215, 255
    match i {
        0 => 0,
        1 => 95,
        2 => 135,
        3 => 175,
        4 => 215,
        _ => 255,
    }
}

// ---- Tests ----

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes::Theme;

    fn test_theme() -> SharedTheme {
        Arc::new(RwLock::new(Theme::default_minimal()))
    }

    #[test]
    fn passes_plain_text_through() {
        let mut r = AnsiRewriter::new(test_theme());
        let mut out = Vec::new();
        r.transform(b"hello world", &mut out);
        assert_eq!(out, b"hello world");
    }

    #[test]
    fn rewrites_rgb_foreground() {
        let mut r = AnsiRewriter::new(test_theme());
        let mut out = Vec::new();
        r.transform(b"\x1b[38;2;255;204;0mX\x1b[0m", &mut out);
        // Output should still be an SGR introducer + 'X' + reset — but the RGB
        // values will have been remapped.
        assert!(out.starts_with(b"\x1b[38;2;"));
        assert!(out.ends_with(b"\x1b[0m") || out.ends_with(b"\x1b[0m"));
        assert!(out.contains(&b'X'));
    }

    #[test]
    fn preserves_non_sgr_csi() {
        let mut r = AnsiRewriter::new(test_theme());
        let mut out = Vec::new();
        // Cursor up 3 rows — must pass through untouched.
        r.transform(b"\x1b[3A", &mut out);
        assert_eq!(out, b"\x1b[3A");
    }

    #[test]
    fn preserves_osc_hyperlink() {
        let mut r = AnsiRewriter::new(test_theme());
        let mut out = Vec::new();
        let input = b"\x1b]8;;https://example.com\x07link\x1b]8;;\x07";
        r.transform(input, &mut out);
        assert_eq!(out, input);
    }

    #[test]
    fn handles_split_across_chunks() {
        let mut r = AnsiRewriter::new(test_theme());
        let mut out = Vec::new();
        // Split an SGR sequence across two transform() calls.
        r.transform(b"hi\x1b[38;2;255", &mut out);
        r.transform(b";204;0mX\x1b[0m", &mut out);
        assert!(out.starts_with(b"hi\x1b["));
        assert!(out.contains(&b'X'));
    }

    #[test]
    fn handles_split_esc_then_bracket() {
        let mut r = AnsiRewriter::new(test_theme());
        let mut out = Vec::new();
        r.transform(b"\x1b", &mut out);
        r.transform(b"[0m", &mut out);
        assert_eq!(out, b"\x1b[0m");
    }

    #[test]
    fn empty_sgr_is_reset() {
        let mut r = AnsiRewriter::new(test_theme());
        let mut out = Vec::new();
        r.transform(b"\x1b[m", &mut out);
        assert_eq!(out, b"\x1b[0m");
    }
}
