use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use url::Url;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub telegram: TelegramConfig,
    pub transmission: TransmissionConfig,
    pub paths: PathsConfig,
    pub notifications: NotificationsConfig,
    pub bot: BotConfig,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TelegramConfig {
    pub allowed_user_ids: Vec<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct TransmissionConfig {
    pub url: String,
    pub paused_on_add: bool,
    pub labels: Vec<String>,
    pub danger_accept_invalid_certs: bool,
}

impl Default for TransmissionConfig {
    fn default() -> Self {
        Self {
            url: "http://127.0.0.1:9091/transmission/rpc".to_owned(),
            paused_on_add: false,
            labels: Vec::new(),
            danger_accept_invalid_certs: false,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PathsConfig {
    /// Optional base directory for subfolders requested with `--dir`.
    /// When absent the session download-dir reported by Transmission is used.
    pub download_base: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct NotificationsConfig {
    pub on_complete: bool,
    pub chat_id: Option<i64>,
    pub poll_interval_secs: u64,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            on_complete: true,
            chat_id: None,
            poll_interval_secs: 30,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BotConfig {
    pub list_page_size: usize,
    pub max_torrent_file_mb: u64,
}

impl Default for BotConfig {
    fn default() -> Self {
        Self {
            list_page_size: 10,
            max_torrent_file_mb: 10,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: Config,
    pub bot_token: String,
    pub transmission_username: Option<String>,
    pub transmission_password: Option<String>,
    pub config_path: PathBuf,
}

impl LoadedConfig {
    pub fn load(explicit_path: Option<PathBuf>) -> Result<Self> {
        let config_path = explicit_path
            .or_else(|| env::var_os("CONFIG_PATH").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("config.toml"));

        load_dotenv(&config_path);

        let raw = fs::read_to_string(&config_path).with_context(|| {
            format!(
                "cannot read config file {} (copy config.example.toml to config.toml)",
                config_path.display()
            )
        })?;
        let mut config: Config = toml::from_str(&raw)
            .with_context(|| format!("invalid TOML in {}", config_path.display()))?;

        let bot_token = required_env("TELEGRAM_BOT_TOKEN")?;
        let transmission_username = optional_env("TRANSMISSION_USERNAME");
        let transmission_password = optional_env("TRANSMISSION_PASSWORD");

        if transmission_password.is_some() && transmission_username.is_none() {
            bail!("TRANSMISSION_PASSWORD is set but TRANSMISSION_USERNAME is not");
        }

        config.transmission.url = normalize_transmission_url(&config.transmission.url)?;
        config.telegram.allowed_user_ids.sort_unstable();
        config.telegram.allowed_user_ids.dedup();

        ensure!(
            (5..=3600).contains(&config.notifications.poll_interval_secs),
            "notifications.poll_interval_secs must be between 5 and 3600"
        );
        ensure!(
            (1..=10).contains(&config.bot.list_page_size),
            "bot.list_page_size must be between 1 and 10"
        );
        ensure!(
            (1..=100).contains(&config.bot.max_torrent_file_mb),
            "bot.max_torrent_file_mb must be between 1 and 100"
        );
        ensure!(
            config.transmission.labels.len() <= 10,
            "transmission.labels supports at most 10 labels"
        );

        let mut labels = Vec::new();
        for label in &config.transmission.labels {
            let label = validate_label(label)?;
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        config.transmission.labels = labels;

        if let Some(base) = &config.paths.download_base {
            ensure!(
                base.is_absolute(),
                "paths.download_base must be an absolute path, got {}",
                base.display()
            );
        }

        Ok(Self {
            config,
            bot_token,
            transmission_username,
            transmission_password,
            config_path,
        })
    }

    pub fn auth(&self) -> Option<(String, String)> {
        self.transmission_username.as_ref().map(|username| {
            (
                username.clone(),
                self.transmission_password.clone().unwrap_or_default(),
            )
        })
    }
}

pub fn normalize_transmission_url(raw: &str) -> Result<String> {
    let mut url = Url::parse(raw).with_context(|| format!("invalid transmission.url: {raw}"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https"),
        "transmission.url must use http or https"
    );
    ensure!(url.host_str().is_some(), "transmission.url has no host");

    if url.path().is_empty() || url.path() == "/" {
        url.set_path("/transmission/rpc");
    }

    Ok(url.to_string())
}

pub fn validate_label(label: &str) -> Result<String> {
    let label = label.trim();
    ensure!(!label.is_empty(), "labels cannot be empty");
    ensure!(
        label.chars().count() <= 32,
        "label {label:?} is longer than 32 characters"
    );
    ensure!(
        !label.chars().any(char::is_control),
        "label {label:?} contains control characters"
    );
    Ok(label.to_owned())
}

fn load_dotenv(config_path: &Path) {
    let configured = config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(".env");
    if configured.is_file() {
        let _ = dotenvy::from_path(&configured);
    }
    let _ = dotenvy::dotenv();
}

fn required_env(name: &str) -> Result<String> {
    let value = env::var(name).unwrap_or_default();
    if value.trim().is_empty() {
        bail!("{name} is not set (add it to .env or the service environment)");
    }
    Ok(value.trim().to_owned())
}

fn optional_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(
            config.transmission.url,
            "http://127.0.0.1:9091/transmission/rpc"
        );
        assert!(config.notifications.on_complete);
        assert_eq!(config.bot.list_page_size, 10);
    }

    #[test]
    fn adds_rpc_path_when_missing() {
        assert_eq!(
            normalize_transmission_url("http://127.0.0.1:9091").unwrap(),
            "http://127.0.0.1:9091/transmission/rpc"
        );
        assert_eq!(
            normalize_transmission_url("http://127.0.0.1:9091/transmission/rpc").unwrap(),
            "http://127.0.0.1:9091/transmission/rpc"
        );
    }

    #[test]
    fn rejects_non_http_urls() {
        assert!(normalize_transmission_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn label_validation() {
        assert_eq!(validate_label("  movies ").unwrap(), "movies");
        assert!(validate_label("").is_err());
        assert!(validate_label("bad\nlabel").is_err());
        assert!(validate_label(&"x".repeat(33)).is_err());
    }
}
