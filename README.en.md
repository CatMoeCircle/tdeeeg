<h1 align="center">tdeeeg</h1>

<p align="center">
  <a href="https://github.com/deepseek-ai/deepseek-harness"><img src="https://img.shields.io/badge/powered_by-dsh-4D6BFE?style=flat-square&logo=deepseek&logoColor=white" alt="powered by dsh"></a>
</p>

<p align="center">
  English | <a href="README.md">简体中文</a> | <a href="README.ru.md">Русский</a>
</p>

> ⚠️ **This project is still under active development.** Most core features are implemented, but parts may be unstable or not behave as expected. Feel free to try it out and open an issue.

tdeeeg is a third-party Telegram desktop client written in **Rust** and **egui**. Its interface is drawn directly by eframe / egui, with [TDLib](https://core.telegram.org/tdlib) providing the Telegram protocol. Alongside the official clients, it offers a different interface and interaction style. The whole project is developed with AI agent tooling.

![Main window](screenshot/screenshot1.jpg)
![Chat and media](screenshot/screenshot2.jpg)

## Platform notes

### Windows

The primary development and validation platform. Native borderless window, Win11 title-bar buttons and four-edge resizing (`WM_NCHITTEST`), Win10/11 mica / acrylic materials; native dependencies are loaded dynamically, and installers use a fixed `exe + bin/` layout.

### macOS

The current maintainer does not have a macOS device, so the macOS build is neither validated nor packaged. The code is platform-gated (`#[cfg]` with graceful fallbacks); developers with a macOS environment are welcome to try building it and help improve support.

### Linux

Linux is included in the build targets and packaging scripts, but has not been thoroughly validated, mainly due to limited maintainer bandwidth. Contributors interested in Linux support are welcome to help and submit a PR.

> Capabilities not validated on real hardware are marked as such and are not claimed as supported.

## Contributing

This project is developed entirely with AI tools, so contributions made with the help of AI tools are equally welcome. PRs that improve the app are appreciated. Please include the test environment, build steps, and verification results in your PR description to ease review and merging.

## Development setup

### 1. TDLib

Place the compiled TDLib dynamic library into `packaging/bin/<platform>/`:

| Platform | File |
|------|------|
| Windows | `tdjson.dll` |
| macOS | `libtdjson.dylib` |
| Linux | `libtdjson.so` |

`build.rs` copies the library into `target/<profile>/bin/`.

### 2. Environment variables

Create a `.env` file in the project root with your Telegram API credentials:

```env
TG_API_ID=123456
TG_API_HASH=xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx
```

Get them at [my.telegram.org](https://my.telegram.org/). Missing credentials only produce a build warning; they can also be filled in under login settings (custom `api_id` / `api_hash` must be entered as a pair).

### 3. Rust toolchain

Install [Rust](https://www.rust-lang.org/) (stable, edition 2021) and [VS Code](https://code.visualstudio.com/) + [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer). On Windows, the MSVC toolchain and WebView2 Runtime are also required (for the Mini App host).

## Build & debug

```bash
# Production client: real TDLib data (default)
cargo run

# Performance / release validation: production build with real TDLib data
cargo run --release

# Demo data: only for style screenshots of new UI pages; not for daily use, real data, interaction, performance or release validation
cargo demo            # same as cargo run --features demo

# Debug and validation
cargo build --features demo,inspection   # style screenshots + egui-mcp bridge
cargo build --features inspection        # real data + debug bridge
cargo check --all-targets
```

- The data directory is **portable** by default: development builds use `run-data/`, release builds use `data/` next to the exe; `cargo demo` uses a separate `run-data-demo/`. If the exe directory is not writable, it falls back to `%APPDATA%/tdeeeg`. You can write a custom location into `tdeeeg-data-location.txt` next to the exe from login settings / Data and storage; it takes effect after restart.
- Visual changes require screenshots compared with the web version before delivery (see `AGENTS.md` V8); `scripts/shot.ps1` and egui-mcp are the main tools.

## Feature status

### Core chat
- [x] Login flow (phone number + code + 2FA password + QR login via another device)
- [x] Chat list (folders, sorting, search, archive, pinned chats, unread state)
- [x] Sending and receiving messages (text, image, video, file, audio, sticker)
- [x] Message context menu (reply, forward, copy, delete, pin)
- [x] Message entity rendering (bold, italic, links, code blocks, quotes, custom emoji)
- [x] Sticker manager (stickers, emoji, GIF, with tags / search / favorites)
- [x] Album messages
- [x] Rich text messages (`messageRichMessage`)
- [x] Forward picker
- [x] Multi-select message actions
- [x] Message translation (official TDLib + optional AI fallback)
- [x] Sender identity picker
- [x] Message reactions display (sending not wired yet)
- [x] Message search
- [x] Message editing
- [x] Draft sync (`setChatDraftMessage` / `updateChatDraftMessage`, per chat and topic)
- [x] Translate-all button
- [x] TON transfer / polls / dates / location / todo messages
- [x] Secret chats (self-destruct timer, encrypted status bar)
- [ ] Voice / video calls (call log messages only)

### Media & files
- [x] Global media viewer (image / video / album browsing)
- [x] Streaming video playback (play while downloading, speed control, immersive controls)
- [x] Auto-download settings (per chat type and file size)
- [x] Download manager (persistent, live progress)
- [x] GIF / sticker animation (TGS Lottie + WebP/WebM)
- [x] Story viewing (watch only, no posting)
- [x] Music player (rodio, SMTC system media controls)

### Social & interaction
- [x] Profile page (with stories, groups / channels, gifts, wallet card)
- [x] Contacts list
- [x] Channel / group / topic modes (list / tabs)
- [x] Gift showcase
- [x] Premium status
- [x] Group / channel management (create, edit, member management)
- [x] Global search box
- [x] Mini App (WebView2 host)
- [ ] Gift purchase and sending
- [ ] Telegram Premium feature showcase

### Settings
- [x] Profile editing
- [x] Privacy settings
- [x] Auto-download settings
- [x] Storage location
- [x] Proxy settings (including system proxy)
- [x] Active sessions
- [x] Custom API ID / API HASH
- [x] Multi-account support
- [x] Notification settings
- [x] Chat folder management
- [x] Theme customization (including wallpaper and blur)
- [x] Multi-language support
- [x] AI providers and translation settings
- [x] Favorite stickers and GIF recommendations

## Development notes

This project is developed end-to-end with [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness).

## Legacy client

The earlier Tauri + Vue version is preserved on the [`tauri2` branch](https://github.com/CatMoeCircle/tdeeeg/tree/tauri2) of this repository. `main` contains the Rust + egui client described above; the two codebases do not reference each other.

## License

### Tech stack

Only **external libraries** and **algorithm libraries** used by the project are listed here, with their licenses; full credits and license notices live in [THIRD_PARTY.md](THIRD_PARTY.md).

| Library | Purpose | License |
|---|---|---|
| eframe / egui / egui_glow 0.37, glow 0.17 | UI drawing and GL rendering | MIT / Apache-2.0 |
| egui_system_font_provider 0.37 | Per-character system font fallback | MIT / Apache-2.0 |
| fontdb, ttf-parser, rustybuzz | System font enumeration, glyph check, flag ligature shaping | MIT |
| image 0.25, png 0.17 | Wallpaper / attachment image decoding (PNG/JPEG/WebP/GIF/TIFF/ICO) | MIT / Apache-2.0 |
| resvg 0.45 | SVG icon rasterization | MPL-2.0 |
| tlottie (Lottie format) | TGS / Lottie sticker animation rasterization | MIT |
| qr-code-styling 0.2.4 | Login QR code (rounded corners, finder patterns, logo embedding) | MIT |
| rodio 0.23 | Music playback (MP3/FLAC/AAC/Ogg/WAV) | MIT / Apache-2.0 |
| ffmpeg-sys-next 9.1 (FFmpeg 9.1, shared DLLs on Windows, statically linked elsewhere) | Video / voice / streaming decode and hardware acceleration (H.264/H.265/VP8/VP9/AV1, AAC/MP3/FLAC/Opus/Vorbis; D3D11VA on Windows, MediaCodec direct output on Android); wallpaper fallback and WebM stickers | LGPL-2.1+ (FFmpeg; bindings MIT) |
| ureq 2 | HTTPS requests (iTunes cover fallback) | MIT / Apache-2.0 |
| phonenumber 0.3 | Phone number formatting (libphonenumber metadata) | Apache-2.0 |
| windows 0.61, webview2-com 0.38 | Native window / DWM / SMTC, Mini App WebView2 host | MIT / Apache-2.0; MIT |
| libloading 0.9 | Dynamic loading of tdjson | ISC |
| serde / serde_json 1 | Settings state and JSON persistence | MIT / Apache-2.0 |
| langdetect (local crate, based on MediaPipe LangID + TFLite) | Local language detection | Apache-2.0 |
| Plan 9 runetype (bundled with langdetect) | UTF character classification table | File-level MIT-style notice (not LPL-1.02, dual-noticed with Apache-2.0) |
| Lucide icons (generated) | Linear UI icons | ISC |
| ldrs 1.1.9 | Six loading indicators | MIT |

This project is released under the [AGPL-3.0](https://www.gnu.org/licenses/agpl-3.0.html); see [LICENSE](LICENSE) for the full text. Third-party credits and license notices are documented in [THIRD_PARTY.md](THIRD_PARTY.md).
