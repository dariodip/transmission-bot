pub mod args;
mod commands;
mod notify;
mod upload;

pub use commands::commands;

use std::path::PathBuf;
use std::sync::Arc;

use teloxide::dptree;
use teloxide::prelude::*;
use teloxide::types::{CallbackQuery, Document};

use crate::config::Config;
use crate::transmission::{SessionInfo, TransClient};

pub struct AppState {
    pub config: Config,
    pub trans: TransClient,
    pub session: SessionInfo,
    pub base: Option<PathBuf>,
    pub bot_username: String,
}

impl AppState {
    pub fn is_authorized(&self, user_id: i64) -> bool {
        self.config.telegram.allowed_user_ids.contains(&user_id)
    }

    pub fn base_display(&self) -> Option<String> {
        self.base
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
    }
}

pub async fn run(bot: Bot, state: Arc<AppState>) {
    // starts the notifier for completed torrents
    tokio::spawn(notify::run(bot.clone(), state.clone()));

    // starts two watchers: file (.torrent) and message
    let message_handler = Update::filter_message()
        .branch(Message::filter_document().endpoint(
            |bot: Bot, msg: Message, document: Document, state: Arc<AppState>| async move {
                commands::handle_document(bot, msg, document, state).await;
                Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
            },
        ))
        .branch(Message::filter_text().endpoint(
            |bot: Bot, msg: Message, state: Arc<AppState>| async move {
                commands::handle_message(bot, msg, state).await;
                Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
            },
        ));

    // manages inline messages (e.g. pagination)
    let callback_handler = Update::filter_callback_query().endpoint(
        |bot: Bot, query: CallbackQuery, state: Arc<AppState>| async move {
            commands::handle_callback(bot, query, state).await;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        },
    );

    let schema = dptree::entry()
        .branch(message_handler)
        .branch(callback_handler);

    // starts the dispatcher
    Dispatcher::builder(bot, schema)
        .dependencies(dptree::deps![state])
        .enable_ctrlc_handler()
        .build()
        .dispatch()
        .await;
}
