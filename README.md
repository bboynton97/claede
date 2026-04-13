# 🦀 Claede

**Retro-futuristic themed wrapper for Claude Code.**

Claede wraps [Claude Code](https://claude.com/claude-code) via a pseudoterminal and re-renders its entire interface through a themeable component pipeline built with [eye-declare](https://github.com/atuinsh/eye-declare) and [ratatui](https://ratatui.rs).

Every visual element — borders, spinners, text colors, markdown rendering, status bars, backgrounds — is driven by a swappable TOML theme file. Launch with a random theme, cycle themes with a hotkey, or craft your own.

## Bundled Themes

| Theme | Aesthetic |
|-------|-----------|
| **Spacecraft Telemetry** | Orbital control matrix — cyan streams, orange alerts, ALL CAPS headers |
| **MAGI Control** | Evangelion NERV console — polychromatic bordered panels, component indices |
| **Amber CRT** | IBM 5151 monochrome — warm amber phosphor on black |
| **Phosphor Green** | P1 green screen — the hacker's classic |
| **Synthwave** | Neon retrowave — hot pink, electric cyan, chrome on purple |

## Usage

```sh
# Launch with random theme (default)
cargo run

# Pick a specific theme
claede --theme magi-control

# Random theme explicitly
claede --random

# List available themes
claede --list-themes

# Forward args to Claude Code
claede -- --model opus
```

## Creating Themes

Drop a `.toml` file in `~/.config/claede/themes/`:

```toml
[meta]
name = "My Theme"
description = "A custom theme"
font_hint = "Atari ST 8x16"

[palette]
background       = "#000000"
foreground       = "#ffffff"
accent_primary   = "#ff0000"
accent_secondary = "#00ff00"
accent_tertiary  = "#0000ff"
# ... see themes/ for full examples

[spinner]
frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
interval_ms = 80

[effects]
uppercase_headers = true
polychromatic_borders = false
```

See `themes/` for complete theme examples with all available options.

## Recommended Fonts

For the full retro aesthetic, install one of these terminal fonts:

- **[Atari ST 8x16](https://int10h.org/oldschool-pc-fonts/)** — from the Ultimate Oldschool PC Font Pack
- **[IBM VGA 8x16](https://int10h.org/oldschool-pc-fonts/)** — classic VGA terminal
- **[Terminus](https://terminus-font.sourceforge.net/)** — clean bitmap font for long sessions

Set your terminal emulator's font, then set `font_hint` in your theme's `[meta]` section for documentation.

## Architecture

```
User Input → Claede → PTY → Claude Code
                              ↓
                        ANSI Output
                              ↓
              Claede Parser (ANSI → Semantic Events)
                              ↓
              eye-declare State Updates (via Handle)
                              ↓
              Theme-aware Component Tree
                              ↓
              Terminal (re-rendered with theme)
```

Built with:
- [eye-declare](https://github.com/atuinsh/eye-declare) — Declarative inline TUI rendering (Atuin/BinaryMuse)
- [ratatui](https://ratatui.rs) — Terminal UI primitives
- [portable-pty](https://crates.io/crates/portable-pty) — Cross-platform PTY management

## License

MIT
