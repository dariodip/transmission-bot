use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};
use thiserror::Error;
use tokio::sync::RwLock;
use tracing::{debug, warn};

use crate::config::TransmissionConfig;

use super::types::{
    AddOutcome, AddParams, AddSource, AddedTorrent, SessionInfo, SessionStats, Torrent,
};

const SESSION_HEADER: &str = "x-transmission-session-id";

const JSON_FIELDS: &[&str] = &[
    "id",
    "name",
    "hash_string",
    "status",
    "percent_done",
    "rate_download",
    "rate_upload",
    "eta",
    "total_size",
    "size_when_done",
    "left_until_done",
    "downloaded_ever",
    "uploaded_ever",
    "upload_ratio",
    "added_date",
    "error",
    "error_string",
    "download_dir",
    "labels",
    "is_finished",
    "is_stalled",
    "recheck_progress",
    "seconds_downloading",
    "seconds_seeding",
    "peers_connected",
    "peers_sending_to_us",
    "peers_getting_from_us",
];

const LEGACY_FIELDS: &[&str] = &[
    "id",
    "name",
    "hashString",
    "status",
    "percentDone",
    "rateDownload",
    "rateUpload",
    "eta",
    "totalSize",
    "sizeWhenDone",
    "leftUntilDone",
    "downloadedEver",
    "uploadedEver",
    "uploadRatio",
    "addedDate",
    "error",
    "errorString",
    "downloadDir",
    "labels",
    "isFinished",
    "isStalled",
    "recheckProgress",
    "secondsDownloading",
    "secondsSeeding",
    "peersConnected",
    "peersSendingToUs",
    "peersGettingFromUs",
];

#[derive(Debug, Error)]
pub enum TransError {
    #[error("cannot reach Transmission: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Transmission RPC authentication failed")]
    Auth,
    #[error("Transmission returned HTTP {status}")]
    HttpStatus { status: u16, body: String },
    #[error("Transmission RPC error: {0}")]
    Rpc(String),
    #[error("unexpected Transmission RPC response: {0}")]
    Protocol(String),
}

impl TransError {
    pub fn user_message(&self) -> String {
        match self {
            Self::Http(error) if error.is_connect() => {
                "Cannot reach Transmission. Check that the daemon is running and that \
                 transmission.url is correct."
                    .to_owned()
            }
            Self::Http(error) => format!("Transmission HTTP error: {error}"),
            Self::Auth => "Transmission rejected the RPC credentials. Check \
                            TRANSMISSION_USERNAME and TRANSMISSION_PASSWORD."
                .to_owned(),
            Self::HttpStatus { status: 403, .. } => {
                "Transmission refused the request (HTTP 403). Check its RPC whitelist and \
                 whether the bot is allowed to connect."
                    .to_owned()
            }
            Self::HttpStatus { status: 404, .. } => {
                "Transmission RPC endpoint was not found. Check transmission.url.".to_owned()
            }
            Self::HttpStatus { status, .. } => format!("Transmission returned HTTP {status}."),
            Self::Rpc(message) => format!("Transmission said: {message}"),
            Self::Protocol(message) => format!("Unexpected Transmission response: {message}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RpcMode {
    JsonRpc,
    Legacy,
}

pub struct TransClient {
    http: reqwest::Client,
    url: String,
    auth: Option<(String, String)>,
    session_id: RwLock<Option<String>>,
    next_id: AtomicI64,
    mode: RwLock<RpcMode>,
}

impl TransClient {
    pub fn new(
        config: &TransmissionConfig,
        auth: Option<(String, String)>,
    ) -> Result<Self, TransError> {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("transmission-bot/", env!("CARGO_PKG_VERSION")));

        if config.danger_accept_invalid_certs {
            builder = builder.danger_accept_invalid_certs(true);
        }

        Ok(Self {
            http: builder.build()?,
            url: config.url.clone(),
            auth,
            session_id: RwLock::new(None),
            next_id: AtomicI64::new(1),
            mode: RwLock::new(RpcMode::JsonRpc),
        })
    }

    /// Detect the RPC dialect and return the session information.
    pub async fn connect(&self) -> Result<SessionInfo, TransError> {
        match self.try_jsonrpc_session().await {
            Ok(info) => {
                *self.mode.write().await = RpcMode::JsonRpc;
                debug!("using Transmission JSON-RPC protocol");
                return Ok(info);
            }
            Err(TransError::Auth) => return Err(TransError::Auth),
            Err(error @ TransError::Http(_)) if error_is_connect(&error) => return Err(error),
            Err(error) => {
                debug!(%error, "JSON-RPC session request failed, trying legacy protocol");
            }
        }

        let info = self.try_legacy_session().await?;
        *self.mode.write().await = RpcMode::Legacy;
        debug!("using Transmission legacy RPC protocol");
        Ok(info)
    }

    pub async fn protocol(&self) -> &'static str {
        match *self.mode.read().await {
            RpcMode::JsonRpc => "JSON-RPC 2.0",
            RpcMode::Legacy => "legacy",
        }
    }

    pub async fn torrents(&self, ids: Option<Vec<i64>>) -> Result<Vec<Torrent>, TransError> {
        let mut json_params = Map::new();
        json_params.insert("fields".to_owned(), json!(JSON_FIELDS));
        let mut legacy_params = Map::new();
        legacy_params.insert("fields".to_owned(), json!(LEGACY_FIELDS));

        if let Some(ids) = ids {
            json_params.insert("ids".to_owned(), json!(ids));
            legacy_params.insert("ids".to_owned(), json!(ids));
        }

        let result = self
            .rpc(
                "torrent_get",
                "torrent-get",
                Value::Object(json_params),
                Value::Object(legacy_params),
            )
            .await?;

        let torrents = result
            .get("torrents")
            .cloned()
            .ok_or_else(|| TransError::Protocol("torrent_get had no torrents field".to_owned()))?;

        serde_json::from_value(torrents)
            .map_err(|error| TransError::Protocol(format!("cannot parse torrents: {error}")))
    }

    pub async fn torrent(&self, id: i64) -> Result<Option<Torrent>, TransError> {
        Ok(self.torrents(Some(vec![id])).await?.into_iter().next())
    }

    pub async fn add(&self, params: AddParams) -> Result<AddOutcome, TransError> {
        let mut json_params = Map::new();
        let mut legacy_params = Map::new();

        match &params.source {
            AddSource::Magnet(uri) => {
                json_params.insert("filename".to_owned(), json!(uri));
                legacy_params.insert("filename".to_owned(), json!(uri));
            }
            AddSource::TorrentFile(bytes) => {
                let encoded = BASE64.encode(bytes);
                json_params.insert("metainfo".to_owned(), json!(encoded));
                legacy_params.insert("metainfo".to_owned(), json!(encoded));
            }
        }

        if let Some(dir) = &params.download_dir {
            let dir = dir.to_string_lossy().into_owned();
            json_params.insert("download_dir".to_owned(), json!(dir));
            legacy_params.insert("download-dir".to_owned(), json!(dir));
        }

        if params.paused {
            json_params.insert("paused".to_owned(), json!(true));
            legacy_params.insert("paused".to_owned(), json!(true));
        }

        if !params.labels.is_empty() {
            json_params.insert("labels".to_owned(), json!(params.labels));
            legacy_params.insert("labels".to_owned(), json!(params.labels));
        }

        let result = self
            .rpc(
                "torrent_add",
                "torrent-add",
                Value::Object(json_params),
                Value::Object(legacy_params),
            )
            .await?;

        if let Some(torrent) = result
            .get("torrent_added")
            .or_else(|| result.get("torrent-added"))
            .and_then(parse_added_torrent)
        {
            return Ok(AddOutcome::Added(torrent));
        }

        if let Some(torrent) = result
            .get("torrent_duplicate")
            .or_else(|| result.get("torrent-duplicate"))
            .and_then(parse_added_torrent)
        {
            return Ok(AddOutcome::Duplicate(torrent));
        }

        Err(TransError::Protocol(
            "torrent_add response had neither torrent_added nor torrent_duplicate".to_owned(),
        ))
    }

    pub async fn start(&self, ids: Option<Vec<i64>>) -> Result<(), TransError> {
        self.action("torrent_start", "torrent-start", ids).await
    }

    pub async fn stop(&self, ids: Option<Vec<i64>>) -> Result<(), TransError> {
        self.action("torrent_stop", "torrent-stop", ids).await
    }

    pub async fn remove(&self, ids: Vec<i64>, delete_data: bool) -> Result<(), TransError> {
        let mut json_params = Map::new();
        json_params.insert("ids".to_owned(), json!(ids));
        json_params.insert("delete_local_data".to_owned(), json!(delete_data));
        let mut legacy_params = Map::new();
        legacy_params.insert("ids".to_owned(), json!(ids));
        legacy_params.insert("delete-local-data".to_owned(), json!(delete_data));

        self.rpc(
            "torrent_remove",
            "torrent-remove",
            Value::Object(json_params),
            Value::Object(legacy_params),
        )
        .await?;
        Ok(())
    }

    pub async fn session_get(&self) -> Result<SessionInfo, TransError> {
        let result = self
            .rpc("session_get", "session-get", json!({}), json!({}))
            .await?;
        parse_session(&result)
    }

    pub async fn session_stats(&self) -> Result<SessionStats, TransError> {
        let result = self
            .rpc("session_stats", "session-stats", json!({}), json!({}))
            .await?;
        serde_json::from_value(result)
            .map_err(|error| TransError::Protocol(format!("cannot parse session stats: {error}")))
    }

    async fn action(
        &self,
        json_method: &str,
        legacy_method: &str,
        ids: Option<Vec<i64>>,
    ) -> Result<(), TransError> {
        let (json_params, legacy_params) = match ids {
            Some(ids) => (json!({ "ids": ids }), json!({ "ids": ids })),
            None => (json!({}), json!({})),
        };

        self.rpc(json_method, legacy_method, json_params, legacy_params)
            .await?;
        Ok(())
    }

    async fn try_jsonrpc_session(&self) -> Result<SessionInfo, TransError> {
        let request = json!({
            "jsonrpc": "2.0",
            "id": self.next_request_id(),
            "method": "session_get",
            "params": {},
        });
        let response = self.post(request).await?;

        if let Some(error) = response.get("error").filter(|value| !value.is_null()) {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown JSON-RPC error");
            return Err(TransError::Rpc(message.to_owned()));
        }

        let result = response
            .get("result")
            .ok_or_else(|| TransError::Protocol("JSON-RPC session_get had no result".to_owned()))?;

        let recognized = [
            "version",
            "download_dir",
            "download-dir",
            "rpc_version",
            "rpc-version",
        ]
        .iter()
        .any(|key| result.get(key).is_some());
        if !recognized {
            return Err(TransError::Protocol(
                "JSON-RPC session_get result was not recognized".to_owned(),
            ));
        }

        parse_session(result)
    }

    async fn try_legacy_session(&self) -> Result<SessionInfo, TransError> {
        let request = json!({
            "method": "session-get",
            "arguments": {},
        });
        let response = self.post(request).await?;
        let result = response
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or_default();

        if result != "success" {
            return Err(TransError::Rpc(if result.is_empty() {
                truncate(&response.to_string(), 300)
            } else {
                result.to_owned()
            }));
        }

        let arguments = response.get("arguments").ok_or_else(|| {
            TransError::Protocol("legacy session-get had no arguments".to_owned())
        })?;
        parse_session(arguments)
    }

    async fn rpc(
        &self,
        json_method: &str,
        legacy_method: &str,
        json_params: Value,
        legacy_params: Value,
    ) -> Result<Value, TransError> {
        let mode = *self.mode.read().await;
        let request = match mode {
            RpcMode::JsonRpc => json!({
                "jsonrpc": "2.0",
                "id": self.next_request_id(),
                "method": json_method,
                "params": json_params,
            }),
            RpcMode::Legacy => json!({
                "method": legacy_method,
                "arguments": legacy_params,
            }),
        };

        let response = self.post(request).await?;

        match mode {
            RpcMode::JsonRpc => {
                if let Some(error) = response.get("error").filter(|value| !value.is_null()) {
                    let message = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown JSON-RPC error");
                    return Err(TransError::Rpc(message.to_owned()));
                }
                response.get("result").cloned().ok_or_else(|| {
                    TransError::Protocol(format!("{} response had no result", json_method))
                })
            }
            RpcMode::Legacy => {
                let result = response
                    .get("result")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if result != "success" {
                    return Err(TransError::Rpc(if result.is_empty() {
                        truncate(&response.to_string(), 300)
                    } else {
                        result.to_owned()
                    }));
                }
                Ok(response
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Map::new())))
            }
        }
    }

    async fn post(&self, request: Value) -> Result<Value, TransError> {
        for attempt in 0..2 {
            let mut builder = self.http.post(&self.url).json(&request);

            if let Some(session_id) = self.session_id.read().await.clone() {
                builder = builder.header(SESSION_HEADER, session_id);
            }
            if let Some((username, password)) = &self.auth {
                builder = builder.basic_auth(username, Some(password));
            }

            let response = builder.send().await?;
            let status = response.status();

            if status.as_u16() == 409 && attempt == 0 {
                if let Some(session_id) = response
                    .headers()
                    .get(SESSION_HEADER)
                    .and_then(|value| value.to_str().ok())
                {
                    debug!("stored new Transmission session id");
                    *self.session_id.write().await = Some(session_id.to_owned());
                    continue;
                }
                return Err(TransError::Protocol(
                    "HTTP 409 response did not include a session id".to_owned(),
                ));
            }

            if status.as_u16() == 401 {
                return Err(TransError::Auth);
            }

            let body = response.text().await?;
            if !status.is_success() {
                warn!(status = status.as_u16(), body = %truncate(&body, 300), "Transmission HTTP error");
                return Err(TransError::HttpStatus {
                    status: status.as_u16(),
                    body: truncate(&body, 500),
                });
            }

            return serde_json::from_str(&body).map_err(|error| {
                TransError::Protocol(format!(
                    "invalid JSON response ({error}): {}",
                    truncate(&body, 300)
                ))
            });
        }

        Err(TransError::Protocol(
            "gave up after refreshing the Transmission session id".to_owned(),
        ))
    }

    fn next_request_id(&self) -> i64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }
}

fn parse_session(value: &Value) -> Result<SessionInfo, TransError> {
    serde_json::from_value(value.clone())
        .map_err(|error| TransError::Protocol(format!("cannot parse session: {error}")))
}

fn parse_added_torrent(value: &Value) -> Option<AddedTorrent> {
    Some(AddedTorrent {
        id: value.get("id")?.as_i64()?,
        name: value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("(unnamed torrent)")
            .to_owned(),
    })
}

fn error_is_connect(error: &TransError) -> bool {
    matches!(error, TransError::Http(error) if error.is_connect())
}

fn truncate(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_owned();
    }
    let mut truncated: String = value.chars().take(max_chars).collect();
    truncated.push('…');
    truncated
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{any, body_partial_json, header, method};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use super::*;

    fn config(url: String) -> TransmissionConfig {
        TransmissionConfig {
            url,
            paused_on_add: false,
            labels: Vec::new(),
            danger_accept_invalid_certs: false,
        }
    }

    fn rpc_url(server: &MockServer) -> String {
        format!("{}/transmission/rpc", server.uri())
    }

    #[tokio::test]
    async fn detects_jsonrpc_and_parses_torrents() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({"method": "session_get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "version": "4.1.0",
                    "rpc_version": 17,
                    "rpc_version_semver": "6.0.0",
                    "download_dir": "/media/downloads"
                }
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({"method": "torrent_get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": {
                    "torrents": [{
                        "id": 7,
                        "name": "Some Movie",
                        "hash_string": "abc",
                        "status": 4,
                        "percent_done": 0.5,
                        "rate_download": 2048,
                        "download_dir": "/media/downloads",
                        "is_finished": false
                    }]
                }
            })))
            .mount(&server)
            .await;

        let client = TransClient::new(&config(rpc_url(&server)), None).unwrap();
        let session = client.connect().await.unwrap();
        assert_eq!(session.version.as_deref(), Some("4.1.0"));
        assert_eq!(client.protocol().await, "JSON-RPC 2.0");

        let torrents = client.torrents(None).await.unwrap();
        assert_eq!(torrents.len(), 1);
        assert_eq!(torrents[0].name, "Some Movie");
        assert_eq!(torrents[0].rate_download, 2048);
        assert_eq!(torrents[0].download_dir, "/media/downloads");
    }

    #[tokio::test]
    async fn falls_back_to_legacy_protocol() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({"method": "session-get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": "success",
                "arguments": {
                    "version": "4.0.6",
                    "rpc-version": 17,
                    "download-dir": "/media/downloads"
                }
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({"method": "torrent-get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": "success",
                "arguments": {
                    "torrents": [{
                        "id": 7,
                        "name": "Legacy Torrent",
                        "status": 6,
                        "percentDone": 1.0,
                        "downloadDir": "/media/downloads",
                        "isFinished": true
                    }]
                }
            })))
            .mount(&server)
            .await;

        let client = TransClient::new(&config(rpc_url(&server)), None).unwrap();
        let session = client.connect().await.unwrap();
        assert_eq!(session.version.as_deref(), Some("4.0.6"));
        assert_eq!(client.protocol().await, "legacy");

        let torrents = client.torrents(None).await.unwrap();
        assert_eq!(torrents[0].name, "Legacy Torrent");
        assert!(torrents[0].is_complete());
    }

    #[tokio::test]
    async fn retries_after_409_session_handshake() {
        struct Handshake;

        impl Respond for Handshake {
            fn respond(&self, request: &Request) -> ResponseTemplate {
                if request.headers.get("x-transmission-session-id").is_none() {
                    ResponseTemplate::new(409)
                        .insert_header("x-transmission-session-id", "test-session")
                } else {
                    ResponseTemplate::new(200).set_body_json(json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "version": "4.1.0",
                            "download_dir": "/media/downloads"
                        }
                    }))
                }
            }
        }

        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(Handshake)
            .mount(&server)
            .await;

        let client = TransClient::new(&config(rpc_url(&server)), None).unwrap();
        let session = client.connect().await.unwrap();
        assert_eq!(session.version.as_deref(), Some("4.1.0"));
    }

    #[tokio::test]
    async fn sends_basic_auth() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(header("authorization", "Basic dXNlcjpwYXNz"))
            .and(body_partial_json(json!({"method": "session_get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {"version": "4.1.0", "download_dir": "/media/downloads"}
            })))
            .mount(&server)
            .await;

        let client = TransClient::new(
            &config(rpc_url(&server)),
            Some(("user".to_owned(), "pass".to_owned())),
        )
        .unwrap();
        assert!(client.connect().await.is_ok());
    }

    #[tokio::test]
    async fn parses_duplicate_add_response() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({"method": "session-get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": "success",
                "arguments": {"version": "4.0.6", "download-dir": "/media/downloads"}
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({"method": "torrent-add"})))
            .and(body_partial_json(json!({
                "arguments": {
                    "filename": "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
                    "download-dir": "/media/downloads/Movies"
                }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": "success",
                "arguments": {
                    "torrent-duplicate": {"id": 7, "name": "Some Movie"}
                }
            })))
            .mount(&server)
            .await;

        let client = TransClient::new(&config(rpc_url(&server)), None).unwrap();
        client.connect().await.unwrap();

        let outcome = client
            .add(AddParams {
                source: AddSource::Magnet(
                    "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".to_owned(),
                ),
                download_dir: Some(std::path::PathBuf::from("/media/downloads/Movies")),
                paused: false,
                labels: vec!["telegram".to_owned()],
            })
            .await
            .unwrap();

        assert_eq!(
            outcome,
            AddOutcome::Duplicate(AddedTorrent {
                id: 7,
                name: "Some Movie".to_owned()
            })
        );
    }
}
