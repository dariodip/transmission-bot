// teloxide-macros 0.10 emits empty alias guards (`c if [].contains(&c)`), which
// newer rustc lints as unreachable code inside the derived impl.
#![allow(unreachable_code)]

use std::sync::Arc;

use teloxide::prelude::*;
use teloxide::types::{
    BotCommand, CallbackQuery, ChatId, Document, InlineKeyboardButton, InlineKeyboardMarkup,
    Message, MessageId, ParseMode,
};
use teloxide::utils::command::{BotCommands, ParseError};
use tracing::{debug, info, warn};

use crate::magnet::{looks_like_magnet, parse_magnet};
use crate::paths::resolve_subdir;
use crate::render;
use crate::transmission::{AddOutcome, AddParams, AddSource, Torrent};

use super::AppState;
use super::args::{AddOptions, parse_add_options};
use super::upload::download_torrent_file;

#[derive(BotCommands, Clone, Debug, PartialEq, Eq)]
#[command(rename_rule = "lowercase")]
enum Command {
    /// Start the bot
    Start,
    /// Show help
    Help,
    /// Add a magnet link or reply to a .torrent file
    Add(String),
    /// List torrents
    List(String),
    /// Show torrent status
    Status(String),
    /// Pause a torrent
    Pause(String),
    /// Resume a torrent
    Resume(String),
    /// Remove a torrent
    Remove(String),
    /// Show session stats
    Stats,
    /// Show your Telegram user ID
    Id,
}

pub fn commands() -> Vec<BotCommand> {
    Command::descriptions()
        .to_string()
        .lines()
        .filter_map(|line| {
            let line = line.strip_prefix('/')?;
            let (cmd, desc) = line.split_once(" — ")?;
            Some(BotCommand::new(cmd.trim(), desc.trim()))
        })
        .collect()
}

pub async fn handle_message(bot: Bot, msg: Message, state: Arc<AppState>) {
    if !msg.chat.is_private() {
        return;
    }

    let Some(text) = msg.text() else {
        return;
    };
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let Some(user_id) = message_user_id(&msg) else {
        return;
    };

    let command = match Command::parse(text, &state.bot_username) {
        Ok(command) => command,
        Err(ParseError::UnknownCommand(name)) if text.starts_with('/') => {
            send_error(
                &bot,
                msg.chat.id,
                format!("Unknown command /{name}. Try /help."),
            )
            .await;
            return;
        }
        Err(ParseError::WrongBotName(_)) if text.starts_with('/') => return,
        Err(_) => {
            if looks_like_magnet(text) {
                if !state.is_authorized(user_id) {
                    send_unauthorized(&bot, &msg, &state, user_id).await;
                    return;
                }
                add_text(&bot, &msg, text, &state).await;
            }
            return;
        }
    };

    match command {
        Command::Id => {
            send_id(&bot, &msg, &state, user_id).await;
            return;
        }
        Command::Start if !state.is_authorized(user_id) => {
            send_unauthorized(&bot, &msg, &state, user_id).await;
            return;
        }
        _ => {}
    }

    if !state.is_authorized(user_id) {
        send_unauthorized(&bot, &msg, &state, user_id).await;
        return;
    }

    match command {
        Command::Start | Command::Help => send_help(&bot, &msg, &state).await,
        Command::Add(rest) => {
            let rest = rest.trim();
            if let Some(document) = msg.reply_to_message().and_then(Message::document) {
                add_document(&bot, &msg, document, rest, &state).await;
            } else {
                add_text(&bot, &msg, rest, &state).await;
            }
        }
        Command::List(rest) => {
            let rest = rest.trim();
            let page = if rest.is_empty() {
                1
            } else {
                match rest.parse::<usize>() {
                    Ok(page) if page > 0 => page,
                    _ => {
                        send_error(&bot, msg.chat.id, "Usage: /list [page]").await;
                        return;
                    }
                }
            };
            show_list(&bot, msg.chat.id, None, page, &state).await;
        }
        Command::Status(rest) => match parse_id(rest.trim()) {
            Some(id) => show_status(&bot, msg.chat.id, None, id, &state).await,
            None => send_error(&bot, msg.chat.id, "Usage: /status <id>").await,
        },
        Command::Pause(rest) => control(&bot, &msg, &state, rest.trim(), false).await,
        Command::Resume(rest) => control(&bot, &msg, &state, rest.trim(), true).await,
        Command::Remove(rest) => match parse_id(rest.trim()) {
            Some(id) => remove_confirm(&bot, msg.chat.id, id, &state).await,
            None => send_error(&bot, msg.chat.id, "Usage: /remove <id>").await,
        },
        Command::Stats => show_stats(&bot, msg.chat.id, &state).await,
        Command::Id => unreachable!("handled before authorization"),
    }
}

pub async fn handle_document(bot: Bot, msg: Message, document: Document, state: Arc<AppState>) {
    if !msg.chat.is_private() {
        return;
    }
    let Some(user_id) = message_user_id(&msg) else {
        return;
    };
    if !state.is_authorized(user_id) {
        send_unauthorized(&bot, &msg, &state, user_id).await;
        return;
    }

    let caption = msg.caption().unwrap_or("").trim();
    let options_text = if caption.is_empty() {
        String::new()
    } else if caption.starts_with('/') {
        match Command::parse(caption, &state.bot_username) {
            Ok(Command::Add(rest)) => rest.trim().to_owned(),
            _ => {
                send_error(
                    &bot,
                    msg.chat.id,
                    "Documents can only be added. Use /add in the caption if you need options.",
                )
                .await;
                return;
            }
        }
    } else if caption.starts_with("--") {
        caption.to_owned()
    } else {
        send_error(
            &bot,
            msg.chat.id,
            "Use the caption /add --dir Folder --label Name to add this file.",
        )
        .await;
        return;
    };

    add_document(&bot, &msg, &document, &options_text, &state).await;
}

pub async fn handle_callback(bot: Bot, query: CallbackQuery, state: Arc<AppState>) {
    let Some((chat_id, message_id, is_private)) = callback_location(&query) else {
        answer(&bot, &query, "This action is no longer available.").await;
        return;
    };

    if !is_private || !state.is_authorized(query.from.id.0 as i64) {
        answer(&bot, &query, "Not authorized.").await;
        return;
    }

    let data = query.data.as_deref().unwrap_or_default();
    let mut parts = data.splitn(3, ':');
    let action = parts.next().unwrap_or_default();

    match action {
        "lp" => {
            let page = parts
                .next()
                .and_then(|value| value.parse().ok())
                .unwrap_or(1);
            show_list(&bot, chat_id, Some(message_id), page, &state).await;
            answer(&bot, &query, "").await;
        }
        "sr" => {
            let Some(id) = parts.next().and_then(parse_id) else {
                answer(&bot, &query, "Invalid torrent ID.").await;
                return;
            };
            show_status(&bot, chat_id, Some(message_id), id, &state).await;
            answer(&bot, &query, "").await;
        }
        "sp" => {
            let Some(id) = parts.next().and_then(parse_id) else {
                answer(&bot, &query, "Invalid torrent ID.").await;
                return;
            };
            toggle_torrent(&bot, &query, chat_id, message_id, id, &state).await;
        }
        "srm" => {
            let Some(id) = parts.next().and_then(parse_id) else {
                answer(&bot, &query, "Invalid torrent ID.").await;
                return;
            };
            match state.trans.torrent(id).await {
                Ok(Some(torrent)) => {
                    send_remove_confirmation(&bot, chat_id, &torrent).await;
                    answer(&bot, &query, "").await;
                }
                Ok(None) => answer(&bot, &query, "Torrent not found.").await,
                Err(error) => answer(&bot, &query, &clip_toast(&error.user_message())).await,
            }
        }
        "rm" => {
            let Some(id) = parts.next().and_then(parse_id) else {
                answer(&bot, &query, "Invalid torrent ID.").await;
                return;
            };
            let delete_data = parts.next().is_some_and(|value| value == "1");
            remove_torrent(&bot, &query, chat_id, message_id, id, delete_data, &state).await;
        }
        "rmc" => {
            edit_html(&bot, chat_id, message_id, "Cancelled.".to_owned(), None).await;
            answer(&bot, &query, "Cancelled").await;
        }
        _ => answer(&bot, &query, "Unknown action.").await,
    }
}

pub fn parse_id(raw: &str) -> Option<i64> {
    raw.trim()
        .trim_start_matches('#')
        .parse::<i64>()
        .ok()
        .filter(|id| *id >= 0)
}

async fn add_text(bot: &Bot, msg: &Message, args: &str, state: &AppState) {
    let options = match parse_add_options(args) {
        Ok(options) => options,
        Err(error) => {
            send_error(bot, msg.chat.id, error).await;
            return;
        }
    };

    let Some(magnet_text) = options.magnet.clone() else {
        send_error(
            bot,
            msg.chat.id,
            "Send a magnet link, or reply to a .torrent file with /add.",
        )
        .await;
        return;
    };

    let magnet = match parse_magnet(&magnet_text) {
        Ok(magnet) => magnet,
        Err(error) => {
            send_error(bot, msg.chat.id, error.to_string()).await;
            return;
        }
    };

    info!(
        info_hash = %magnet.info_hash,
        folder = ?options.folder,
        "adding magnet"
    );
    finish_add(
        bot,
        msg.chat.id,
        state,
        AddSource::Magnet(magnet.uri),
        &options,
    )
    .await;
}

async fn add_document(bot: &Bot, msg: &Message, document: &Document, args: &str, state: &AppState) {
    let options = match parse_add_options(args) {
        Ok(options) => options,
        Err(error) => {
            send_error(bot, msg.chat.id, error).await;
            return;
        }
    };

    if options.magnet.is_some() {
        send_error(
            bot,
            msg.chat.id,
            "Send either a magnet link or a .torrent file, not both.",
        )
        .await;
        return;
    }

    let max_bytes = state
        .config
        .bot
        .max_torrent_file_mb
        .saturating_mul(1024 * 1024);
    if u64::from(document.file.size) > max_bytes {
        send_error(
            bot,
            msg.chat.id,
            format!(
                "That .torrent file is too large (max {} MB).",
                state.config.bot.max_torrent_file_mb
            ),
        )
        .await;
        return;
    }

    let file_name = document.file_name.as_deref().unwrap_or_default();
    let mime = document
        .mime_type
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_default();
    if !file_name.to_ascii_lowercase().ends_with(".torrent") && !mime.contains("bittorrent") {
        send_error(bot, msg.chat.id, "Please send a .torrent file.").await;
        return;
    }

    let bytes = match download_torrent_file(bot, document).await {
        Ok(bytes) => bytes,
        Err(error) => {
            send_error(bot, msg.chat.id, error).await;
            return;
        }
    };

    if bytes.is_empty() || bytes.first() != Some(&b'd') {
        send_error(
            bot,
            msg.chat.id,
            "That file does not look like a valid .torrent file.",
        )
        .await;
        return;
    }
    if bytes.len() as u64 > max_bytes {
        send_error(
            bot,
            msg.chat.id,
            format!(
                "That .torrent file is too large (max {} MB).",
                state.config.bot.max_torrent_file_mb
            ),
        )
        .await;
        return;
    }

    info!(
        bytes = bytes.len(),
        folder = ?options.folder,
        "adding torrent file"
    );
    finish_add(
        bot,
        msg.chat.id,
        state,
        AddSource::TorrentFile(bytes),
        &options,
    )
    .await;
}

async fn finish_add(
    bot: &Bot,
    chat_id: ChatId,
    state: &AppState,
    source: AddSource,
    options: &AddOptions,
) {
    let download_dir = match resolve_folder(state, options.folder.as_deref()) {
        Ok(folder) => folder,
        Err(error) => {
            send_error(bot, chat_id, error).await;
            return;
        }
    };

    let labels = match labels_for_add(state, options) {
        Ok(labels) => labels,
        Err(error) => {
            send_error(bot, chat_id, error).await;
            return;
        }
    };

    let paused = options.paused || state.config.transmission.paused_on_add;
    let params = AddParams {
        source,
        download_dir: download_dir.clone(),
        paused,
        labels,
    };

    match state.trans.add(params).await {
        Ok(AddOutcome::Added(torrent)) => {
            info!(
                torrent_id = torrent.id,
                name = %torrent.name,
                folder = ?download_dir,
                paused,
                "torrent added"
            );
            let folder = folder_label(state, download_dir.as_deref());
            let mut text = format!(
                "✅ <b>Added</b>\n\n<b>{}</b>\n<code>#{}</code>\n<b>Folder</b> <code>{}</code>",
                render::escape_html(&render::truncate(&torrent.name, 200)),
                torrent.id,
                render::escape_html(&folder),
            );
            if paused {
                text.push_str("\n<b>State</b> paused");
            }
            send_html(bot, chat_id, text, Some(add_keyboard(torrent.id))).await;
        }
        Ok(AddOutcome::Duplicate(torrent)) => {
            let text = format!(
                "ℹ️ <b>Already added</b>\n\n<b>{}</b>\n<code>#{}</code>\n\n\
                 It is already in Transmission. Use /status {} to inspect it.",
                render::escape_html(&render::truncate(&torrent.name, 200)),
                torrent.id,
                torrent.id,
            );
            send_html(bot, chat_id, text, Some(add_keyboard(torrent.id))).await;
        }
        Err(error) => {
            warn!(%error, "could not add torrent");
            send_error(bot, chat_id, error.user_message()).await;
        }
    }
}

fn resolve_folder(
    state: &AppState,
    folder: Option<&str>,
) -> Result<Option<std::path::PathBuf>, String> {
    match folder {
        None => Ok(None),
        Some(name) => {
            let Some(base) = &state.base else {
                return Err(
                    "Folder overrides are disabled. Set paths.download_base in config.toml, or \
                     make sure Transmission reports a usable download-dir."
                        .to_owned(),
                );
            };
            resolve_subdir(base, name)
                .map(Some)
                .map_err(|error| error.to_string())
        }
    }
}

fn labels_for_add(state: &AppState, options: &AddOptions) -> Result<Vec<String>, String> {
    let mut labels = state.config.transmission.labels.clone();
    for label in &options.labels {
        if !labels.contains(label) {
            labels.push(label.clone());
        }
    }
    if labels.len() > 10 {
        return Err("too many labels (maximum 10)".to_owned());
    }
    Ok(labels)
}

fn folder_label(state: &AppState, download_dir: Option<&std::path::Path>) -> String {
    if let Some(download_dir) = download_dir {
        return download_dir.to_string_lossy().into_owned();
    }
    match state.session.download_dir.as_deref() {
        Some(default) => format!("{default} (Transmission default)"),
        None => "Transmission default".to_owned(),
    }
}

async fn show_list(
    bot: &Bot,
    chat_id: ChatId,
    edit: Option<MessageId>,
    page: usize,
    state: &AppState,
) {
    let mut torrents = match state.trans.torrents(None).await {
        Ok(torrents) => torrents,
        Err(error) => {
            warn!(%error, "could not list torrents");
            let text = format!("❌ {}", render::escape_html(&error.user_message()));
            match edit {
                Some(message_id) => edit_html(bot, chat_id, message_id, text, None).await,
                None => send_html(bot, chat_id, text, None).await,
            }
            return;
        }
    };
    torrents.sort_by_key(|torrent| torrent.id);

    let rendered = render::render_list(&torrents, page, state.config.bot.list_page_size);
    let keyboard = if rendered.total == 0 {
        None
    } else {
        Some(list_keyboard(rendered.page, rendered.total_pages))
    };

    match edit {
        Some(message_id) => {
            edit_html(bot, chat_id, message_id, rendered.text, keyboard).await;
        }
        None => send_html(bot, chat_id, rendered.text, keyboard).await,
    }
}

fn list_keyboard(page: usize, total_pages: usize) -> InlineKeyboardMarkup {
    let mut row = Vec::new();
    if page > 1 {
        row.push(InlineKeyboardButton::callback(
            "◀ Prev",
            format!("lp:{}", page - 1),
        ));
    }
    row.push(InlineKeyboardButton::callback(
        "⟳ Refresh",
        format!("lp:{page}"),
    ));
    if page < total_pages {
        row.push(InlineKeyboardButton::callback(
            "Next ▶",
            format!("lp:{}", page + 1),
        ));
    }
    InlineKeyboardMarkup::new(vec![row])
}

async fn show_status(
    bot: &Bot,
    chat_id: ChatId,
    edit: Option<MessageId>,
    id: i64,
    state: &AppState,
) {
    let torrent = match state.trans.torrent(id).await {
        Ok(Some(torrent)) => torrent,
        Ok(None) => {
            let text = format!("❌ No torrent with ID <code>{id}</code>.");
            match edit {
                Some(message_id) => edit_html(bot, chat_id, message_id, text, None).await,
                None => send_html(bot, chat_id, text, None).await,
            }
            return;
        }
        Err(error) => {
            warn!(%error, torrent_id = id, "could not fetch torrent");
            let text = format!("❌ {}", render::escape_html(&error.user_message()));
            match edit {
                Some(message_id) => edit_html(bot, chat_id, message_id, text, None).await,
                None => send_html(bot, chat_id, text, None).await,
            }
            return;
        }
    };

    let text = render::render_status(&torrent);
    let keyboard = status_keyboard(&torrent);
    match edit {
        Some(message_id) => edit_html(bot, chat_id, message_id, text, Some(keyboard)).await,
        None => send_html(bot, chat_id, text, Some(keyboard)).await,
    }
}

fn status_keyboard(torrent: &Torrent) -> InlineKeyboardMarkup {
    let toggle = if torrent.status().is_stopped() {
        ("▶ Resume", format!("sp:{}", torrent.id))
    } else {
        ("⏸ Pause", format!("sp:{}", torrent.id))
    };

    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback(toggle.0, toggle.1),
            InlineKeyboardButton::callback("⟳ Refresh", format!("sr:{}", torrent.id)),
        ],
        vec![
            InlineKeyboardButton::callback("🗑 Remove", format!("srm:{}", torrent.id)),
            InlineKeyboardButton::callback("📋 List", "lp:1".to_owned()),
        ],
    ])
}

fn add_keyboard(id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("📊 Status", format!("sr:{id}")),
        InlineKeyboardButton::callback("📋 List", "lp:1".to_owned()),
    ]])
}

async fn control(bot: &Bot, msg: &Message, state: &AppState, rest: &str, start: bool) {
    let rest = rest.trim();
    if rest.eq_ignore_ascii_case("all") {
        let result = if start {
            state.trans.start(None).await
        } else {
            state.trans.stop(None).await
        };
        match result {
            Ok(()) => {
                let prefix = if start { "▶ Resumed" } else { "⏸ Paused" };
                send_html(bot, msg.chat.id, format!("{prefix} all torrents."), None).await;
            }
            Err(error) => send_error(bot, msg.chat.id, error.user_message()).await,
        }
        return;
    }

    let Some(id) = parse_id(rest) else {
        send_error(
            bot,
            msg.chat.id,
            format!(
                "Usage: /{} <id|all>",
                if start { "resume" } else { "pause" }
            ),
        )
        .await;
        return;
    };

    let torrent = match state.trans.torrent(id).await {
        Ok(Some(torrent)) => torrent,
        Ok(None) => {
            send_error(bot, msg.chat.id, format!("No torrent with ID {id}.")).await;
            return;
        }
        Err(error) => {
            send_error(bot, msg.chat.id, error.user_message()).await;
            return;
        }
    };

    let result = if start {
        state.trans.start(Some(vec![id])).await
    } else {
        state.trans.stop(Some(vec![id])).await
    };

    match result {
        Ok(()) => {
            info!(torrent_id = id, start, "torrent state changed");
            send_html(
                bot,
                msg.chat.id,
                format!(
                    "{} <b>{}</b>",
                    if start { "▶ Resumed" } else { "⏸ Paused" },
                    render::escape_html(&render::truncate(&torrent.name, 200))
                ),
                None,
            )
            .await;
        }
        Err(error) => send_error(bot, msg.chat.id, error.user_message()).await,
    }
}

async fn show_stats(bot: &Bot, chat_id: ChatId, state: &AppState) {
    let session = match state.trans.session_get().await {
        Ok(session) => session,
        Err(error) => {
            send_error(bot, chat_id, error.user_message()).await;
            return;
        }
    };
    let stats = match state.trans.session_stats().await {
        Ok(stats) => stats,
        Err(error) => {
            send_error(bot, chat_id, error.user_message()).await;
            return;
        }
    };

    let protocol = state.trans.protocol().await;
    let base = state.base_display();
    let text = render::render_stats(&session, &stats, protocol, base.as_deref());
    send_html(bot, chat_id, text, None).await;
}

async fn remove_confirm(bot: &Bot, chat_id: ChatId, id: i64, state: &AppState) {
    match state.trans.torrent(id).await {
        Ok(Some(torrent)) => send_remove_confirmation(bot, chat_id, &torrent).await,
        Ok(None) => send_error(bot, chat_id, format!("No torrent with ID {id}.")).await,
        Err(error) => send_error(bot, chat_id, error.user_message()).await,
    }
}

async fn send_remove_confirmation(bot: &Bot, chat_id: ChatId, torrent: &Torrent) {
    let size = render::format_bytes(torrent.size_when_done.max(torrent.total_size));
    let text = format!(
        "⚠️ <b>Remove torrent?</b>\n\n<b>{}</b>\n<code>#{}</code> · {}\n\n\
         <b>Remove + files</b> deletes the downloaded data and cannot be undone.",
        render::escape_html(&render::truncate(&torrent.name, 200)),
        torrent.id,
        size
    );

    let keyboard = InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("Remove torrent", format!("rm:{}:0", torrent.id)),
            InlineKeyboardButton::callback("Remove + files", format!("rm:{}:1", torrent.id)),
        ],
        vec![InlineKeyboardButton::callback(
            "Cancel",
            format!("rmc:{}", torrent.id),
        )],
    ]);

    send_html(bot, chat_id, text, Some(keyboard)).await;
}

async fn toggle_torrent(
    bot: &Bot,
    query: &CallbackQuery,
    chat_id: ChatId,
    message_id: MessageId,
    id: i64,
    state: &AppState,
) {
    let torrent = match state.trans.torrent(id).await {
        Ok(Some(torrent)) => torrent,
        Ok(None) => {
            answer(bot, query, "Torrent not found.").await;
            return;
        }
        Err(error) => {
            answer(bot, query, &clip_toast(&error.user_message())).await;
            return;
        }
    };

    let start = torrent.status().is_stopped();
    let result = if start {
        state.trans.start(Some(vec![id])).await
    } else {
        state.trans.stop(Some(vec![id])).await
    };

    match result {
        Ok(()) => {
            info!(torrent_id = id, start, "torrent toggled from button");
            answer(bot, query, if start { "Resumed" } else { "Paused" }).await;
            show_status(bot, chat_id, Some(message_id), id, state).await;
        }
        Err(error) => {
            answer(bot, query, &clip_toast(&error.user_message())).await;
        }
    }
}

async fn remove_torrent(
    bot: &Bot,
    query: &CallbackQuery,
    chat_id: ChatId,
    message_id: MessageId,
    id: i64,
    delete_data: bool,
    state: &AppState,
) {
    let name = match state.trans.torrent(id).await {
        Ok(Some(torrent)) => torrent.name,
        Ok(None) => {
            answer(bot, query, "Torrent not found.").await;
            return;
        }
        Err(error) => {
            answer(bot, query, &clip_toast(&error.user_message())).await;
            return;
        }
    };

    match state.trans.remove(vec![id], delete_data).await {
        Ok(()) => {
            info!(torrent_id = id, delete_data, "torrent removed");
            answer(bot, query, "Removed").await;
            let text = format!(
                "✅ <b>Removed</b>\n\n<b>{}</b>\n<code>#{}</code>{}\n\nUse /list to see the remaining torrents.",
                render::escape_html(&render::truncate(&name, 200)),
                id,
                if delete_data {
                    "\nDownloaded files were deleted."
                } else {
                    "\nDownloaded files were kept."
                }
            );
            edit_html(bot, chat_id, message_id, text, None).await;
        }
        Err(error) => {
            warn!(%error, torrent_id = id, "could not remove torrent");
            answer(bot, query, &clip_toast(&error.user_message())).await;
        }
    }
}

async fn send_help(bot: &Bot, msg: &Message, state: &AppState) {
    let default_dir = state.session.download_dir.clone();
    let base = state.base_display();
    let text = render::render_help(default_dir.as_deref(), base.as_deref());
    send_html(bot, msg.chat.id, text, None).await;
}

async fn send_id(bot: &Bot, msg: &Message, state: &AppState, user_id: i64) {
    let authorized = state.is_authorized(user_id);
    let mut text = format!(
        "<b>Your Telegram user ID</b>\n<code>{user_id}</code>\n\n\
         <b>Chat ID</b>\n<code>{}</code>\n\n\
         <b>Authorized</b> {}",
        msg.chat.id.0,
        if authorized { "yes" } else { "no" }
    );
    if !authorized {
        text.push_str(
            "\n\nAdd the user ID to <code>telegram.allowed_user_ids</code> in config.toml and \
             restart the bot.",
        );
    }
    send_html(bot, msg.chat.id, text, None).await;
}

async fn send_unauthorized(bot: &Bot, msg: &Message, _state: &AppState, user_id: i64) {
    let text = format!(
        "⛔ <b>Not authorized</b>\n\nYour Telegram user ID is <code>{user_id}</code>.\n\n\
         Add it to <code>telegram.allowed_user_ids</code> in config.toml and restart the bot."
    );
    send_html(bot, msg.chat.id, text, None).await;
}

fn message_user_id(msg: &Message) -> Option<i64> {
    msg.from.as_ref().map(|user| user.id.0 as i64)
}

fn callback_location(query: &CallbackQuery) -> Option<(ChatId, MessageId, bool)> {
    let message = query.message.as_ref()?;
    Some((message.chat().id, message.id(), message.chat().is_private()))
}

async fn send_html(
    bot: &Bot,
    chat_id: ChatId,
    text: String,
    keyboard: Option<InlineKeyboardMarkup>,
) {
    let mut request = bot.send_message(chat_id, text).parse_mode(ParseMode::Html);
    if let Some(keyboard) = keyboard {
        request = request.reply_markup(keyboard);
    }
    if let Err(error) = request.await {
        warn!(%error, "could not send Telegram message");
    }
}

async fn send_error(bot: &Bot, chat_id: ChatId, message: impl Into<String>) {
    let text = format!("❌ {}", render::escape_html(&message.into()));
    send_html(bot, chat_id, text, None).await;
}

async fn edit_html(
    bot: &Bot,
    chat_id: ChatId,
    message_id: MessageId,
    text: String,
    keyboard: Option<InlineKeyboardMarkup>,
) {
    let mut request = bot
        .edit_message_text(chat_id, message_id, text)
        .parse_mode(ParseMode::Html);
    if let Some(keyboard) = keyboard {
        request = request.reply_markup(keyboard);
    }
    if let Err(error) = request.await {
        debug!(%error, "could not edit Telegram message");
    }
}

async fn answer(bot: &Bot, query: &CallbackQuery, text: &str) {
    let request = bot.answer_callback_query(query.id.clone());
    let request = if text.is_empty() {
        request
    } else {
        request.text(clip_toast(text))
    };
    let _ = request.await;
}

fn clip_toast(text: &str) -> String {
    render::truncate(text, 180)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_registered_commands() {
        let commands = commands();
        assert_eq!(commands.len(), 10);
        assert_eq!(commands[0].command, "start");
        assert_eq!(commands[0].description, "Start the bot");
        assert_eq!(commands[2].command, "add");
        assert!(
            commands
                .iter()
                .all(|command| !command.description.is_empty())
        );
    }

    #[test]
    fn parses_commands_with_bot_name() {
        assert_eq!(
            Command::parse("/add@my_bot magnet:?xt=urn:btih:abc", "my_bot").unwrap(),
            Command::Add("magnet:?xt=urn:btih:abc".to_owned())
        );
        assert_eq!(
            Command::parse("/list 2", "my_bot").unwrap(),
            Command::List("2".to_owned())
        );
        assert!(matches!(
            Command::parse("/add@other_bot magnet:?xt=urn:btih:abc", "my_bot"),
            Err(ParseError::WrongBotName(_))
        ));
        assert!(matches!(
            Command::parse("not a command", "my_bot"),
            Err(ParseError::UnknownCommand(_))
        ));
    }

    #[test]
    fn parses_ids() {
        assert_eq!(parse_id("12"), Some(12));
        assert_eq!(parse_id("#12"), Some(12));
        assert_eq!(parse_id(" 0 "), Some(0));
        assert_eq!(parse_id("-1"), None);
        assert_eq!(parse_id("abc"), None);
    }
}
