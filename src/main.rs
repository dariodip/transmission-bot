mod config;
mod magnet;
mod paths;
mod render;
mod telegram;
mod transmission;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use teloxide::prelude::{Bot, Requester};
use tokio::time::sleep;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::config::LoadedConfig;
use crate::transmission::{SessionInfo, TransClient, TransError};

#[derive(Debug, Parser)]
#[command(name = "transmission-bot", version, about)]
struct Cli {
    /// Path to config.toml (defaults to CONFIG_PATH or ./config.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    // Validate configuration, connect to Transmission, and exit
    Check,
    // Set the commands to the telegram bot
    SetCommands,
}

#[tokio::main]
async fn main() -> Result<()> {
    init_logging();

    let cli = Cli::parse();
    let loaded = LoadedConfig::load(cli.config)?;

    if loaded.config.telegram.allowed_user_ids.is_empty() {
        warn!(
            "telegram.allowed_user_ids is empty; only /id and /start will work until you add your ID"
        );
    }

    let trans = TransClient::new(&loaded.config.transmission, loaded.auth())
        .context("could not build the Transmission HTTP client")?;

    match cli.command {
        Some(Command::Check) => {
            run_check(&loaded, &trans).await?;
        }
        Some(Command::SetCommands) => {
            run_set_commands(&loaded).await?;
        }
        None => {
            run_bot(loaded, trans).await?;
        }
    }

    Ok(())
}

async fn run_check(loaded: &LoadedConfig, trans: &TransClient) -> Result<()> {
    let session = connect_with_retry(trans, 1).await?;
    let base = resolve_download_base(loaded, &session)?;

    println!("Config: {}", loaded.config_path.display());
    println!(
        "Transmission: {} (RPC {}, protocol {})",
        session.version.as_deref().unwrap_or("unknown"),
        session
            .rpc_version_semver
            .as_deref()
            .map(str::to_owned)
            .or_else(|| session.rpc_version.map(|version| version.to_string()))
            .unwrap_or_else(|| "unknown".to_owned()),
        trans.protocol().await
    );
    println!(
        "Default download dir: {}",
        session.download_dir.as_deref().unwrap_or("unknown")
    );
    println!(
        "Free space: {}",
        session
            .download_dir_free_space
            .map(render::format_bytes)
            .unwrap_or_else(|| "unknown".to_owned())
    );
    match &base {
        Some(base) => println!("Download base: {} (valid)", base.display()),
        None => println!("Download base: unavailable (folder overrides disabled)"),
    }
    println!(
        "Telegram allowed users: {}",
        loaded.config.telegram.allowed_user_ids.len()
    );
    println!(
        "Completion notifications: {}",
        if loaded.config.notifications.on_complete {
            "enabled"
        } else {
            "disabled"
        }
    );

    Ok(())
}

async fn run_set_commands(loaded: &LoadedConfig) -> Result<()> {
    let bot = Bot::new(loaded.bot_token.clone());
    let commands = telegram::commands();
    let count = commands.len();
    bot.set_my_commands(commands)
        .await
        .context("could not register commands with Telegram")?;
    println!("Registered {count} commands with Telegram");
    Ok(())
}

async fn run_bot(loaded: LoadedConfig, trans: TransClient) -> Result<()> {
    let session = connect_with_retry(&trans, 5).await?;
    let base = resolve_download_base(&loaded, &session)?;

    let allowed = loaded.config.telegram.allowed_user_ids.len();
    let notifications = loaded.config.notifications.on_complete;
    let bot = Bot::new(loaded.bot_token);
    let me = bot
        .get_me()
        .await
        .context("could not fetch bot info from Telegram")?;
    let bot_username = me.username().to_owned();
    let state = Arc::new(telegram::AppState {
        config: loaded.config,
        trans,
        session,
        base,
        bot_username,
    });

    info!(
        allowed_users = allowed,
        notifications, "starting Telegram bot"
    );
    telegram::run(bot, state).await;
    Ok(())
}

async fn connect_with_retry(trans: &TransClient, attempts: u32) -> Result<SessionInfo> {
    let mut delay = Duration::from_secs(1);

    for attempt in 1..=attempts {
        match trans.connect().await {
            Ok(info) => return Ok(info),
            Err(error @ TransError::Auth) => {
                bail!("{}", error.user_message());
            }
            Err(error) if attempt == attempts => {
                return Err(error).context("could not connect to Transmission");
            }
            Err(error) => {
                warn!(
                    attempt,
                    attempts,
                    error = %error,
                    "Transmission is not ready, retrying"
                );
                sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(10));
            }
        }
    }

    unreachable!("connect_with_retry always returns")
}

fn resolve_download_base(loaded: &LoadedConfig, session: &SessionInfo) -> Result<Option<PathBuf>> {
    if let Some(configured) = &loaded.config.paths.download_base {
        let base = paths::resolve_base(configured).with_context(|| {
            format!(
                "invalid paths.download_base {} (it must exist and must not be a system directory)",
                configured.display()
            )
        })?;
        info!(base = %base.display(), "using configured download base");
        return Ok(Some(base));
    }

    let Some(default_dir) = session.download_dir.as_deref() else {
        warn!("Transmission did not report a download-dir; folder overrides are disabled");
        return Ok(None);
    };

    match paths::resolve_base(Path::new(default_dir)) {
        Ok(base) => {
            info!(
                base = %base.display(),
                "using Transmission's default download dir as base"
            );
            Ok(Some(base))
        }
        Err(error) => {
            warn!(
                dir = default_dir,
                %error,
                "Transmission's download dir cannot be used as a base; folder overrides are disabled"
            );
            Ok(None)
        }
    }
}

fn init_logging() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,teloxide=warn,reqwest=warn,hyper=warn"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}
