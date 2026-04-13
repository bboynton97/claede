use anyhow::{Context, Result};
use portable_pty::{Child, CommandBuilder, MasterPty, NativePtySystem, PtySize, PtySystem};
use std::io::{Read, Write};
use tokio::sync::mpsc;

/// Handle to a spawned Claude Code process running inside a PTY.
pub struct PtyBridge {
    pub master: Box<dyn MasterPty + Send>,
    pub child: Box<dyn Child + Send + Sync>,
}

/// Result of a successful spawn: the bridge handle plus the byte streams.
pub struct PtySession {
    pub bridge: PtyBridge,
    pub output_rx: mpsc::Receiver<Vec<u8>>,
    pub input_tx: mpsc::Sender<Vec<u8>>,
}

pub fn spawn(claude_bin: &str, claude_args: &[String], cols: u16, rows: u16) -> Result<PtySession> {
    let pty_system = NativePtySystem::default();
    let pair = pty_system
        .openpty(PtySize {
            cols,
            rows,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("failed to open PTY")?;

    let mut cmd = CommandBuilder::new(claude_bin);
    for arg in claude_args {
        cmd.arg(arg);
    }
    if let Ok(cwd) = std::env::current_dir() {
        cmd.cwd(cwd);
    }

    let child = pair
        .slave
        .spawn_command(cmd)
        .context("failed to spawn claude — is Claude Code installed and on PATH?")?;

    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().context("clone PTY reader")?;
    let mut writer = pair.master.take_writer().context("take PTY writer")?;

    let (output_tx, output_rx) = mpsc::channel::<Vec<u8>>(256);
    let (input_tx, mut input_rx) = mpsc::channel::<Vec<u8>>(64);

    tokio::task::spawn_blocking(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if output_tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });

    tokio::task::spawn_blocking(move || {
        while let Some(data) = input_rx.blocking_recv() {
            if writer.write_all(&data).is_err() {
                break;
            }
            let _ = writer.flush();
        }
    });

    Ok(PtySession {
        bridge: PtyBridge {
            master: pair.master,
            child,
        },
        output_rx,
        input_tx,
    })
}

impl PtyBridge {
    /// Currently unused — app.rs resizes through a shared Mutex<Master> so it
    /// can be called from the SIGWINCH task. Kept as a convenience for any
    /// future callsite that owns the bridge directly.
    #[allow(dead_code)]
    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.master
            .resize(PtySize {
                cols,
                rows,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("resize pty")
    }
}
