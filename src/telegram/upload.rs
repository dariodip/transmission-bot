use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use teloxide::net::Download;
use teloxide::prelude::*;
use teloxide::types::Document;
use tokio::io::AsyncWrite;

pub struct VecWriter(pub Vec<u8>);

impl AsyncWrite for VecWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.0.extend_from_slice(buffer);
        Poll::Ready(Ok(buffer.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

pub async fn download_torrent_file(bot: &Bot, document: &Document) -> Result<Vec<u8>, String> {
    let file = bot
        .get_file(document.file.id.clone())
        .await
        .map_err(|error| format!("Telegram could not provide the file: {error}"))?;

    let mut writer = VecWriter(Vec::new());
    bot.download_file(&file.path, &mut writer)
        .await
        .map_err(|error| format!("could not download the file from Telegram: {error}"))?;

    Ok(writer.0)
}
