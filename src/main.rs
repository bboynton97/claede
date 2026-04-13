use anyhow::Result;
use clap::Parser;
use rand::seq::IndexedRandom;
use tracing_subscriber::EnvFilter;

mod app;
mod config;
mod picker;
mod pty;
mod themes;

use config::Settings;
use themes::ThemeEngine;

#[derive(Parser)]
#[command(name = "claede", version, about = "Retro-futuristic themed wrapper for Claude Code")]
struct Cli {
    /// Theme to use (name or path to .toml file)
    #[arg(short, long)]
    theme: Option<String>,

    /// List available themes and exit
    #[arg(long)]
    list_themes: bool,

    /// Randomize theme on launch (overrides config)
    #[arg(long)]
    random: bool,

    /// Arguments to forward to claude code
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    claude_args: Vec<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();
    let settings = Settings::load()?;

    // Theme discovery
    let engine = ThemeEngine::new(&settings)?;
    let available_themes = engine.discover_themes()?;

    if cli.list_themes {
        println!("Available themes:\n");
        for theme_meta in &available_themes {
            println!(
                "  {:<24} {}",
                theme_meta.name,
                theme_meta.description.as_deref().unwrap_or("")
            );
        }
        return Ok(());
    }

    // Theme selection — explicit --theme wins, then --random, then config.
    let theme = if let Some(ref name) = cli.theme {
        engine.load_theme(name)?
    } else if cli.random || settings.general.theme == "random" {
        let mut rng = rand::rng();
        let meta = available_themes
            .choose(&mut rng)
            .expect("no themes available");
        tracing::info!("randomly selected theme: {}", meta.name);
        engine.load_theme(&meta.name)?
    } else {
        engine.load_theme(&settings.general.theme)?
    };

    tracing::info!(theme = %theme.meta.name, "starting claede");
    app::run(theme, cli.claude_args, std::sync::Arc::new(engine)).await
}
