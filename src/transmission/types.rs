use std::path::PathBuf;

use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SessionInfo {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default, alias = "rpc-version")]
    pub rpc_version: Option<i64>,
    #[serde(default, alias = "rpc-version-semver")]
    pub rpc_version_semver: Option<String>,
    #[serde(default, alias = "download-dir")]
    pub download_dir: Option<String>,
    #[serde(default, alias = "download-dir-free-space")]
    pub download_dir_free_space: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Torrent {
    pub id: i64,
    pub name: String,
    #[serde(default, alias = "hashString")]
    pub hash_string: Option<String>,
    #[serde(default)]
    pub status: i64,
    #[serde(default, alias = "percentDone")]
    pub percent_done: f64,
    #[serde(default, alias = "rateDownload")]
    pub rate_download: i64,
    #[serde(default, alias = "rateUpload")]
    pub rate_upload: i64,
    #[serde(default)]
    pub eta: i64,
    #[serde(default, alias = "totalSize")]
    pub total_size: i64,
    #[serde(default, alias = "sizeWhenDone")]
    pub size_when_done: i64,
    #[serde(default, alias = "leftUntilDone")]
    pub left_until_done: i64,
    #[serde(default, alias = "downloadedEver")]
    pub downloaded_ever: i64,
    #[serde(default, alias = "uploadedEver")]
    pub uploaded_ever: i64,
    #[serde(default, alias = "uploadRatio")]
    pub upload_ratio: f64,
    #[serde(default, alias = "addedDate")]
    pub added_date: i64,
    #[serde(default)]
    pub error: i64,
    #[serde(default, alias = "errorString")]
    pub error_string: String,
    #[serde(default, alias = "downloadDir")]
    pub download_dir: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default, alias = "isFinished")]
    pub is_finished: bool,
    #[serde(default, alias = "isStalled")]
    pub is_stalled: bool,
    #[serde(default, alias = "recheckProgress")]
    pub recheck_progress: f64,
    #[serde(default, alias = "secondsDownloading")]
    pub seconds_downloading: i64,
    #[serde(default, alias = "secondsSeeding")]
    pub seconds_seeding: i64,
    #[serde(default, alias = "peersConnected")]
    pub peers_connected: i64,
    #[serde(default, alias = "peersSendingToUs")]
    pub peers_sending_to_us: i64,
    #[serde(default, alias = "peersGettingFromUs")]
    pub peers_getting_from_us: i64,
}

impl Torrent {
    pub fn status(&self) -> TorrentStatus {
        TorrentStatus::from_i64(self.status)
    }

    pub fn is_complete(&self) -> bool {
        self.is_finished || self.percent_done >= 1.0 || self.status == 6
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TorrentStatus {
    Stopped,
    CheckWait,
    Checking,
    DownloadWait,
    Downloading,
    SeedWait,
    Seeding,
    Unknown(i64),
}

impl TorrentStatus {
    pub fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Stopped,
            1 => Self::CheckWait,
            2 => Self::Checking,
            3 => Self::DownloadWait,
            4 => Self::Downloading,
            5 => Self::SeedWait,
            6 => Self::Seeding,
            other => Self::Unknown(other),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::CheckWait => "queued to verify",
            Self::Checking => "verifying",
            Self::DownloadWait => "queued",
            Self::Downloading => "downloading",
            Self::SeedWait => "queued to seed",
            Self::Seeding => "seeding",
            Self::Unknown(_) => "unknown",
        }
    }

    pub fn emoji(self) -> &'static str {
        match self {
            Self::Stopped => "⏸",
            Self::CheckWait | Self::Checking => "🔍",
            Self::DownloadWait | Self::SeedWait => "⏳",
            Self::Downloading => "⬇️",
            Self::Seeding => "🌱",
            Self::Unknown(_) => "❔",
        }
    }

    pub fn is_stopped(self) -> bool {
        matches!(self, Self::Stopped)
    }
}

#[derive(Debug, Clone)]
pub enum AddSource {
    Magnet(String),
    TorrentFile(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct AddParams {
    pub source: AddSource,
    pub download_dir: Option<PathBuf>,
    pub paused: bool,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedTorrent {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddOutcome {
    Added(AddedTorrent),
    Duplicate(AddedTorrent),
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SessionStats {
    #[serde(default, alias = "activeTorrentCount")]
    pub active_torrent_count: i64,
    #[serde(default, alias = "pausedTorrentCount")]
    pub paused_torrent_count: i64,
    #[serde(default, alias = "torrentCount")]
    pub torrent_count: i64,
    #[serde(default, alias = "downloadSpeed")]
    pub download_speed: i64,
    #[serde(default, alias = "uploadSpeed")]
    pub upload_speed: i64,
}
