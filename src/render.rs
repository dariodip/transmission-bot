use chrono::{DateTime, Utc};

use crate::transmission::{SessionInfo, SessionStats, Torrent};

pub fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

pub fn truncate(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_owned();
    }
    let mut truncated: String = value.chars().take(max_chars.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

pub fn format_bytes(bytes: i64) -> String {
    if bytes < 0 {
        return "—".to_owned();
    }
    if bytes < 1024 {
        return format!("{bytes} B");
    }

    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }

    let precision = if value >= 100.0 {
        0
    } else if value >= 10.0 {
        1
    } else {
        2
    };
    format!("{value:.precision$} {}", UNITS[unit])
}

pub fn format_speed(bytes_per_second: i64) -> String {
    format!("{}/s", format_bytes(bytes_per_second))
}

pub fn format_eta(seconds: i64) -> String {
    if seconds <= 0 {
        return "—".to_owned();
    }
    format_duration(seconds)
}

pub fn format_duration(seconds: i64) -> String {
    if seconds < 0 {
        return "—".to_owned();
    }
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    let secs = seconds % 60;

    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

pub fn format_ratio(ratio: f64) -> String {
    if ratio.is_finite() {
        format!("{ratio:.2}")
    } else {
        "—".to_owned()
    }
}

pub fn format_timestamp(seconds: i64) -> String {
    DateTime::<Utc>::from_timestamp(seconds, 0)
        .map(|date| date.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "—".to_owned())
}

pub fn progress_bar(percent: f64, width: usize) -> String {
    let percent = percent.clamp(0.0, 100.0);
    let filled = ((percent / 100.0) * width as f64).round() as usize;
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

pub struct ListPage {
    pub text: String,
    pub page: usize,
    pub total_pages: usize,
    pub total: usize,
}

pub fn render_list(torrents: &[Torrent], page: usize, page_size: usize) -> ListPage {
    let total = torrents.len();
    let total_pages = total.div_ceil(page_size).max(1);
    let page = page.clamp(1, total_pages);
    let start = (page - 1) * page_size;
    let end = (start + page_size).min(total);
    let slice = if start < end {
        &torrents[start..end]
    } else {
        &[]
    };

    let mut text = String::new();
    if total == 0 {
        text.push_str("<b>Torrents</b>\n\nNo torrents yet. Send a magnet link or a .torrent file.");
    } else {
        text.push_str(&format!("<b>Torrents</b> — {total} total\n\n"));
        for torrent in slice {
            let status = torrent.status();
            let name = escape_html(&truncate(&torrent.name, 60));
            text.push_str(&format!(
                "{} <code>#{}</code> <b>{}</b>\n   {:.1}%",
                status.emoji(),
                torrent.id,
                name,
                torrent.percent_done * 100.0
            ));

            if torrent.is_stalled {
                text.push_str(" · stalled");
            } else {
                text.push_str(" · ");
                text.push_str(status.label());
            }

            if torrent.rate_download > 0 {
                text.push_str(&format!(" · ↓ {}", format_speed(torrent.rate_download)));
            }
            if torrent.rate_upload > 0 {
                text.push_str(&format!(" · ↑ {}", format_speed(torrent.rate_upload)));
            }
            if !torrent.is_complete() && torrent.eta > 0 {
                text.push_str(&format!(" · ETA {}", format_eta(torrent.eta)));
            }
            text.push_str("\n\n");
        }
        if total_pages > 1 {
            text.push_str(&format!("Page {page}/{total_pages}"));
        }
    }

    ListPage {
        text,
        page,
        total_pages,
        total,
    }
}

pub fn render_status(torrent: &Torrent) -> String {
    let status = torrent.status();
    let mut text = format!(
        "<b>{}</b>\n<code>#{}</code> · {} {}\n\n",
        escape_html(&truncate(&torrent.name, 200)),
        torrent.id,
        status.emoji(),
        status.label()
    );

    if torrent.is_stalled {
        text.push_str("⚠️ <i>Torrent is stalled</i>\n\n");
    }

    let size_line = if torrent.is_complete() {
        format_bytes(torrent.size_when_done.max(torrent.total_size))
    } else {
        format!(
            "{} ({} left)",
            format_bytes(torrent.size_when_done.max(torrent.total_size)),
            format_bytes(torrent.left_until_done)
        )
    };

    let eta = if torrent.is_complete() {
        "—".to_owned()
    } else {
        format_eta(torrent.eta)
    };

    let peers = format!(
        "{} ({} in, {} out)",
        torrent.peers_connected, torrent.peers_sending_to_us, torrent.peers_getting_from_us
    );

    text.push_str("<pre>");
    text.push_str(&format!(
        "Progress  {}  {:.1}%\n",
        progress_bar(torrent.percent_done * 100.0, 10),
        torrent.percent_done * 100.0
    ));
    text.push_str(&format!("Size      {size_line}\n"));
    text.push_str(&format!(
        "Download  {}\n",
        format_bytes(torrent.downloaded_ever)
    ));
    text.push_str(&format!(
        "Speed     ↓ {}  ↑ {}\n",
        format_speed(torrent.rate_download),
        format_speed(torrent.rate_upload)
    ));
    text.push_str(&format!("ETA       {eta}\n"));
    text.push_str(&format!(
        "Ratio     {} ({} uploaded)\n",
        format_ratio(torrent.upload_ratio),
        format_bytes(torrent.uploaded_ever)
    ));
    text.push_str(&format!("Peers     {peers}\n"));
    text.push_str(&format!(
        "Added     {}\n",
        format_timestamp(torrent.added_date)
    ));
    if matches!(status, crate::transmission::TorrentStatus::Checking) {
        text.push_str(&format!(
            "Verify    {:.1}%\n",
            torrent.recheck_progress * 100.0
        ));
    }
    if torrent.seconds_seeding > 0 {
        text.push_str(&format!(
            "Seeding   {}\n",
            format_duration(torrent.seconds_seeding)
        ));
    }
    text.push_str("</pre>\n");

    text.push_str(&format!(
        "\n<b>Location</b> <code>{}</code>",
        escape_html(&torrent.download_dir)
    ));

    if !torrent.labels.is_empty() {
        text.push_str(&format!(
            "\n<b>Labels</b> {}",
            escape_html(&torrent.labels.join(", "))
        ));
    }

    if let Some(hash) = &torrent.hash_string {
        text.push_str(&format!("\n<b>Hash</b> <code>{}</code>", escape_html(hash)));
    }

    if torrent.error != 0 && !torrent.error_string.is_empty() {
        text.push_str(&format!(
            "\n\n⚠️ <b>Error</b> {}",
            escape_html(&torrent.error_string)
        ));
    }

    text
}

pub fn render_stats(
    session: &SessionInfo,
    stats: &SessionStats,
    protocol: &str,
    base: Option<&str>,
) -> String {
    let version = session.version.as_deref().unwrap_or("unknown");
    let rpc = session
        .rpc_version_semver
        .as_deref()
        .map(str::to_owned)
        .or_else(|| session.rpc_version.map(|version| version.to_string()))
        .unwrap_or_else(|| "unknown".to_owned());
    let download_dir = session.download_dir.as_deref().unwrap_or("unknown");
    let free_space = session
        .download_dir_free_space
        .map(format_bytes)
        .unwrap_or_else(|| "unknown".to_owned());

    let mut text = String::from("<b>Transmission</b>\n<pre>");
    text.push_str(&format!("Version   {version} (RPC {rpc})\n"));
    text.push_str(&format!("Protocol  {protocol}\n"));
    text.push_str(&format!("Folder    {}\n", escape_html(download_dir)));
    text.push_str(&format!("Free      {free_space}\n"));
    text.push_str(&format!(
        "Torrents  {} total · {} active · {} paused\n",
        stats.torrent_count, stats.active_torrent_count, stats.paused_torrent_count
    ));
    text.push_str(&format!(
        "Session   ↓ {}  ↑ {}",
        format_speed(stats.download_speed),
        format_speed(stats.upload_speed)
    ));
    text.push_str("</pre>");

    if let Some(base) = base {
        text.push_str(&format!(
            "\n<b>Folder override base</b> <code>{}</code>",
            escape_html(base)
        ));
    } else {
        text.push_str(
            "\n<i>Folder overrides are disabled: no valid download base is available.</i>",
        );
    }

    text
}

pub fn render_help(default_dir: Option<&str>, base: Option<&str>) -> String {
    let mut text = String::from(
        "<b>Transmission bot</b>\n\n\
         Send a magnet link, or a .torrent file, to add a torrent.\n\n\
         <b>Commands</b>\n\
         /add &lt;magnet&gt; [--dir Folder] [--label Name] [--paused]\n\
         /list [page]\n\
         /status &lt;id&gt;\n\
         /pause &lt;id|all&gt;\n\
         /resume &lt;id|all&gt;\n\
         /remove &lt;id&gt;\n\
         /stats\n\
         /id\n\
         /help\n\n",
    );

    if let Some(default_dir) = default_dir {
        text.push_str(&format!(
            "<b>Default download folder</b> <code>{}</code>\n",
            escape_html(default_dir)
        ));
    }

    match base {
        Some(base) => text.push_str(&format!(
            "<b>Folder overrides</b> <code>--dir Name</code> creates a folder directly under \
             <code>{}</code>. Paths and <code>..</code> are rejected.",
            escape_html(base)
        )),
        None => text.push_str(
            "<i>Folder overrides are disabled: no valid download base is configured.</i>",
        ),
    }

    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html() {
        assert_eq!(
            escape_html("<b>&\"hi\"</b>"),
            "&lt;b&gt;&amp;&quot;hi&quot;&lt;/b&gt;"
        );
    }

    #[test]
    fn formats_bytes_and_speeds() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.00 KB");
        assert_eq!(format_bytes(10 * 1024 * 1024), "10.0 MB");
        assert_eq!(format_speed(1536), "1.50 KB/s");
    }

    #[test]
    fn formats_eta() {
        assert_eq!(format_eta(-1), "—");
        assert_eq!(format_eta(0), "—");
        assert_eq!(format_eta(45), "45s");
        assert_eq!(format_eta(125), "2m 5s");
        assert_eq!(format_eta(3_725), "1h 2m");
        assert_eq!(format_eta(90_000), "1d 1h");
    }

    #[test]
    fn truncates_unicode_safely() {
        assert_eq!(truncate("Città", 10), "Città");
        assert_eq!(truncate("Città", 4), "Cit…");
    }

    #[test]
    fn clamps_progress_bar() {
        assert_eq!(progress_bar(0.0, 4), "░░░░");
        assert_eq!(progress_bar(100.0, 4), "████");
        assert_eq!(progress_bar(50.0, 4), "██░░");
    }
}
