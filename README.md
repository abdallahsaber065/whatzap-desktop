<p align="center">
  <img src="docs/assets/images/logo.svg" alt="WhatZap Desktop logo" width="88" height="88">
</p>

<h1 align="center">WhatZap Desktop</h1>

<p align="center">
  <strong>Native WhatsApp, aligned with the official desktop experience.</strong><br>
  A lightweight Rust WhatsApp client for Windows, Linux, and macOS — built to match the official WhatsApp Desktop layout and flow without a browser engine.
</p>

<p align="center">
  <a href="https://github.com/abdallahsaber065/whatzap-desktop/releases"><strong>Download</strong></a> ·
  <a href="#your-chats-on-your-desktop">Features</a> ·
  <a href="#install">Install</a> ·
  <a href="#link-your-phone">Link your phone</a> ·
  <a href="#credits">Credits</a>
</p>

<p align="center">
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Built_with-Rust-21C063" alt="Built with Rust"></a>
  <a href="https://github.com/abdallahsaber065/whatzap-desktop/releases"><img src="https://img.shields.io/badge/Windows_%C2%B7_Linux_%C2%B7_macOS-24292f" alt="Windows, Linux, and macOS"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-21C063" alt="MIT license"></a>
</p>

WhatZap Desktop is a native WhatsApp client written in Rust with
[egui](https://www.egui.rs) and [fastframe](https://fastframe.dev). It links to
your phone as a companion device through
[whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) with zero Electron
or embedded browser engine — combining native speed and low memory usage with a
clean, official WhatsApp Desktop interface.

It tracks core protocol and engine updates from upstream
[crmne/zapfast](https://github.com/crmne/zapfast) and retains optional privacy,
media, and productivity tools adapted from
[lucasapolinarioo/zapfast-plus](https://github.com/lucasapolinarioo/zapfast-plus).

The interface is available in **17 languages** (`en`, `ar`, `de`, `es`, `fr`,
`id`, `it`, `jv`, `nl`, `pl`, `pt-BR`, `pt-PT`, `ru`, `su`, `tr`, `zh-Hans`,
`zh-Hant`) with full Unicode RTL/bidi shaping.

> **Disclaimer**: WhatZap Desktop is an independent, unofficial client and is not affiliated with WhatsApp LLC, Meta, or upstream ZapFast.

## Your chats, on your desktop

| Feature | What you can do |
|---|---|
| **Messages** | Send formatted text, replies, edits, reactions, forwards, pictures, files, stickers, GIFs, polls, and voice messages. |
| **Media in the chat** | Play voice messages, videos, round video messages, GIFs, and animated stickers in place, with automatic background/tray downloads respecting your rules. |
| **Files & built-in PDF viewer** | Browse shared files across chats in a dedicated 2-pane **Files** overview and read PDFs natively via pure-Rust `hayro` (zoom, thumbnails, TOC, `Ctrl+F` search & highlights, text selection, copy, print, password unlock), plus quick text/code and ZIP previews. |
| **Status** | Browse and view Status updates in a seamless 2-pane layout in place of the chat list, with quick reactions, direct replies, downloads, and HD publishing. |
| **Your history** | Keep your chats in an encrypted SQLCipher archive on this computer, load older messages from your phone on request, create password-protected encrypted backups and transfers, and export chat history as text or ZIP. |
| **Several numbers** | Link more than one WhatsApp number and switch between them in one window. |
| **Desktop controls** | Navigate with the official-style rail, 2-pane tabbed Settings, docked or full-width Contact/Group Info, keyboard shortcuts, and system tray notifications. |
| **Themes** | Default official-style Modern Dark theme plus Classic Dark, Light, System, AMOLED Crimson, Messages, and custom JSON palettes. |
| **Privacy & optional tools** | App Lock & Locked Chats (Password, PIN, Pattern), optional privacy controls (Ghost mode, per-chat overrides, call blocker, anti-delete, view-once preservation), hidden status updates, scheduled messages, inline translation, and audio/video Sticker Maker. Downloaded files are marked as internet downloads (Mark of the Web on Windows, quarantine on macOS). |
| **Signed updates** | Check for updates manually or automatically from **Settings → Help & about**, track downloads in-app or in the background, and verify releases via Ed25519 signatures. |

## Install

| Platform | Installation |
|---|---|
| **Windows (x64)** | Download the signed `.msi` installer or portable `.zip` from the [Releases page](https://github.com/abdallahsaber065/whatzap-desktop/releases). |
| **Linux / macOS / From source** | Requires Rust `1.98+` (edition `2024`) and `cmake`. Build with `cargo build --release --locked`. |

To preview the interface without linking an account:

```sh
cargo run --features demo -- --demo
```

## Link your phone

1. Open WhatZap Desktop. It shows a QR code.
2. On your phone, open WhatsApp, then **Settings**, **Linked devices**,
   **Link a device**, and scan the code — or click **Link with phone number**
   and enter the eight-character code on your phone.
3. Your recent chats arrive from the phone. Load older messages from your phone when needed with **Load older messages from phone**, or turn on **Fetch older history** for background fetching.

The link survives restarts, and your phone does not need to stay online to read
what has already been stored locally.

## Network transparency

Every outbound connection maps directly to a user-facing feature (no telemetry or hosted backend):

- **WhatsApp servers** (`whatsapp-rust`): messaging, calls, media, and status sync.
- **GitHub Releases** (`github.com/abdallahsaber065/whatzap-desktop`): update checks and Ed25519-signed downloads.
- **Optional on-demand services**: FFmpeg download (only if missing and confirmed, SHA-256 verified), Google Translate (only when clicking *Translate*), GIPHY (GIF search), jsDelivr CDN (optional emoji packs), and Signal CDN (`signal.art` sticker pack imports).
- **Proxy and TLS**: HTTP(S) traffic honors the proxy configured in Settings or `ALL_PROXY`/`HTTPS_PROXY`; extra CA certificates can be trusted with `ZAPFAST_CA_BUNDLE`. Calls are announced when they bypass the proxy.

## Credits

- **[Abdallah Saber](https://github.com/abdallahsaber065)** — **WhatZap Desktop** maintainer (official WhatsApp Desktop UX alignment, Modern Dark theme, 2-pane Settings/Status/Files, built-in pure-Rust PDF viewer, background auto-download, localization & RTL typography, security hardening, and updater overhaul).
- **[Carmine Paolino](https://paolino.me)** & upstream **[crmne/zapfast](https://github.com/crmne/zapfast)** contributors — original **ZapFast** client, architecture, SQLCipher archive, calls, and `fastframe` framework.
- **[Lucas Apolinário](https://github.com/lucasapolinarioo)** & **[lucasapolinarioo/zapfast-plus](https://github.com/lucasapolinarioo/zapfast-plus)** contributors — original **ZapFast Plus** privacy, media, sticker maker, and status modules adapted here.
- **[9M2PJU](https://github.com/9M2PJU)** — Arch Linux packaging contributions.
- **[oxidezap/whatsapp-rust](https://github.com/oxidezap/whatsapp-rust)** & **[LaurenzV/hayro](https://github.com/LaurenzV/hayro)** — Rust WhatsApp protocol and pure-Rust PDF engine.

## License

Licensed under the [MIT License](LICENSE). Original copyright notices and third-party attributions are preserved in [LICENSE](LICENSE) and [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
