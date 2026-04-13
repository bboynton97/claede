//! Theme file hot-reload.
//!
//! Watches the active theme file (if it was loaded from disk) and re-parses
//! it whenever it changes. Editors commonly save via a `.tmp` file + rename,
//! which notifies at the directory level, so we watch the parent directory
//! and filter events by filename. Bursts of events are debounced.

use anyhow::{Context, Result};
use notify::{RecursiveMode, Watcher};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::pty::parser::SharedTheme;
use crate::themes::Theme;

const DEBOUNCE: Duration = Duration::from_millis(120);

pub struct WatcherHandle {
    _watcher: Box<dyn Watcher + Send + Sync>,
    pub task: tokio::task::JoinHandle<()>,
}

/// Start watching `theme_path` and swap `shared_theme` whenever the file
/// changes. Returns a handle whose Drop stops the watcher.
pub fn spawn(shared_theme: SharedTheme, theme_path: PathBuf) -> Result<WatcherHandle> {
    let parent: PathBuf = theme_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let filename: Option<OsString> = theme_path.file_name().map(|s| s.to_os_string());

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<notify::Event>();

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            let _ = tx.send(ev);
        }
    })
    .context("create file watcher")?;

    watcher
        .watch(&parent, RecursiveMode::NonRecursive)
        .with_context(|| format!("watch theme dir {}", parent.display()))?;

    let reload_path = theme_path.clone();
    let task = tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            if !event_touches_file(&ev, filename.as_deref()) {
                continue;
            }

            // Debounce: wait briefly, then drain anything else that piled up.
            tokio::time::sleep(DEBOUNCE).await;
            while rx.try_recv().is_ok() {}

            match Theme::load_from_file(&reload_path) {
                Ok(new_theme) => {
                    if let Ok(mut slot) = shared_theme.write() {
                        *slot = new_theme;
                    }
                    tracing::info!(path = %reload_path.display(), "theme reloaded");
                }
                Err(e) => {
                    tracing::warn!(error = %e, "theme reload failed");
                }
            }
        }
    });

    Ok(WatcherHandle {
        _watcher: Box::new(watcher),
        task,
    })
}

fn event_touches_file(ev: &notify::Event, filename: Option<&std::ffi::OsStr>) -> bool {
    match filename {
        None => true,
        Some(name) => ev.paths.iter().any(|p| p.file_name() == Some(name)),
    }
}
