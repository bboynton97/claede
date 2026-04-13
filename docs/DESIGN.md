# Claede — Design Document

## Vision

Claede is a themed wrapper around Claude Code that transforms the terminal experience into something that feels like operating a spacecraft control console, a MAGI-class supercomputer, or a retro BBS from an alternate timeline. It uses **eye-declare** for declarative inline TUI rendering and **ratatui** for low-level terminal primitives, both in Rust.

Claede doesn't replace Claude Code — it proxies it through a PTY, intercepts its output stream, and re-renders everything through a fully themeable component pipeline. Every visual element — borders, spinners, text colors, markdown rendering, status bars, backgrounds — is driven by a swappable theme file.

## Architecture

```
┌──────────────────────────────────────────────────┐
│                   Claede Process                  │
│                                                   │
│  ┌─────────────┐    ┌──────────────────────────┐ │
│  │  PTY Bridge  │───▶│   Output Parser/Router   │ │
│  │  (spawn CC)  │    │   (ANSI → Semantic)      │ │
│  └──────┬───────┘    └──────────┬───────────────┘ │
│         │                       │                  │
│         │              ┌────────▼────────┐        │
│         │              │   App State      │        │
│         │              │   (messages,     │        │
│         │              │    tool calls,   │        │
│         │              │    spinners,     │        │
│         │              │    diffs, etc.)  │        │
│         │              └────────┬────────┘        │
│         │                       │                  │
│         │              ┌────────▼────────┐        │
│  ┌──────▼───────┐      │   Theme Engine   │        │
│  │  Input Relay  │      │   (TOML → Style) │        │
│  │  (keyboard    │      └────────┬────────┘        │
│  │   → CC stdin) │               │                  │
│  └───────────────┘      ┌────────▼────────┐        │
│                         │  eye-declare     │        │
│                         │  View Functions  │        │
│                         │  + Components    │        │
│                         └────────┬────────┘        │
│                                  │                  │
│                         ┌────────▼────────┐        │
│                         │  Terminal Output │        │
│                         │  (ANSI + sync)   │        │
│                         └─────────────────┘        │
└──────────────────────────────────────────────────┘
```

### PTY Bridge

Claude Code is spawned as a child process inside a pseudoterminal (PTY). Claede acts as the controlling terminal:

- **Output capture**: CC's stdout/stderr are read from the PTY master fd, parsed for ANSI sequences, and converted into semantic events (new message, tool call started, spinner active, diff block, markdown content, etc.)
- **Input relay**: User keystrokes are forwarded to CC's stdin via the PTY. Claede intercepts its own hotkeys (theme switcher, etc.) before forwarding.
- **Resize propagation**: Terminal resize signals (SIGWINCH) are forwarded to CC via `ioctl(TIOCSWINSZ)`.

Crate: `portable-pty` or raw `nix::pty` on Unix.

### Output Parser

CC's output is a mix of:
- Plain text messages (assistant responses)
- ANSI-styled regions (diffs, code blocks, tool call headers)
- Spinner animations (thinking indicators)
- Markdown-rendered content
- Status line updates

The parser strips CC's own ANSI styling and converts the output into a structured stream of semantic events that the theme engine can re-style from scratch.

### Theme Engine

Themes are TOML files that define every visual property:

```toml
[meta]
name = "MAGI Control"
author = "claede"
description = "Evangelion NERV operations console"
font_hint = "Atari ST 8x16"  # advisory — user must install

[palette]
background = "#0a0a0f"
foreground = "#33ccff"
accent_primary = "#ff6600"     # orange — warnings, emphasis
accent_secondary = "#00ff88"   # green — success, active
accent_tertiary = "#cc44ff"    # magenta — borders, headers
dim = "#334455"
error = "#ff3344"
muted = "#1a2a3a"

[borders]
style = "rounded"              # rounded | double | thick | ascii | custom
color = "accent_tertiary"
header_bg = "accent_primary"
header_fg = "background"

[spinner]
frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
interval_ms = 80
style = "accent_secondary"
label_style = "foreground"

[spinner.alternatives.radar]
frames = ["◜", "◠", "◝", "◞", "◡", "◟"]
interval_ms = 120

[spinner.alternatives.matrix]
frames = ["▖", "▘", "▝", "▗"]
interval_ms = 100

[markdown]
heading_style = "accent_primary+bold"
code_bg = "#111822"
code_fg = "#88ccff"
inline_code_fg = "accent_secondary"
link_fg = "accent_tertiary+underline"
emphasis_fg = "foreground+italic"
strong_fg = "foreground+bold"

[status_bar]
bg = "#111118"
fg = "dim"
separator = " │ "
model_color = "accent_secondary"
cost_color = "accent_primary"

[tool_call]
header_bg = "accent_tertiary"
header_fg = "background"
border_color = "accent_tertiary"
content_bg = "#0d0d18"

[diff]
added_fg = "#00ff88"
added_bg = "#002211"
removed_fg = "#ff4455"
removed_bg = "#220011"
context_fg = "dim"
hunk_header_fg = "accent_tertiary"

[effects]
# Optional animated effects
scanlines = false
flicker = false
glow = false
crt_curvature = false           # future: GPU-rendered wrapper
```

### Theme Discovery & Random Selection

```
~/.config/claede/themes/
├── magi-control.toml
├── spacecraft-telemetry.toml
├── amber-crt.toml
├── phosphor-green.toml
├── synthwave.toml
├── ice-blue.toml
└── ...

~/.config/claede/config.toml
  [general]
  theme = "random"              # or a specific theme name
  font = "Atari ST 8x16"       # terminal font recommendation
```

On launch, if `theme = "random"`, Claede picks a random `.toml` from the themes directory. The user can also cycle themes with a hotkey (e.g., `Ctrl+T`).

## Component Design (eye-declare)

### Root View

```rust
fn claede_view(state: &ClaedeState) -> Elements {
    element! {
        ThemeProvider(theme: state.theme.clone()) {
            StatusBar(
                key: "status",
                model: state.model.clone(),
                cost: state.cost,
                tokens: state.tokens,
            )

            #(for (i, block) in state.output_blocks.iter().enumerate() {
                OutputBlock(key: format!("block-{i}"), block: block.clone())
            })

            #(if state.thinking {
                ThemedSpinner(key: "thinking", label: "Thinking...")
            })

            InputPrompt(key: "input", focused: state.input_focused)
        }
    }
}
```

### ThemeProvider

Uses eye-declare's context system to propagate theme values to all descendants:

```rust
#[component(props = ThemeProviderProps, children = Elements)]
fn theme_provider(
    props: &ThemeProviderProps,
    hooks: &mut Hooks<ThemeProviderProps, ()>,
    children: Elements,
) -> Elements {
    hooks.provide_context(props.theme.clone());
    children
}
```

### OutputBlock

Dispatches to the right renderer based on content type:

```rust
#[component(props = OutputBlockProps)]
fn output_block(props: &OutputBlockProps, hooks: &mut Hooks<...>) -> Elements {
    let mut theme = None;
    hooks.use_context::<Theme>(|t, _, _| { theme = t.cloned(); });
    let theme = theme.unwrap_or_default();

    match &props.block {
        Block::AssistantMessage(text) => element! {
            ThemedMarkdown(source: text.clone())
        },
        Block::ToolCall { name, content } => element! {
            ToolCallPanel(name: name.clone(), content: content.clone())
        },
        Block::Diff(diff) => element! {
            ThemedDiff(diff: diff.clone())
        },
        Block::CodeBlock { lang, code } => element! {
            ThemedCode(lang: lang.clone(), code: code.clone())
        },
    }
}
```

### ToolCallPanel (the colored bordered panels from image 2)

```rust
#[component(props = ToolCallPanelProps)]
fn tool_call_panel(props: &ToolCallPanelProps, hooks: &mut Hooks<...>) -> Elements {
    let mut theme = None;
    hooks.use_context::<Theme>(|t, _, _| { theme = t.cloned(); });
    let theme = theme.unwrap_or_default();

    element! {
        View(
            border: BorderType::Rounded,
            border_style: Style::default().fg(theme.tool_call.border_color),
            title: props.name.clone(),
            title_style: Style::default()
                .fg(theme.tool_call.header_fg)
                .bg(theme.tool_call.header_bg)
                .add_modifier(Modifier::BOLD),
            background: theme.tool_call.content_bg,
        ) {
            ThemedMarkdown(source: props.content.clone())
        }
    }
}
```

### ThemedSpinner

Reads spinner config from theme context, including custom frame sets:

```rust
#[component(props = ThemedSpinnerProps, state = SpinnerState)]
fn themed_spinner(
    props: &ThemedSpinnerProps,
    state: &SpinnerState,
    hooks: &mut Hooks<...>,
) -> Elements {
    let mut theme = None;
    hooks.use_context::<Theme>(|t, _, _| { theme = t.cloned(); });
    let theme = theme.unwrap_or_default();

    let frames = &theme.spinner.frames;
    let interval = Duration::from_millis(theme.spinner.interval_ms);

    hooks.use_interval(interval, |s| {
        s.frame_index = (s.frame_index + 1) % frames.len();
    });

    let frame = &frames[state.frame_index % frames.len()];

    element! {
        HStack {
            Column(width: Fixed(3)) {
                Text {
                    Span(text: frame.clone(), style: theme.spinner_style())
                }
            }
            Column {
                Text {
                    Span(text: props.label.clone(), style: theme.spinner_label_style())
                }
            }
        }
    }
}
```

## Bundled Themes

### 1. Spacecraft Telemetry (Image 1)
- **Palette**: Deep black bg, cyan/blue primary, orange accents for warnings
- **Borders**: Dashed lines, minimal chrome
- **Font hint**: Atari ST 8x16 or Terminus
- **Spinner**: Braille dots rotating in radar-sweep pattern
- **Headers**: ALL CAPS monospace labels ("CHRONO", "PHASE", "NET STATUS")
- **Special**: Hex dump styling for code blocks

### 2. MAGI Control (Image 2)
- **Palette**: Dark navy bg, multi-color panel borders (green, magenta, orange, yellow, cyan)
- **Borders**: Double-line with colored header bars
- **Font hint**: Atari ST 8x16 or IBM VGA
- **Spinner**: Block characters cycling
- **Headers**: "COMPONENT / LABEL" format with colored backgrounds
- **Status bar**: "DISK PRESSURE / AT 91%" style system readout
- **Special**: Each tool call type gets a different border color

### 3. Amber CRT
- **Palette**: Black bg, amber (#ffaa00) everything
- **Borders**: Single line, amber
- **Font hint**: IBM VGA or Atari ST
- **Spinner**: Classic cursor blink
- **Effects**: Scanline overlay (if supported)

### 4. Phosphor Green
- **Palette**: Black bg, phosphor green (#33ff33)
- **Borders**: ASCII box drawing
- **Font hint**: Terminus or IBM VGA
- **Spinner**: Spinning pipe `|/-\`
- **Effects**: Slight text glow

### 5. Synthwave
- **Palette**: Deep purple bg, hot pink + cyan + yellow
- **Borders**: Thick borders, neon colors
- **Font hint**: Any wide monospace
- **Spinner**: Wave characters `~≈≋`

### 6. Ice Blue
- **Palette**: Near-black bg, ice blue + white + silver
- **Borders**: Rounded, subtle
- **Font hint**: JetBrains Mono or Fira Code
- **Spinner**: Snowflake/dot rotation

## Font Handling

Terminal font is set by the user's terminal emulator, not by Claede directly. Claede can:

1. **Recommend** a font in the theme file (`font_hint`)
2. **Detect** current font capabilities (Unicode support level, Braille support, Nerd Font glyphs)
3. **Adapt** — if Braille characters aren't supported, fall back to ASCII spinner frames
4. **On macOS/iTerm2**: Use escape sequences to suggest a font profile switch (iTerm2 supports `\e]1337;SetProfile=ProfileName\a`)

For the Atari 16-bit aesthetic specifically, the user would install a font like:
- **Atari ST 8x16** (available from int10h.org's Ultimate Oldschool PC Font Pack)
- **IBM VGA 8x16**
- **Terminus**

## Crate Structure

```
claede/
├── Cargo.toml
├── src/
│   ├── main.rs              # Entry point, arg parsing, app setup
│   ├── app.rs               # Application state, Handle usage
│   ├── pty/
│   │   ├── mod.rs
│   │   ├── bridge.rs        # PTY spawn + read/write loop
│   │   └── parser.rs        # ANSI → semantic event parser
│   ├── themes/
│   │   ├── mod.rs
│   │   ├── engine.rs        # TOML loader, Theme struct, discovery
│   │   ├── palette.rs       # Color resolution (name → Color)
│   │   └── defaults.rs      # Embedded fallback themes
│   ├── components/
│   │   ├── mod.rs
│   │   ├── theme_provider.rs
│   │   ├── status_bar.rs
│   │   ├── output_block.rs
│   │   ├── tool_call_panel.rs
│   │   ├── themed_spinner.rs
│   │   ├── themed_markdown.rs
│   │   ├── themed_diff.rs
│   │   ├── themed_code.rs
│   │   └── input_prompt.rs
│   └── config/
│       ├── mod.rs
│       └── settings.rs      # ~/.config/claede/config.toml
├── themes/                   # Bundled theme TOML files
│   ├── spacecraft-telemetry.toml
│   ├── magi-control.toml
│   ├── amber-crt.toml
│   ├── phosphor-green.toml
│   ├── synthwave.toml
│   └── ice-blue.toml
└── docs/
    └── DESIGN.md
```

## Dependencies

```toml
[dependencies]
eye_declare = "0.4"
ratatui-core = "0.2"
ratatui-widgets = "0.2"
crossterm = "0.28"
tokio = { version = "1", features = ["full"] }
portable-pty = "0.8"
toml = "0.8"
serde = { version = "1", features = ["derive"] }
dirs = "6"
rand = "0.9"
clap = { version = "4", features = ["derive"] }
tracing = "0.1"
tracing-subscriber = "0.3"
strip-ansi-escapes = "0.2"
vt100 = "0.15"                # VT100 terminal emulator for parsing CC output
```

## Launch Flow

1. Parse CLI args (`claede`, `claede --theme magi-control`, `claede --list-themes`)
2. Load config from `~/.config/claede/config.toml`
3. Discover themes in `~/.config/claede/themes/` + bundled themes
4. Select theme (random, specified, or default)
5. Set up PTY, spawn `claude` as child process
6. Build eye-declare `Application` with theme context
7. Start async tasks:
   - PTY reader → parse → `handle.update()` state
   - Input reader → filter hotkeys → relay to PTY
   - Theme engine (hot-reload watcher on theme files)
8. `app.run_loop().await`

## Hotkeys (intercepted by Claede, not forwarded to CC)

| Key | Action |
|-----|--------|
| Ctrl+T | Open theme picker overlay |
| Ctrl+Shift+T | Random theme |
| Ctrl+Shift+R | Reload current theme from disk |

All other input passes through to Claude Code.

## Future Ideas

- **Theme marketplace**: Share themes via a git repo or registry
- **GPU rendering mode**: Use ratatui-wgpu or an iced backend for true CRT effects (scanlines, phosphor glow, curvature)
- **Live system telemetry panels**: Show real CPU/memory/disk in the MAGI style alongside Claude Code output
- **Sound effects**: Terminal bell sequences mapped to theme-specific sounds
- **Recording**: Export themed sessions as SVG animations via asciinema
