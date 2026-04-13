# Claede

A retro-futuristic themed wrapper for Claude Code, built in Rust with eye-declare and ratatui.

## Architecture

Claede wraps Claude Code via a PTY bridge, intercepts its output, and re-renders everything through a themeable eye-declare component pipeline. See `docs/DESIGN.md` for full architecture.

Key modules:
- `src/pty/` — PTY spawn, I/O relay, ANSI→semantic parser
- `src/themes/` — TOML theme loader, color resolution, theme discovery
- `src/components/` — eye-declare components (ThemeProvider, ToolCallPanel, etc.)
- `src/app.rs` — Application state, view functions, event loop
- `src/config/` — User settings from ~/.config/claede/config.toml
- `themes/` — Bundled TOML theme files

## Key Dependencies

- `eye_declare` — Declarative inline TUI rendering (by Atuin/BinaryMuse), built on ratatui
- `ratatui-core` + `ratatui-widgets` — Terminal buffer, styles, widget primitives
- `portable-pty` — Cross-platform PTY management
- `vt100` — VT100 terminal emulator for parsing Claude Code's ANSI output
- `crossterm` — Terminal I/O and event handling

## Theme System

Themes are TOML files in `~/.config/claede/themes/` or bundled in `themes/`.
Theme values propagate via eye-declare's context system (`provide_context` / `use_context`).
Every color reference in a theme can be a hex code or a palette name.

## Development

```sh
cargo run -- --list-themes          # list available themes
cargo run -- --theme magi-control   # specific theme
cargo run -- --random               # random theme
cargo run                           # uses config (default: random)
```

## Code Style

- Use `anyhow` for error propagation in application code
- Use `thiserror` for library-level error types
- Prefer eye-declare's `#[component]` + `#[props]` macros over manual Component impls
- Theme values should always be read from context, never hardcoded
