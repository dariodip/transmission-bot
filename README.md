# transmission-bot

A small, private Telegram bot that adds magnet links and `.torrent` files to a
[Transmission](https://transmissionbt.com/) daemon, and lets you check on them
from your phone.

There is no database: Transmission is the source of truth. The bot talks to the
Transmission RPC endpoint directly, so anything you do in the Transmission UI is
visible to the bot and vice versa.

## Features

- Add torrents by sending a magnet link or uploading a `.torrent` file;
- List, inspect, pause, resume and remove torrents from inline keyboards o;
  commands;
- Per-add download folder with `--dir`, restricted to a single folder name belo;
  a safe base directory;
- Labels, either configured globally or per add with `--label`;
- Add torrents paused with `--paused` (or always, via config);
- Optional completion notifications;
- Single-user allowlist and private chats only;
- Works with both the modern Transmission JSON-RPC 2.0 API and the olde;
  `4.0`-style API; the protocol is detected automatically;
- Handles the Transmission `X-Transmission-Session-Id` handshake and Basic auth;
- Registers the commands to the bot with the `--set-commands` command.

## Requirements

- Rust 1.85 or newer (edition 2024) to build;
- A running Transmission daemon with RPC enabled;
- A Telegram bot token from [@BotFather](https://t.me/BotFather).

## Quick start

```sh
cp config.example.toml config.toml
cp .env.example .env
$EDITOR config.toml .env
cargo run -- check     # validate config and connectivity, then exit
cargo run -- set-commands # registers the commands to the telegram bot
cargo run              # start the bot
```

### Create the bot

1. Talk to [@BotFather](https://t.me/BotFather), run `/newbot`, and copy the
   token into `TELEGRAM_BOT_TOKEN` in `.env`;
2. Start the bot once (`cargo run`). It will run even with an empty allowlist;
3. Send `/id` to your bot. It replies with your numeric Telegram user ID;
4. Put that ID in `config.toml`:

   ```toml
   [telegram]
   allowed_user_ids = [123456789]
   ```

5. Restart the bot. Every command except `/id` now requires your account, and
   messages from other chats are ignored.

### Enable Transmission RPC

In Transmission, open *Preferences → Remote* and enable remote access. The RPC
URL is usually `http://127.0.0.1:9091/transmission/rpc`.

If you use RPC authentication, set the credentials in `.env`:

```sh
TRANSMISSION_USERNAME=bot
TRANSMISSION_PASSWORD=secret
```

Both values are optional. If Transmission has authentication disabled, leave
them empty, but, please, don't do it!

> The bot connects to the URL exactly as configured. If you restrict RPC access
> by IP (whitelist), make sure the bot's host is allowed. A common setup is to
> run the bot on the same machine as Transmission and use `127.0.0.1`

### Verify

```sh
cargo run -- check
```

This prints the Transmission version, RPC dialect, default download directory,
free space, the resolved download base, and whether notifications are enabled.
It exits non-zero on a configuration or connection error, which makes it handy
as a pre-start check in a service unit.

## Configuration

Non-secret settings live in `config.toml`. Secrets live in `.env` (or the
process environment). The config path defaults to `./config.toml`; override it
with `--config PATH` or the `CONFIG_PATH` environment variable. A `.env` file
next to the config file is loaded automatically.

### `config.toml`

| Key | Default | Meaning |
| --- | --- | --- |
| `telegram.allowed_user_ids` | `[]` | Numeric Telegram user IDs allowed to use the bot. Empty means only `/id` works. |
| `transmission.url` | `http://127.0.0.1:9091/transmission/rpc` | RPC endpoint. `/transmission/rpc` is appended when the path is empty. |
| `transmission.paused_on_add` | `false` | Add every torrent paused. |
| `transmission.labels` | `[]` | Labels applied to every added torrent (max 10, 32 chars each). |
| `transmission.danger_accept_invalid_certs` | `false` | Accept invalid HTTPS certificates. Only for self-signed certs. |
| `paths.download_base` | unset | Base directory for `--dir`. Must be absolute, exist, and not be a system directory. |
| `notifications.on_complete` | `true` | Send a message when a torrent finishes downloading. |
| `notifications.chat_id` | unset | Where to send notifications. Defaults to the first allowed user ID. |
| `notifications.poll_interval_secs` | `30` | How often to poll Transmission (5–3600). |
| `bot.list_page_size` | `10` | Torrents per `/list` page (1–10). |
| `bot.max_torrent_file_mb` | `10` | Maximum accepted `.torrent` upload size (1–100 MB). |

To find your Telegram user id, you can use bots such as `@getidsbot`.

### `.env`

```sh
TELEGRAM_BOT_TOKEN=123456:ABC...
TRANSMISSION_USERNAME=            # optional
TRANSMISSION_PASSWORD=            # optional, requires a username
```

`TRANSMISSION_PASSWORD` without `TRANSMISSION_USERNAME` is a configuration
error.

## Commands

| Command | Description |
| --- | --- |
| `/add <magnet> [options]` | Add a magnet link. Replying to a `.torrent` file with `/add` adds that file. |
| `/list [page]` | List torrents with status, progress, speed and ETA. |
| `/status <id>` | Detailed view of one torrent, with pause/resume/remove buttons. |
| `/pause <id\|all>` | Pause one torrent or all of them. |
| `/resume <id\|all>` | Resume one torrent or all of them. |
| `/remove <id>` | Remove a torrent, optionally deleting its data (confirmation required). |
| `/stats` | Transmission version, protocol, default folder, free space and counts. |
| `/id` | Show your Telegram user and chat ID, and whether you are authorized. |
| `/help` | Show help. |

Sending a bare magnet link (without `/add`) also adds it.

### Add options

```text
/add magnet:?xt=urn:btih:... --dir "Serie TV" --label tv --paused
```

- `--dir <Folder>` / `--dir=<Folder>`: download into a single folder below the
  configured base;
- `--label <Name>` / `--label=<Name>`: add a label. Repeatable;
- `--paused`: add this torrent paused;

Without `--dir`, the bot omits `download_dir` from the RPC request, so
Transmission uses its own default download directory. The bot never creates
folders itself; Transmission creates them when the torrent starts.

Torrent files can be uploaded directly, or sent as a reply to `/add` with an
optional caption such as `/add --dir Movies --paused`.

## How `--dir` stays safe

`--dir` accepts exactly one folder name, not a path:

- Letters, digits, spaces, `.`, `_` and `-` only; must start with a letter or
  digit and must not end with a space or dot; at most 64 characters;
- Absolute paths, separators, `..`, leading dots and leading dashes are
  rejected. `/usr/bin` and similar input cannot be expressed;
- The name is joined to the base directory, then existing paths are
  canonicalized. A symlink whose target escapes the base is rejected;
- The base itself must exist, be a directory, and must not be `/` or a core
  system directory (`/usr`, `/bin`, `/sbin`, `/etc`, `/boot`, `/dev`, `/proc`,
  `/sys`, `/lib*`, `/System`, `/Applications`, `/Library`).

The base comes from `paths.download_base` when set. Otherwise the bot uses the
`download-dir` reported by Transmission. An explicitly configured invalid base
is a fatal error at startup; an unusable inherited base merely disables
`--dir`, and the bot reports that in `/stats` and `/help`.

## Build and deploy

```sh
cargo build --release
./target/release/transmission-bot --config /path/to/config.toml
```

The release profile strips symbols and enables thin LTO. The resulting binary
has no runtime dependencies beyond libc, so it can be copied to another machine
with the same OS and architecture.

Cross-compiling is easiest with [`cross`](https://github.com/cross-rs/cross):

```sh
cargo install cross
cross build --release --target aarch64-unknown-linux-musl
```

### Running as a service

Any process supervisor works. Keep `config.toml` and `.env` readable only by
the service user, since they contain the bot token and RPC password.

Example systemd unit:

```ini
[Unit]
Description=Transmission Telegram bot
After=network-online.target transmission-daemon.service
Wants=network-online.target

[Service]
User=transmission-bot
WorkingDirectory=/opt/transmission-bot
ExecStartPre=/opt/transmission-bot/transmission-bot check
ExecStart=/opt/transmission-bot/transmission-bot
Restart=on-failure
RestartSec=5
Environment=RUST_LOG=info

[Install]
WantedBy=multi-user.target
```

On macOS, a `launchd` agent or a `tmux`/`screen` session works equally well;
the bot needs no elevated privileges.

## Logging

Logs go to stderr. Set `RUST_LOG` to change verbosity, for example:

```sh
RUST_LOG=debug cargo run
```

The default filter is `info,teloxide=warn,reqwest=warn,hyper=warn`.

## Troubleshooting

**`TELEGRAM_BOT_TOKEN is not set`** — copy `.env.example` to `.env` and fill it
in, or export the variable in the service environment. The `.env` file is looked
up next to `config.toml` and in the working directory.

**`Transmission rejected the RPC credentials`** — check
`TRANSMISSION_USERNAME` / `TRANSMISSION_PASSWORD`. The password alone is not
enough; a username is required.

**`Transmission refused the request (HTTP 403)`** — the RPC whitelist is
blocking the bot's address. Add it, or run the bot locally.

**`Transmission RPC endpoint was not found`** — `transmission.url` is wrong.
The bot appends `/transmission/rpc` only when the URL has no path.

**`Cannot reach Transmission`** — the daemon is down, the port is wrong, or a
firewall is in the way.

**The bot ignores me** — your user ID is not in `telegram.allowed_user_ids`, or
you are not in a private chat. Send `/id` to see your ID and authorization
state, then restart after editing the config.

**`Folder overrides are disabled`** — no valid base directory is available. Set
`paths.download_base` to an existing directory outside system paths, or make
sure Transmission reports a usable `download-dir`.

**No completion notifications** — `notifications.on_complete` must be enabled
and either `notifications.chat_id` or at least one allowed user ID must be set.
The watcher only reports transitions it sees while running; torrents that were
already complete at startup are not announced.

## Development

```sh
make check   # fmt check + clippy + tests
make test    # cargo test
make run     # cargo run
```

The test suite covers magnet parsing, path sandboxing, argument tokenizing,
rendering, and the Transmission client against a wiremock server (protocol
detection, legacy fallback, 409 handshake, Basic auth, duplicate adds).
