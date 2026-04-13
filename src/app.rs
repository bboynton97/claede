use anyhow::{Context, Result};
use std::sync::{Arc, Mutex, RwLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::picker::{self, Picker, PickerAction};
use crate::pty;
use crate::pty::parser::{AnsiRewriter, SharedTheme};
use crate::themes::{watch as theme_watch, Theme, ThemeEngine};

type SharedMaster = Arc<Mutex<Box<dyn portable_pty::MasterPty + Send>>>;

/// Run the themed Claude Code wrapper until CC exits.
pub async fn run(
    theme: Theme,
    claude_args: Vec<String>,
    engine: Arc<ThemeEngine>,
) -> Result<()> {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((120, 30));
    let theme_path = theme.meta.path.clone();
    let shared_theme: SharedTheme = Arc::new(RwLock::new(theme));

    crossterm::terminal::enable_raw_mode().context("enable raw mode")?;
    let _guard = RawModeGuard;

    // Pre-load all discovered themes so the picker can show swatches without
    // re-reading files every time.
    let picker_entries = picker::build_entries(&engine).unwrap_or_default();

    // File-based hot-reload of the active theme (if it came from disk).
    let mut watcher = if !theme_path.as_os_str().is_empty() {
        match theme_watch::spawn(shared_theme.clone(), theme_path) {
            Ok(h) => Some(h),
            Err(e) => {
                tracing::warn!(error = %e, "theme hot-reload disabled");
                None
            }
        }
    } else {
        None
    };

    let session = pty::spawn("claude", &claude_args, cols, rows).context("spawn claude")?;
    let pty::PtySession {
        bridge,
        mut output_rx,
        input_tx,
    } = session;
    let pty::PtyBridge { master, mut child } = bridge;
    let master: SharedMaster = Arc::new(Mutex::new(master));

    // Stdin → chunks channel.
    let (stdin_tx, mut stdin_rx) = mpsc::channel::<Vec<u8>>(64);
    let _stdin_task = tokio::spawn(async move {
        let mut stdin = tokio::io::stdin();
        let mut buf = [0u8; 1024];
        loop {
            match stdin.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    if stdin_tx.send(buf[..n].to_vec()).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    // Child exit → oneshot.
    let (exit_tx, mut exit_rx) = oneshot::channel::<i32>();
    let _child_task = tokio::task::spawn_blocking(move || {
        let code = child
            .wait()
            .map(|s| s.exit_code() as i32)
            .unwrap_or(1);
        let _ = exit_tx.send(code);
    });

    // SIGWINCH → resize PTY + possibly redraw picker.
    let resize_master = master.clone();
    let (resize_tx, mut resize_rx) = mpsc::unbounded_channel::<()>();
    let _resize_task = tokio::spawn(async move {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let Ok(mut winch) = signal(SignalKind::window_change()) else {
                return;
            };
            while winch.recv().await.is_some() {
                let Ok((c, r)) = crossterm::terminal::size() else {
                    continue;
                };
                if let Ok(m) = resize_master.lock() {
                    let _ = m.resize(portable_pty::PtySize {
                        cols: c,
                        rows: r,
                        pixel_width: 0,
                        pixel_height: 0,
                    });
                }
                let _ = resize_tx.send(());
            }
        }
    });

    // Main event loop state.
    let mut rewriter = AnsiRewriter::new(shared_theme.clone());
    let mut stdout = tokio::io::stdout();
    let mut picker: Option<Picker> = None;
    let mut output_buffer: Vec<u8> = Vec::new();
    let mut scratch: Vec<u8> = Vec::with_capacity(16 * 1024);

    // select! arm guards: once a channel closes, disable that arm so it
    // doesn't fire repeatedly with None and spin the loop.
    let mut output_done = false;
    let mut stdin_done = false;
    let mut resize_done = false;

    let exit_code: i32 = loop {
        tokio::select! {
            code = &mut exit_rx => {
                break code.unwrap_or(1);
            }
            chunk = output_rx.recv(), if !output_done => {
                let Some(chunk) = chunk else {
                    output_done = true;
                    continue;
                };
                if picker.is_some() {
                    output_buffer.extend_from_slice(&chunk);
                } else {
                    scratch.clear();
                    rewriter.transform(&chunk, &mut scratch);
                    let _ = stdout.write_all(&scratch).await;
                    let _ = stdout.flush().await;
                }
            }
            chunk = stdin_rx.recv(), if !stdin_done => {
                let Some(chunk) = chunk else {
                    stdin_done = true;
                    continue;
                };
                if let Some(p) = picker.as_mut() {
                    let action = p.handle_input(&chunk);
                    match action {
                        PickerAction::Nothing => {}
                        PickerAction::Redraw => {
                            redraw_picker(p, &shared_theme, &mut stdout).await?;
                        }
                        PickerAction::Apply(idx) => {
                            let entry = p.entries.get(idx).cloned();
                            if let Some(entry) = entry {
                                apply_picker_choice(&entry, &engine, &shared_theme, &mut watcher);
                            }
                            close_picker(&mut picker, &mut output_buffer, &mut rewriter, &mut scratch, &mut stdout).await?;
                        }
                        PickerAction::Cancel => {
                            close_picker(&mut picker, &mut output_buffer, &mut rewriter, &mut scratch, &mut stdout).await?;
                        }
                    }
                } else if let Some(rest) = strip_ctrl_t(&chunk) {
                    // Ctrl+T pressed — forward any bytes before/after it (there
                    // usually won't be any — users don't paste Ctrl+T) and open
                    // the picker.
                    if !rest.is_empty() {
                        let _ = input_tx.send(rest).await;
                    }
                    if !picker_entries.is_empty() {
                        open_picker(
                            &mut picker,
                            &picker_entries,
                            &shared_theme,
                            &mut stdout,
                        )
                        .await?;
                    }
                } else {
                    let _ = input_tx.send(chunk).await;
                }
            }
            ev = resize_rx.recv(), if !resize_done => {
                if ev.is_none() {
                    resize_done = true;
                    continue;
                }
                if let Some(p) = picker.as_mut() {
                    redraw_picker(p, &shared_theme, &mut stdout).await?;
                }
            }
        }
    };

    // Child is done — shut everything down.
    if let Some(w) = watcher.take() {
        w.task.abort();
    }
    drop(master);

    if exit_code != 0 {
        tracing::debug!("claude exited with code {exit_code}");
    }
    Ok(())
}

/// Look for Ctrl+T (0x14) in a stdin chunk. If present, return the remaining
/// bytes with the Ctrl+T(s) stripped so the caller can forward them. If not
/// present, return None.
fn strip_ctrl_t(chunk: &[u8]) -> Option<Vec<u8>> {
    if !chunk.contains(&0x14) {
        return None;
    }
    Some(chunk.iter().copied().filter(|&b| b != 0x14).collect())
}

async fn open_picker(
    picker: &mut Option<Picker>,
    entries: &[picker::PickerEntry],
    shared_theme: &SharedTheme,
    stdout: &mut tokio::io::Stdout,
) -> Result<()> {
    let current_name = shared_theme
        .read()
        .ok()
        .map(|t| t.meta.name.clone())
        .unwrap_or_default();
    let initial = entries
        .iter()
        .position(|e| e.display == current_name)
        .unwrap_or(0);
    let p = Picker::new(entries.to_vec(), initial);

    // Enter alt screen + hide cursor.
    stdout.write_all(b"\x1b[?1049h\x1b[?25l").await?;
    stdout.flush().await?;

    *picker = Some(p);
    if let Some(p) = picker.as_ref() {
        redraw_picker(p, shared_theme, stdout).await?;
    }
    Ok(())
}

async fn redraw_picker(
    p: &Picker,
    shared_theme: &SharedTheme,
    stdout: &mut tokio::io::Stdout,
) -> Result<()> {
    let (raw_cols, raw_rows) = crossterm::terminal::size().unwrap_or((80, 24));
    // Guard against 0-sized or absurdly-large terminals — either would make
    // the picker render as either nothing or hundreds of KB of borders.
    let cols = raw_cols.clamp(40, 400);
    let rows = raw_rows.clamp(10, 200);
    let frame = {
        let theme = shared_theme.read().ok();
        match theme {
            Some(t) => p.render(&t, cols, rows),
            None => return Ok(()),
        }
    };
    stdout.write_all(frame.as_bytes()).await?;
    stdout.flush().await?;
    Ok(())
}

async fn close_picker(
    picker: &mut Option<Picker>,
    buffer: &mut Vec<u8>,
    rewriter: &mut AnsiRewriter,
    scratch: &mut Vec<u8>,
    stdout: &mut tokio::io::Stdout,
) -> Result<()> {
    *picker = None;

    // Exit alt screen + restore cursor.
    stdout.write_all(b"\x1b[?25h\x1b[?1049l").await?;

    // Flush any PTY bytes that arrived while picker was open.
    if !buffer.is_empty() {
        scratch.clear();
        rewriter.transform(buffer, scratch);
        stdout.write_all(scratch).await?;
        buffer.clear();
    }
    stdout.flush().await?;
    Ok(())
}

fn apply_picker_choice(
    entry: &picker::PickerEntry,
    engine: &ThemeEngine,
    shared_theme: &SharedTheme,
    watcher: &mut Option<theme_watch::WatcherHandle>,
) {
    match engine.load_theme(&entry.key) {
        Ok(new_theme) => {
            let new_path = new_theme.meta.path.clone();
            if let Ok(mut slot) = shared_theme.write() {
                *slot = new_theme;
            }
            // Replace the file-watcher with one on the new theme's file (or
            // drop it if the new theme is bundled).
            if let Some(old) = watcher.take() {
                old.task.abort();
            }
            if !new_path.as_os_str().is_empty() {
                match theme_watch::spawn(shared_theme.clone(), new_path) {
                    Ok(h) => *watcher = Some(h),
                    Err(e) => tracing::warn!(error = %e, "theme hot-reload disabled"),
                }
            }
            tracing::info!(theme = %entry.display, "theme applied");
        }
        Err(e) => {
            tracing::warn!(theme = %entry.display, error = %e, "failed to load theme");
        }
    }
}

/// Restores cooked mode on drop, even on panic.
struct RawModeGuard;
impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
        // Belt and suspenders: make sure we aren't left in alt-screen or with
        // a hidden cursor if we die while the picker was open.
        use std::io::Write;
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x1b[?25h\x1b[?1049l\x1b[0m");
        let _ = out.flush();
    }
}
