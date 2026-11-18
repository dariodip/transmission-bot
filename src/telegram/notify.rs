use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use teloxide::prelude::*;
use teloxide::types::ParseMode;
use tokio::time::sleep;
use tracing::{info, warn};

use crate::render;
use crate::transmission::Torrent;

use super::AppState;

pub async fn run(bot: Bot, state: Arc<AppState>) {
    if !state.config.notifications.on_complete {
        info!("completion notifications are disabled");
        return;
    }

    let Some(chat_id) = notification_chat(&state) else {
        warn!("completion notifications are enabled but there is no allowed user or chat_id");
        return;
    };

    let interval = Duration::from_secs(state.config.notifications.poll_interval_secs);
    let mut known: HashMap<i64, bool> = HashMap::new();
    let mut initialized = false;

    loop {
        match state.trans.torrents(None).await {
            Ok(torrents) => {
                let mut present = HashSet::with_capacity(torrents.len());

                for torrent in &torrents {
                    present.insert(torrent.id);
                    let complete = torrent.is_complete();
                    let previous = known.get(&torrent.id).copied().unwrap_or(false);
                    let mut stored_state = complete;

                    if initialized && complete && !previous {
                        if let Err(error) = notify_completion(&bot, chat_id, torrent).await {
                            warn!(
                                torrent_id = torrent.id,
                                %error,
                                "could not send completion notification"
                            );
                            stored_state = false;
                        }
                    }

                    known.insert(torrent.id, stored_state);
                }

                if !initialized {
                    initialized = true;
                    info!(torrents = known.len(), "completion watcher initialized");
                }

                known.retain(|id, _| present.contains(id));
            }
            Err(error) => {
                warn!(%error, "completion watcher could not query Transmission");
            }
        }

        sleep(interval).await;
    }
}

fn notification_chat(state: &AppState) -> Option<ChatId> {
    state.config.notifications.chat_id.map(ChatId).or_else(|| {
        state
            .config
            .telegram
            .allowed_user_ids
            .first()
            .copied()
            .map(ChatId)
    })
}

async fn notify_completion(bot: &Bot, chat_id: ChatId, torrent: &Torrent) -> Result<(), String> {
    let size = render::format_bytes(torrent.size_when_done.max(torrent.total_size));
    let elapsed = render::format_duration(torrent.seconds_downloading);
    let text = format!(
        "🌱 <b>Download complete</b>\n\n<b>{}</b>\n<code>#{}</code> · {} · ratio {} · took {}\n<b>Folder</b> <code>{}</code>",
        render::escape_html(&render::truncate(&torrent.name, 200)),
        torrent.id,
        size,
        render::format_ratio(torrent.upload_ratio),
        elapsed,
        render::escape_html(&torrent.download_dir),
    );

    bot.send_message(chat_id, text)
        .parse_mode(ParseMode::Html)
        .await
        .map_err(|error| error.to_string())?;

    Ok(())
}
