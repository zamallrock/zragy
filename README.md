<p align="center">
  <img src="assets/logo.png" alt="ZRagy Logo" width="380" />
</p>

<h1 align="center">ZRagy</h1>

<p align="center">
  Clean-room <strong>Pure Rust</strong> (<code>std</code>-only, zero external crates) plugin connecting your separate <strong>Gemini Web</strong> token/quota pool (Free, Pro, or Ultra) to <strong>Antigravity Desktop (macOS, Linux, Windows)</strong> and <strong>Antigravity ZR (Android)</strong>.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-1.3.3--zr-6D28D9" alt="v1.3.3-zr">
  <img src="https://img.shields.io/badge/Desktop%20%2B%20Android-compatible-0E7490" alt="Desktop and Android">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache%202.0-FBBF24" alt="Apache 2.0 License"></a>
</p>

---

## Why ZRagy?

- **Separate token and quota pools:** Gemini Web and Antigravity use completely separate token and quota pools. Offloading daily chat, web research, Vision/file analysis, Nano Banana 3 images, and Google Veo videos to Gemini Web preserves your local Antigravity quota for file edits, builds, and tests without paid API keys.
- **Direct 0-Token Hook Relay:** Normal text chats are answered directly by Gemini Web inside `zragy-hook` (`0` Antigravity tokens consumed, keeps working even when your local Antigravity quota is exhausted). Uses `/agent` automatically with `/app` fallback.
- **Hybrid Auto-Handoff (no `/zragy-off` juggling):** Turn ZRagy on once per chat. Obvious local requests (`@local`, file paths, `git`, `cargo`) go straight to Antigravity Local instantly, while casual local requests (such as *"add this diagram to the README"*) are automatically handed off to Antigravity Local by Gemini Web.
- **Two-way context sync with delta watermark:** Only new local conversation deltas after `last_synced_step_index` are synced to Gemini Web (with UTF-8-safe head+tail truncation), and Gemini Web replies remain visible to Antigravity Local.
- **Multi-account switching and failover:** Switch connected accounts cleanly (one tap with a green active dot on Android, or `zragy account use` on Desktop) with automatic HTTP `429` failover.
- **Lightweight and modular:** Three small stripped Rust binaries linked only to `libc.so` and `libdl.so` on Linux/Android.

---

## How Chat Works (Zero Local Tokens + Automatic Handoff)

```mermaid
flowchart TD
    U["You Send a Message"] --> H{"ZRagy Checks Automatically (When Relay Is ON)"}

    H -->|"Normal Chat, Q&A, Research, Brainstorming"| W["Gemini Web (Gemini Web Quota)"]
    W --> W1["0 Antigravity Tokens (Works Even When Local Quota Is Exhausted)"]
    W1 --> S["2-Way Context Synced Automatically"]

    H -->|"File Edits, Code, Terminal, GitHub, Images/Video"| L["Antigravity Local"]
    L --> L1["Runs Local Tools Automatically (No Need to Toggle /zragy-off)"]
    L1 --> S

    S --> U
```

- **Turn it on once:** Run `/zragy` (auto-best model) or `/zragy-<model>` (for example `/zragy-neon`) once in a chat.
- **Zero Antigravity tokens for normal chat:** Everyday questions and discussions are answered directly by Gemini Web via `zragy-hook` (`0` Antigravity tokens consumed).
- **Automatic handoff for local work:** Obvious local requests (`@local`, file paths, `git`, `cargo`) pass straight to Antigravity Local instantly, while casual local requests (such as *"add this diagram to the README"*) are automatically handed off to Antigravity Local by Gemini Web without needing `/zragy-off`.
- **Always in sync both ways:** Only new local conversation deltas are synced to Gemini Web (head+tail safe truncation), and Gemini Web replies remain visible to Antigravity Local. Run `/zragy-reset` anytime to start a clean thread.

### How to Tell Who Answered in Chat

<p align="center">
  <img src="docs/images/chat-handoff-desktop.png" alt="ZRagy Desktop Chat: Without Handoff vs With Auto-Handoff" width="100%" />
</p>

<p align="center">
  <img src="docs/images/chat-handoff-android.png" alt="ZRagy Android Chat: Without Handoff vs With Auto-Handoff" width="640" />
</p>

| Chat Reply Indicator | Who Executed | Quota Used | Relay State After |
| :--- | :--- | :--- | :--- |
| Ends with `> [ZRagy \| model \| /agent \| 0 Antigravity tokens]` | **Gemini Web** | Gemini Web quota (`0` Antigravity tokens) | Stays **ON** |
| No footer + local tools (`@local` / file paths / Auto-Handoff) | **Antigravity Local** | Antigravity quota | Stays **ON** (next normal chat returns to Gemini Web) |
| No footer after `/zragy-off` | **Antigravity Local** | Antigravity quota | **OFF** (stays local until `/zragy` is turned on again) |

---

## Install

### Antigravity Desktop (macOS, Linux; Windows via Git Bash / WSL)

```bash
agy plugin install https://github.com/zamallrock/zragy
```

On **macOS / Linux**, `scripts/zragy-run.sh` automatically fetches the prebuilt native binary for your OS/CPU (or compiles locally via `cargo` if available, zero external crates).

On **Windows**, run **`/zragy-setup`** once after installing (or run `scripts\zragy-setup.cmd`) to download `zragy-windows-x86_64.zip` and automatically configure `hooks.json` and `mcp_config.json` to launch `zragy-hook.exe` / `zragy-mcp.exe` directly (no `sh`, Git Bash, or `PATH` changes needed), then restart Antigravity Desktop.

**Login & Multi-Account (Desktop):**
- **Automatic Browser Login (Recommended):** Type `/zragy-login` in chat (or run `~/.config/zragy/bin/zragy login`). Opens a persistent per-account Chrome/Chromium/Edge/Brave profile (`~/.config/zragy/profiles/<email>/`) to `https://gemini.google.com/app`, captures session cookies via loopback CDP, closes the browser automatically, saves credentials (`0600`), and syncs dynamic model slash commands. Subsequent forced refreshes automatically try `--headless=new` CDP refresh first.
- **Multi-Account:** Run `/zragy-login` again to add another Google account (uses a separate persistent profile per email), then switch via chat (`zragy_account`) or `~/.config/zragy/bin/zragy account use <email>`.
- **Headless / SSH Fallback:** `/zragy-login /path/to/cookies.txt` or `~/.config/zragy/bin/zragy login --cookies /path/to/cookies.txt`.

### Antigravity ZR (Android)

The Android ARM64 Marketplace package is maintained separately in **[antigravity-android-zr-plugins](https://github.com/zamallrock/antigravity-android-zr-plugins)**:

1. Open **Antigravity ZR** on Android.
2. Go to **Plugins > Marketplace > Built for Antigravity ZR**.
3. Tap **Add** on **ZRagy** (precompiled native ARM64 binaries, zero extra Termux downloads).
4. Open **Settings > Application ZR > ZRagy (Gemini Web)** and tap **+ Add Gemini Web Account** to sign in via the built-in WebView (automatic email detection, `0600` credential storage, and dynamic model slash sync).
5. The active account shows a **green dot**. Tap any connected account row to switch instantly (with automatic HTTP `429` failover). Optional: enable **Auto-enable on new chats** for Auto Mode.

Advanced fallback: tap **Advanced: Import cookies.txt** in Settings.

---

## Features

| Feature | Details |
| :--- | :--- |
| **Direct 0-Token Relay & 1-to-1 Binding** | Answers normal text chats directly inside `zragy-hook` (`0` Antigravity tokens) via `/agent` (with `/app` fallback), bound 1-to-1 to a Gemini Web `c_xxx` thread with `last_synced_step_index` delta sync, UTF-8-safe head+tail truncation, and Hybrid Auto-Handoff (`@local` fast-path + AI `[[ZRAGY_HANDOFF_LOCAL]]`). |
| **100% Dynamic Model Slash Commands** | Automatically generates `/zragy-<slug>` slash skills from the currently active account's synced models (including Free, Pro, and Ultra models such as `carbon`, `deep-think`, `ultra`, and `auto`, plus localized model slugs) and removes stale ones on account switch. |
| **Locked Nano Banana 3 Images** | `/zragy-banana` and MCP `zragy_generate_image` lock `FEATURE_MODE_IMAGE_GENERATION = 14` for image generation and image-to-image editing, caching previews in `~/.config/zragy/cache/previews/` for inline chat display; run `/zragy save` to save to `Pictures/ZRagy/`. |
| **Locked Google Veo Videos** | `/zragy-veo` (alias `/zragy-video`) and MCP `zragy_generate_video` lock `FEATURE_MODE_VIDEO_GENERATION = 11` for text-to-video and image-to-video, caching 720p H.264/AAC `.mp4` + thumbnail previews in `~/.config/zragy/cache/previews/`; run `/zragy save` to save to `Movies/ZRagy/`. |
| **Multimodal Vision & File Upload** | Upload local images, screenshots, PDFs, code, and text files (up to 25 MB per file) through `push.clients6.google.com/upload/` using `files: [...]`. |
| **Built-in Web Search Grounding** | Uses Gemini Web's native search grounding while cleaning internal placeholders (`[cite: ...]`, `lmdx_content`, `image_generation_content`, `generated_video_content`). |
| **Gemini Web Chat History** | List, read, or bind existing Gemini Web conversations via MCP `zragy_history` or CLI `zragy history`. |
| **Safe Auto Mode (`default_relay`)** | Automatically enables ZRagy only on brand-new chats (`initialNumSteps <= 3`). Ignores subagents, old chats, non-user wakeups, and respects explicit `/zragy-off`. |

---

## Architecture & Binaries

| Binary | Role |
| :--- | :--- |
| `zragy` | CLI for status, model sync, dynamic skill sync, chat, Nano Banana 3, Google Veo, history, config, and account management. |
| `zragy-hook` | `PreInvocation` hook (`180s` timeout) emitting strict `PreInvocationHookResult` protojson with `invocationNum == 0` debouncing, subagent/wakeup guards, direct 0-token Gemini Web relay (`ZRAGY_HOOK_DIRECT=0` disables direct mode), Hybrid Auto-Handoff, 2-way delta sync (`last_synced_step_index`), and 0-token local commands (`/zragy-off`, `/zragy-status`, `/zragy-reset`). |
| `zragy-mcp` | JSON-RPC 2.0 MCP stdio server exposing 9 tools for relay chat, media generation, model sync, account switching, and chat history. |

---

## Slash Commands

### Core Static Commands (9 on Desktop, 6 on Android)
| Command | Action |
| :--- | :--- |
| `/zragy` | Enable Gemini Web relay using `auto-best` (highest available tier). |
| `/zragy-login` | **Desktop only.** Sign in via an isolated browser window (or pass a `cookies.txt` path) and sync dynamic models. (Android uses Settings WebView.) |
| `/zragy-logout` | **Desktop only.** Sign out the active account (or pass an email / `all`), clear its isolated browser profile, auto-switch to any remaining backup account, and resync dynamic models. (Android uses Settings WebView.) |
| `/zragy-setup` | **Desktop Windows only.** Download `zragy-windows-x86_64.zip` and configure `hooks.json` / `mcp_config.json` to launch native `.exe` binaries directly (not needed on macOS, Linux, or Android). |
| `/zragy-banana` | Lock the conversation to **Nano Banana 3** (`FEATURE_MODE_IMAGE_GENERATION = 14`) for direct 0-token image generation and editing (inline preview; save to Gallery with `/zragy save`). |
| `/zragy-veo` | Lock the conversation to **Google Veo** (`FEATURE_MODE_VIDEO_GENERATION = 11`) for text-to-video and image-to-video (inline poster + preview link; save to Gallery with `/zragy save`). Alias: `/zragy-video`. |
| `/zragy-off` | Turn off relay immediately and return to the local Antigravity model (keeps Gemini Web binding intact). |
| `/zragy-status` | Show relay ON/OFF state, `Direct 0-token` state, model, active account email, `Agent (/agent)` support, `Last transport`, daily local request count, binding state, and unsynced delta status (0 local tokens). |
| `/zragy-reset` | Clear the bound Gemini Web conversation ID and advance `last_synced_step_index` to isolate the new session from pre-reset local context (0 local tokens). |

**Utility shortcuts:**
- `@local <prompt>` bypasses ZRagy for that single turn and runs straight on Antigravity Local while keeping ZRagy ON.
- `/zragy save` (or `/zragy-save`, `/zragy save 1..N`, `/zragy save all`) saves the latest preview image(s) to `Pictures/ZRagy/` or video to `Movies/ZRagy/` with 0 Antigravity tokens.

### Dynamic Model Commands
All model slash commands (`/zragy-<slug>`) are generated dynamically from the currently active account's `otAQ7b` model list:
- Standard accounts may show `/zragy-auto` (or its localized name), `/zragy-helium`, `/zragy-neon`.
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
| `zragy_account` | List (`list`), switch active account (`use`), remove (`remove`), or sign in automatically on Desktop (`login`, with optional `cookies_path`). |
| `zragy_status` | Return JSON status summary for the current session. |
| `zragy_task_start` | Run a standalone Gemini Web query without toggling the active chat relay. |
| `zragy_task_status` | Check binding metadata for a standalone session key. |

---

## CLI Reference

```bash
zragy version
zragy status
zragy login
zragy login --cookies /path/to/cookies.txt --email you@gmail.com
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

| Data | Desktop Path | Android Path |
| :--- | :--- | :--- |
| Config, accounts, relay bindings | `~/.config/zragy/` | `$HOME/.config/zragy/` |
| Desktop browser profiles | `~/.config/zragy/profiles/<email>/` | N/A (Android uses WebView) |
| Generated images (Nano Banana 3) | `~/Pictures/ZRagy/` | `/storage/emulated/0/Pictures/ZRagy/` |
| Generated videos (Google Veo) | `~/Movies/ZRagy/` | `/storage/emulated/0/Movies/ZRagy/` |

---

## Build from Source

Requirements: Rust toolchain (`rustc` / `cargo`), Python 3, and `curl`. Zero external crates are needed.

```bash
git clone https://github.com/zamallrock/zragy.git
cd zragy
# On Android where /storage/emulated/0 is noexec:
# export CARGO_TARGET_DIR="$PREFIX/tmp/zragy-target"
cargo test && cargo build --release && python3 pack_plugin.py
```

Pass `--stage dist/zragy-plugin` to `pack_plugin.py` if you want an unpacked directory for offline `agy plugin install ./dist/zragy-plugin`.

---

## Security & Privacy

- **Conversations are recorded in Gemini Web:** Every prompt, response, uploaded file, and generated image/video sent while ZRagy is active is saved in your signed-in Google account's **Gemini Web history** (`https://gemini.google.com/app`, bound 1-to-1 to `c_xxx` threads) and is governed by your Google **Gemini Apps Activity** settings. Avoid sending confidential secrets through Gemini Web.
- **Sensitive file upload protection:** `upload_file` resolves symlinks and automatically blocks sensitive credential/key files (`.env`, `.netrc`, `hosts.yml`, `cookies.txt`, `.keystore`, `.jks`, `.pem`, `.key`, `.pass`, `.kdbx`, `~/.config/zragy/`, `~/.ssh/`, `~/.keys/`, etc.) before upload.
- **Strict Google HTTPS media downloads:** Generated image and Veo video downloads accept only verified `https://` Google domains (`googleusercontent.com`, `google.com`, `gstatic.com`) with HTTPS-only redirects (`max-redirs = 5`).
- **Unofficial web session notice:** ZRagy uses your Gemini Web browser session (with automatic `RotateCookies` refresh and Desktop `--headless=new` CDP refresh fallback) rather than a paid official API. Use interactively at normal pace and follow Google's Terms of Service.
- **Zero external Rust crates:** Built strictly with the Rust standard library.
- **Strict file permissions:** All config, account, and relay directories use `0700`; files use `0600` with atomic writes and symlink overwrite protection.
- **No cookie leakage in process arguments:** Cookies are sent to `curl` exclusively through stdin (`--config -`) and never exposed in `ps` / argv.
- **Minimal media cookie scope:** Image and video downloads send only the minimal session cookies (`__Secure-1PSID`, plus `__Secure-1PSIDCC`/`TS` when present).
- **Never commit or share** files inside `~/.config/zragy/accounts/`.

---

## Troubleshooting

- **Model slash commands do not match the active account:** Run `zragy sync` (if newly logged in) or `zragy sync-skills`, or tap the account row in Android Settings.
- **Generated image returns HTTP 403 or fails to download:** Refresh your session with `/zragy-login` (Desktop) or sign in again through Android Settings WebView (with `cookies.txt` fallback).
- **Veo video is still `pending` after timeout:** Run `zragy veo-fetch <conversation_id>` (or call `zragy_generate_video` with `conversation_id`) to finish polling and download the `.mp4`.
- **Auto Mode triggered on an unwanted chat:** Use `/zragy-off` inside that chat (it locks `explicit_off = true` so Auto Mode will not re-enable it), or turn off Auto Mode in Settings.

---

## Tags

`#ZRagy` `#Antigravity` `#AntigravityZR` `#GeminiWeb` `#NanoBanana` `#GoogleVeo` `#MCP` `#PureRust` `#Android` `#Desktop`

---

## License

Copyright 2026 zamallrock. Licensed under the [Apache License 2.0](LICENSE).
