<p align="center">
  <img src="assets/logo.png" alt="ZRagy Logo" width="380" />
</p>

# ZRagy (`v1.2.0-zr`)

Clean-room **Pure Rust** (`std`-only, zero external crates, Apache-2.0) plugin that connects your **Gemini Web** account quota (Free, Pro, or Ultra) directly to **Antigravity ZR for Android (no root)** and **Antigravity Desktop**.

---

## Why ZRagy?

- **Save local Antigravity quota:** Offload daily chat, web research, image generation, video generation, and document/image analysis to your Gemini Web account without paid API keys.
- **Two-way context handoff:** Discuss and plan in Gemini Web (bound 1-to-1 to your Antigravity conversation ID), then run `/zragy-off` when you need local file edits, builds, or tests so the local model continues with full context.
- **Simple login and multi-account failover:** Sign in directly through the built-in Android WebView (no manual cookie extraction required, with `cookies.txt` fallback for Desktop and advanced users). Switch accounts with one tap and fail over automatically on HTTP `429`.
- **Lightweight and modular:** Three small stripped Rust binaries linked only to `libc.so` and `libdl.so`. When the plugin is not installed or disabled, its Settings card stays hidden.

---

## Features

| Feature | Details |
| :--- | :--- |
| **Chat & 1-to-1 Conversation Binding** | Binds each Antigravity conversation to a Gemini Web `c_xxx` thread with one-time `prior_context` sync and `local_context` delta sync after `/zragy-off`. |
| **100% Dynamic Model Slash Commands** | Automatically generates `/zragy-<slug>` slash skills from the currently active account's synced models (including Free, Pro, and Ultra models such as `carbon`, `deep-think`, `ultra`, `auto`, and `otomatis`) and removes stale ones on account switch. |
| **Locked Nano Banana 3 Images** | `/zragy-banana` and MCP `zragy_generate_image` lock `FEATURE_MODE_IMAGE_GENERATION = 14` for image generation and image-to-image editing, downloading full-resolution PNG/JPEG outputs to `Pictures/ZRagy/`. |
| **Locked Google Veo Videos** | `/zragy-veo` (alias `/zragy-video`) and MCP `zragy_generate_video` lock `FEATURE_MODE_VIDEO_GENERATION = 11` for text-to-video and image-to-video, polling until ready and downloading 720p H.264/AAC `.mp4` files to `Movies/ZRagy/`. |
| **Multimodal Vision & File Upload** | Upload local images, screenshots, PDFs, code, and text files (up to 25 MB per file) through `push.clients6.google.com/upload/` using `files: [...]`. |
| **Built-in Web Search Grounding** | Uses Gemini Web's native search grounding while cleaning internal placeholders (`[cite: ...]`, `lmdx_content`, `image_generation_content`, `generated_video_content`). |
| **Gemini Web Chat History** | List, read, or bind existing Gemini Web conversations via MCP `zragy_history` or CLI `zragy history`. |
| **Safe Auto Mode (`default_relay`)** | Automatically enables ZRagy only on brand-new chats (`initialNumSteps <= 3`). Ignores subagents, old chats, non-user wakeups, and respects explicit `/zragy-off`. |

---

## Architecture & Binaries

| Binary | Role |
| :--- | :--- |
| `bin/zragy` | CLI for status, model sync, dynamic skill sync, chat, Nano Banana 3, Google Veo, history, config, and account management. |
| `bin/zragy-hook` | `PreInvocation` hook emitting strict `PreInvocationHookResult` protojson with `invocationNum == 0` debouncing, subagent/wakeup guards, and 0-token local commands (`/zragy-off`, `/zragy-status`, `/zragy-reset`). |
| `bin/zragy-mcp` | JSON-RPC 2.0 MCP stdio server exposing 9 tools for relay chat, media generation, model sync, account switching, and chat history. |

---

## Installation

### Option 1: Android Marketplace (Antigravity ZR)
1. Open **Plugins > Marketplace** in Antigravity ZR for Android.
2. Select **ZRagy** and tap **Install**.
3. Open **Settings > Application ZR > Gemini Web (ZRagy)** to connect your account.

### Option 2: Desktop via `agy plugin` CLI (Recommended for Desktop)

**A. Build native binaries and install via `agy plugin` (Linux / macOS):**
```bash
git clone https://github.com/zamallrock/zragy.git
cd zragy
cargo build --release
python3 pack_plugin.py --stage dist/zragy-plugin
agy plugin validate --strict ./dist/zragy-plugin
agy plugin install ./dist/zragy-plugin
agy plugin list
```

**B. Install directly from GitHub URL (`agy plugin install`):**
```bash
agy plugin install https://github.com/zamallrock/zragy
cd ~/.gemini/config/plugins/zragy
cargo build --release
mkdir -p bin
cp target/release/zragy target/release/zragy-hook target/release/zragy-mcp bin/
chmod 755 bin/*
```

**C. Manage via CLI or interactive `agy` TUI:**
```bash
# CLI lifecycle commands
agy plugin enable zragy
agy plugin disable zragy
agy plugin uninstall zragy

# Or inside an interactive agy session:
/plugin install ./dist/zragy-plugin
/plugin enable zragy
/plugin list
```

Notes for Desktop:
- `agy plugin install` stages the plugin into `~/.gemini/config/plugins/zragy/` and automatically syncs with both **Antigravity CLI** and **Antigravity Desktop App**.
- `dist/zragy.zip` built on Android contains `aarch64-linux-android` binaries, so Desktop users (Linux x86_64/ARM64, macOS Apple Silicon/Intel) compile native binaries in seconds with `cargo build --release` (zero external crates).
- After installation, connect your Gemini Web account via `~/.gemini/config/plugins/zragy/bin/zragy account import-cookies /path/to/cookies.txt --email you@gmail.com` and run `~/.gemini/config/plugins/zragy/bin/zragy sync`.

### Option 3: Manual `.zip` Install (Android & Desktop)
- **Android:**
  1. Download or build `dist/zragy.zip`.
  2. Extract it into `/data/user/0/com.agy.zr/files/.gemini/config/plugins/zragy`.
  3. Set executable permissions on the binaries:
     ```bash
     chmod 755 /data/user/0/com.agy.zr/files/.gemini/config/plugins/zragy/bin/*
     ```
  4. Enable `zragy` in your plugin config (`config.json`) and restart the app or reload plugins.
- **Desktop:**
  1. Download or build `dist/zragy.zip` (built for your Desktop OS/arch).
  2. Extract it into `~/.gemini/config/plugins/zragy` (or `~/.agents/plugins/zragy`).
  3. Set executable permissions on `bin/*` (`chmod 755 bin/*`).
  4. Import your Gemini Web cookies using `zragy account import-cookies <path> --email <you@gmail.com>` and run `zragy sync`.

### Option 4: Build from Source
Requirements: Rust toolchain (`rustc` / `cargo`), Python 3, and `curl`. Zero external crates are needed.

```bash
git clone https://github.com/zamallrock/zragy.git
cd zragy

# Note: on Android where /storage/emulated/0 is noexec, set CARGO_TARGET_DIR to an executable directory:
# export CARGO_TARGET_DIR="$PREFIX/tmp/zragy-target"

cargo test
cargo build --release
python3 pack_plugin.py                         # creates dist/zragy.zip
python3 pack_plugin.py --stage dist/zragy-plugin  # creates Desktop directory for 'agy plugin install'
```

The packaged plugin archive is created at `dist/zragy.zip`, and the staged directory (when `--stage` is passed) is ready for `agy plugin install ./dist/zragy-plugin`.

---

## Account Setup & Login

### Android (Recommended, Automatic WebView)
1. Open **Settings > Application ZR > Gemini Web (ZRagy)**.
2. Tap **+ Tambah Akun Gemini Web** and sign in to your Google account in the WebView.
3. ZRagy automatically detects your email, stores session credentials with `0600` permissions, and syncs available models and dynamic slash commands.
4. The currently active account is marked with a **green dot**. Tap any connected account row to switch instantly (its model slash commands update automatically).
5. Optional: toggle **Aktif otomatis di chat baru** to enable Auto Mode on new chats.

### Desktop or Advanced (`cookies.txt`)
1. Export your `.google.com` cookies in Netscape `cookies.txt` format (or use **Opsi lanjutan: Impor cookies.txt** on Android).
2. Import and sync:
   ```bash
   zragy account import-cookies /path/to/cookies.txt --email you@gmail.com
   zragy sync
   ```

---

## Slash Commands

### Core Static Commands (6)
| Command | Action |
| :--- | :--- |
| `/zragy` | Enable Gemini Web relay using `auto-best` (highest available tier). |
| `/zragy-banana` | Lock the conversation to **Nano Banana 3** (`FEATURE_MODE_IMAGE_GENERATION = 14`) for image generation and editing. |
| `/zragy-veo` | Lock the conversation to **Google Veo** (`FEATURE_MODE_VIDEO_GENERATION = 11`) for text-to-video and image-to-video. Alias: `/zragy-video`. |
| `/zragy-off` | Turn off relay immediately and return to the local Antigravity model (keeps Gemini Web binding intact). |
| `/zragy-status` | Show relay ON/OFF state, active account email, model, daily local request count, and binding state (0 local tokens). |
| `/zragy-reset` | Clear the bound Gemini Web conversation ID and start fresh (0 local tokens). |

### Dynamic Model Commands
All model slash commands (`/zragy-<slug>`) are generated dynamically from the currently active account's `otAQ7b` model list:
- Standard accounts may show `/zragy-auto` (or `/zragy-otomatis`), `/zragy-helium`, `/zragy-neon`.
- Pro or Ultra accounts automatically expose their additional models (for example `/zragy-carbon`, `/zragy-deep-think`, `/zragy-ultra`) as soon as you switch or sync.

---

## MCP Tools (9 Tools)

| Tool | Purpose |
| :--- | :--- |
| `zragy_relay_chat` | Send chat, web search, or multimodal Vision/file prompts (`files: [...]`) to the bound Gemini Web conversation with optional `feature_mode` and automatic `429` failover. |
| `zragy_generate_image` | Generate or edit images with locked **Nano Banana 3** (`prompt`, optional `aspect_ratio`, optional `files`, `session_key`). |
| `zragy_generate_video` | Generate videos with locked **Google Veo** (`prompt`, optional `files` for image-to-video, optional `conversation_id` to poll/download, `wait_secs`). |
| `zragy_history` | List recent Gemini Web chats (`list`), read a thread (`read`), or bind the active session to a `c_xxx` ID (`bind`). |
| `zragy_model` | List synced models (`list`), set default model (`set`), or refresh models and dynamic slash skills (`sync`). |
| `zragy_account` | List (`list`), switch active account (`use`), or remove an account (`remove`). |
| `zragy_status` | Return JSON status summary for the current session. |
| `zragy_task_start` | Run a standalone Gemini Web query without toggling the active chat relay. |
| `zragy_task_status` | Check binding metadata for a standalone session key. |

---

## CLI Reference

```bash
zragy version
zragy status
zragy sync
zragy sync-skills

# Chat and multimodal Vision/file analysis
zragy chat "Explain how async Rust works"
zragy chat --file /path/to/photo.png "Describe this image"

# Locked Nano Banana 3 image generation/editing
zragy banana "Minimalist purple neon emblem"
zragy banana --file /path/to/ref.png "Make the lighting cyberpunk blue"

# Locked Google Veo video generation
zragy veo "Purple neon logo slowly rotating in space"
zragy veo --file /path/to/frame.png --wait 180 "Gentle camera zoom in"
zragy veo-fetch c_xxxxxxxxxxxxxxxx --wait 60

# Gemini Web chat history
zragy history list
zragy history read c_xxxxxxxxxxxxxxxx

# Config and account management
zragy config set default-relay true
zragy config set default-model auto-best
zragy account list
zragy account use you@gmail.com
zragy account remove you@gmail.com
zragy account import-cookies /path/to/cookies.txt --email you@gmail.com
```

---

## Output & Storage Paths

| Data | Android Path | Desktop Path |
| :--- | :--- | :--- |
| Config, accounts, relay bindings | `$HOME/.config/zragy/` | `~/.config/zragy/` |
| Generated images (Nano Banana 3) | `/storage/emulated/0/Pictures/ZRagy/` | `~/Pictures/ZRagy/` |
| Generated videos (Google Veo) | `/storage/emulated/0/Movies/ZRagy/` | `~/Movies/ZRagy/` |

---

## Security & Privacy

- **Zero external Rust crates:** Built strictly with the Rust standard library.
- **Strict file permissions:** All config, account, and relay directories use `0700`; files use `0600` with atomic writes and symlink overwrite protection.
- **No cookie leakage in process arguments:** Cookies are sent to `curl` exclusively through stdin (`--config -`) and never exposed in `ps` / argv.
- **Minimal media cookie scope:** Image and video downloads send only the minimal session cookies (`__Secure-1PSID`, plus `__Secure-1PSIDCC`/`TS` when present).
- **Never commit or share** files inside `~/.config/zragy/accounts/`.

---

## Troubleshooting

- **Model slash commands do not match the active account:** Run `zragy sync` (if newly logged in) or `zragy sync-skills`, or tap the account row in Android Settings.
- **Generated image returns HTTP 403 or fails to download:** Refresh your session by signing in again through Android Settings WebView (or re-importing fresh `cookies.txt`).
- **Veo video is still `pending` after timeout:** Run `zragy veo-fetch <conversation_id>` (or call `zragy_generate_video` with `conversation_id`) to finish polling and download the `.mp4`.
- **Auto Mode triggered on an unwanted chat:** Use `/zragy-off` inside that chat (it locks `explicit_off = true` so Auto Mode will not re-enable it), or turn off **Aktif otomatis di chat baru** in Settings.

---

## License

Licensed under the [Apache License 2.0](LICENSE).
