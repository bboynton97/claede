//! Ctrl+T theme picker.
//!
//! Opens as a full-screen overlay (alt screen mode) over Claude Code's UI.
//! While open, user keystrokes drive the picker (↑/↓ to navigate, Enter to
//! apply, Esc/Ctrl+T to cancel). PTY output from CC is buffered by the caller
//! and flushed after the picker closes.

use std::fmt::Write;
use std::path::PathBuf;

use anyhow::Result;

use crate::themes::{color_to_rgb, Theme, ThemeEngine};

/// What the caller should do after feeding input into the picker.
#[derive(Debug)]
pub enum PickerAction {
    /// Nothing changed — do not redraw or close.
    Nothing,
    /// State changed (selection moved) — redraw the picker frame.
    Redraw,
    /// User chose an entry. Load and apply it, then close.
    Apply(usize),
    /// User dismissed without applying. Close and discard.
    Cancel,
}

#[derive(Debug, Clone)]
pub struct PickerEntry {
    /// Key used with `ThemeEngine::load_theme`.
    pub key: String,
    /// Display name shown in the picker.
    pub display: String,
    /// Kept for future "tooltip / details pane" UI.
    #[allow(dead_code)]
    pub description: Option<String>,
    /// Kept for future "(user)" / "(bundled)" label rendering.
    #[allow(dead_code)]
    pub source: PickerSource,
    /// Three accent swatches for the preview strip.
    pub swatches: [(u8, u8, u8); 3],
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum PickerSource {
    Bundled,
    File(PathBuf),
}

pub struct Picker {
    pub entries: Vec<PickerEntry>,
    pub selected: usize,
    /// Bytes buffered across chunks while we wait for a complete escape seq.
    pending: Vec<u8>,
}

impl Picker {
    pub fn new(entries: Vec<PickerEntry>, initial_selection: usize) -> Self {
        let selected = initial_selection.min(entries.len().saturating_sub(1));
        Self {
            entries,
            selected,
            pending: Vec::new(),
        }
    }

    /// Parse a chunk of user input and produce an action.
    pub fn handle_input(&mut self, chunk: &[u8]) -> PickerAction {
        let mut buf: Vec<u8> = Vec::with_capacity(self.pending.len() + chunk.len());
        buf.extend_from_slice(&self.pending);
        buf.extend_from_slice(chunk);
        self.pending.clear();

        let mut i = 0;
        let mut last_action = PickerAction::Nothing;
        while i < buf.len() {
            match buf[i] {
                0x03 | 0x14 => {
                    // Ctrl+C or Ctrl+T → cancel (Ctrl+T toggles the picker off).
                    return PickerAction::Cancel;
                }
                0x1b => {
                    // Terminals write escape sequences atomically, so if 0x1b
                    // is the last byte of a chunk, treat it as a lone Esc.
                    if i + 1 >= buf.len() {
                        return PickerAction::Cancel;
                    }
                    if buf[i + 1] != b'[' && buf[i + 1] != b'O' {
                        return PickerAction::Cancel;
                    }
                    if i + 2 >= buf.len() {
                        // `\x1b[` with no final byte — rare split, buffer rest.
                        self.pending.extend_from_slice(&buf[i..]);
                        break;
                    }
                    match buf[i + 2] {
                        b'A' => {
                            if self.selected > 0 {
                                self.selected -= 1;
                                last_action = PickerAction::Redraw;
                            }
                        }
                        b'B' => {
                            if self.selected + 1 < self.entries.len() {
                                self.selected += 1;
                                last_action = PickerAction::Redraw;
                            }
                        }
                        _ => {}
                    }
                    i += 3;
                    continue;
                }
                b'\r' | b'\n' => {
                    return PickerAction::Apply(self.selected);
                }
                b'k' => {
                    if self.selected > 0 {
                        self.selected -= 1;
                        last_action = PickerAction::Redraw;
                    }
                }
                b'j' => {
                    if self.selected + 1 < self.entries.len() {
                        self.selected += 1;
                        last_action = PickerAction::Redraw;
                    }
                }
                b'q' => {
                    return PickerAction::Cancel;
                }
                _ => {}
            }
            i += 1;
        }

        last_action
    }

    /// Render the picker frame as a string of ANSI + UTF-8 ready to write.
    pub fn render(&self, theme: &Theme, cols: u16, rows: u16) -> String {
        let mut out = String::with_capacity(4096);

        let bg = color_to_rgb(theme.palette.background);
        let fg = color_to_rgb(theme.palette.foreground);
        let border = color_to_rgb(theme.palette.accent_tertiary);
        let title = color_to_rgb(theme.palette.accent_primary);
        let dim = color_to_rgb(theme.palette.dim);
        let sel_bg = color_to_rgb(theme.palette.accent_tertiary);
        let sel_fg = color_to_rgb(theme.palette.background);

        // Fill alt screen with theme background.
        let _ = write!(out, "\x1b[48;2;{};{};{}m\x1b[2J", bg.0, bg.1, bg.2);
        // Hide cursor.
        out.push_str("\x1b[?25l");

        let w: u16 = 54.min(cols.saturating_sub(2));
        let inner_w = w.saturating_sub(2) as usize;
        let entries_h = self.entries.len() as u16;
        let h: u16 = (entries_h + 6).min(rows.saturating_sub(2));
        let x = cols.saturating_sub(w) / 2 + 1;
        let y = rows.saturating_sub(h) / 2 + 1;

        // Borders — rounded box.
        let b_color = format!("\x1b[38;2;{};{};{}m", border.0, border.1, border.2);
        let reset_fg = format!("\x1b[38;2;{};{};{}m", fg.0, fg.1, fg.2);

        // Top border
        move_to(&mut out, x, y);
        out.push_str(&b_color);
        out.push('╭');
        for _ in 0..(w - 2) {
            out.push('─');
        }
        out.push('╮');

        // Title row
        let title_text = " claede · theme picker ";
        let pad_total = inner_w.saturating_sub(title_text.len());
        let pad_left = pad_total / 2;
        let pad_right = pad_total - pad_left;
        move_to(&mut out, x, y + 1);
        out.push_str(&b_color);
        out.push('│');
        for _ in 0..pad_left {
            out.push(' ');
        }
        let _ = write!(out, "\x1b[38;2;{};{};{}m\x1b[1m", title.0, title.1, title.2);
        out.push_str(title_text);
        out.push_str("\x1b[22m");
        out.push_str(&b_color);
        for _ in 0..pad_right {
            out.push(' ');
        }
        out.push('│');

        // Separator row
        move_to(&mut out, x, y + 2);
        out.push_str(&b_color);
        out.push('├');
        for _ in 0..(w - 2) {
            out.push('─');
        }
        out.push('┤');

        // Entry rows
        for (i, entry) in self.entries.iter().enumerate() {
            let row = y + 3 + i as u16;
            if row >= y + h - 2 {
                break;
            }
            move_to(&mut out, x, row);
            out.push_str(&b_color);
            out.push('│');

            let is_selected = i == self.selected;
            if is_selected {
                let _ = write!(
                    out,
                    "\x1b[48;2;{};{};{}m\x1b[38;2;{};{};{}m",
                    sel_bg.0, sel_bg.1, sel_bg.2, sel_fg.0, sel_fg.1, sel_fg.2
                );
            } else {
                let _ = write!(out, "\x1b[48;2;{};{};{}m", bg.0, bg.1, bg.2);
                out.push_str(&reset_fg);
            }

            let marker = if is_selected { " ▸ " } else { "   " };
            out.push_str(marker);
            let name = truncate(&entry.display, inner_w.saturating_sub(3 + 8 + 1));
            let _ = write!(out, "{name}");

            // Pad to right side, then swatches.
            let name_visible = name.chars().count();
            let used = 3 + name_visible + 1 + 6; // marker + name + space + swatches
            if inner_w > used {
                for _ in 0..(inner_w - used) {
                    out.push(' ');
                }
            }

            // Three swatch cells.
            for (r, g, b) in entry.swatches.iter() {
                let _ = write!(out, "\x1b[48;2;{r};{g};{b}m  ");
            }
            // Reset background for the closing border.
            let _ = write!(out, "\x1b[48;2;{};{};{}m", bg.0, bg.1, bg.2);
            out.push_str(&b_color);
            out.push('│');
        }

        // Bottom padding / footer
        let footer_row = y + h - 2;
        move_to(&mut out, x, footer_row);
        out.push_str(&b_color);
        out.push('│');
        let footer_text = " ↑↓ navigate    ↵ apply    esc cancel ";
        let pad_total = inner_w.saturating_sub(footer_text.chars().count());
        let pad_left = pad_total / 2;
        let pad_right = pad_total - pad_left;
        for _ in 0..pad_left {
            out.push(' ');
        }
        let _ = write!(out, "\x1b[38;2;{};{};{}m", dim.0, dim.1, dim.2);
        out.push_str(footer_text);
        out.push_str(&b_color);
        for _ in 0..pad_right {
            out.push(' ');
        }
        out.push('│');

        // Bottom border
        move_to(&mut out, x, y + h - 1);
        out.push_str(&b_color);
        out.push('╰');
        for _ in 0..(w - 2) {
            out.push('─');
        }
        out.push('╯');

        // Reset style.
        out.push_str("\x1b[0m");
        out
    }
}

/// Cursor absolute position (1-indexed).
fn move_to(out: &mut String, x: u16, y: u16) {
    let _ = write!(out, "\x1b[{y};{x}H");
}

fn truncate(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let take = max_chars - 1;
    let mut out: String = s.chars().take(take).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(n: usize) -> Picker {
        let entries: Vec<PickerEntry> = (0..n)
            .map(|i| PickerEntry {
                key: format!("t{i}"),
                display: format!("Theme {i}"),
                description: None,
                source: PickerSource::Bundled,
                swatches: [(0, 0, 0); 3],
            })
            .collect();
        Picker::new(entries, 0)
    }

    #[test]
    fn down_arrow_moves_selection() {
        let mut p = sample(3);
        let a = p.handle_input(b"\x1b[B");
        assert!(matches!(a, PickerAction::Redraw));
        assert_eq!(p.selected, 1);
    }

    #[test]
    fn up_arrow_clamps_at_top() {
        let mut p = sample(3);
        let a = p.handle_input(b"\x1b[A");
        assert!(matches!(a, PickerAction::Nothing));
        assert_eq!(p.selected, 0);
    }

    #[test]
    fn down_arrow_clamps_at_bottom() {
        let mut p = sample(2);
        p.selected = 1;
        let a = p.handle_input(b"\x1b[B");
        assert!(matches!(a, PickerAction::Nothing));
        assert_eq!(p.selected, 1);
    }

    #[test]
    fn enter_applies() {
        let mut p = sample(3);
        p.selected = 2;
        assert!(matches!(p.handle_input(b"\r"), PickerAction::Apply(2)));
    }

    #[test]
    fn lone_esc_cancels() {
        let mut p = sample(3);
        assert!(matches!(p.handle_input(b"\x1b"), PickerAction::Cancel));
    }

    #[test]
    fn ctrl_t_cancels() {
        let mut p = sample(3);
        assert!(matches!(p.handle_input(b"\x14"), PickerAction::Cancel));
    }

    #[test]
    fn q_cancels() {
        let mut p = sample(3);
        assert!(matches!(p.handle_input(b"q"), PickerAction::Cancel));
    }

    #[test]
    fn vim_jk_navigate() {
        let mut p = sample(3);
        assert!(matches!(p.handle_input(b"j"), PickerAction::Redraw));
        assert_eq!(p.selected, 1);
        assert!(matches!(p.handle_input(b"k"), PickerAction::Redraw));
        assert_eq!(p.selected, 0);
    }

    #[test]
    fn split_csi_across_chunks() {
        let mut p = sample(3);
        let a = p.handle_input(b"\x1b[");
        assert!(matches!(a, PickerAction::Nothing));
        let b = p.handle_input(b"B");
        assert!(matches!(b, PickerAction::Redraw));
        assert_eq!(p.selected, 1);
    }
}

/// Build a PickerEntry list from the theme engine by loading every discovered
/// theme (so we have palettes for swatches). Themes that fail to parse are
/// skipped with a debug log.
pub fn build_entries(engine: &ThemeEngine) -> Result<Vec<PickerEntry>> {
    let metas = engine.discover_themes()?;
    let mut out = Vec::with_capacity(metas.len());
    for meta in metas {
        // Key to load with: bundled → display name (per engine's matching),
        // file-based → file stem.
        let key = meta.name.clone();
        match engine.load_theme(&key) {
            Ok(theme) => {
                let swatches = [
                    color_to_rgb(theme.palette.accent_primary),
                    color_to_rgb(theme.palette.accent_secondary),
                    color_to_rgb(theme.palette.accent_tertiary),
                ];
                let source = if meta.bundled {
                    PickerSource::Bundled
                } else {
                    PickerSource::File(meta.path.clone())
                };
                out.push(PickerEntry {
                    key,
                    display: meta.name.clone(),
                    description: meta.description.clone(),
                    source,
                    swatches,
                });
            }
            Err(e) => {
                tracing::debug!(theme = %meta.name, error = %e, "skip broken theme in picker");
            }
        }
    }
    Ok(out)
}
