<p align="center">
  <img src="assets/logo.png" alt="ZRagy Logo" width="340" />
</p>

<h1 align="center">ZRagy</h1>

<p align="center">
  <strong>English</strong> | <a href="https://github.com/zamallrock/zragy/blob/main/README.id.md">Bahasa Indonesia</a>
</p>

<p align="center">
  <strong>ZRagy</strong> is a clean-room Pure Rust (<code>std</code>-only, zero external crates) plugin for <strong>Antigravity Desktop</strong> (macOS, Linux, Windows) and <strong>Antigravity ZR (Android)</strong>, connecting your separate Gemini Web quota (Free, Pro, or Ultra) while keeping each conversation bound and synced across both.
</p>

<p align="center">
  <a href="https://github.com/zamallrock/zragy/releases/latest"><img src="https://img.shields.io/github/v/release/zamallrock/zragy?label=release&color=6D28D9" alt="Latest release"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-std--only-B7410E?logo=rust&logoColor=white" alt="Pure Rust (std-only)"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/dependencies-0%20crates-16A34A" alt="Zero external crates"></a>
  <img src="https://img.shields.io/badge/Desktop%20%2B%20Android-compatible-0E7490" alt="Desktop and Android">
  <a href="https://zamallrock.github.io/zragy/"><img src="https://img.shields.io/badge/docs-GitHub%20Pages-690AAE?logo=githubpages&logoColor=white" alt="ZRagy Docs"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache%202.0-FBBF24" alt="Apache 2.0 License"></a>
</p>

---

## Why ZRagy?

<img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/mascot-smirk.webp?v=1.3.5-zr" alt="ZRagy Mascot" align="right" width="112" />

- **Separate Gemini Web quota (`0` Antigravity tokens):** Gemini Web and Antigravity use completely separate quota pools. Daily chat, Q&A, web search grounding, and document/file discussions run directly on your Gemini Web quota via `zragy-hook` (`/agent` with `/app` fallback), preserving local Antigravity tokens for coding, builds, and tests (and continuing to work even when local Antigravity quota runs out).
- **1-to-1 bound & 2-way synced conversations (with Auto-Handoff):** Every Antigravity chat binds 1-to-1 to a single Gemini Web conversation (`c_xxx`) with watermarked delta sync (`last_synced_step_index`). Both sides stay on the same thread: local coding tasks (`@local`, file paths, `git`, `cargo`, built-in slash commands, or casual edit requests) hand off to Antigravity Local without toggling `/zragy-off`, and the next normal message continues right back on the bound Gemini Web thread.
- **Dynamic account models, file analysis & multi-account failover:** Syncs `/zragy-<model>` commands dynamically from your active Google account (Free, Pro, or Ultra), supports multimodal file uploads up to `25 MB` (images, PDFs, Word/Excel/PowerPoint/ODF/RTF, videos, code), and switches or fails over automatically across accounts on HTTP `429`.
- **Clean-room Pure Rust (`std`-only):** Three small stripped native binaries (`zragy`, `zragy-hook`, `zragy-mcp`) built strictly with the Rust standard library and zero external crates.

<details>
<summary><strong>Proof from Antigravity engine log (0 Antigravity tokens on direct ZRagy turns)</strong></summary>

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/zero-token-proof.png?v=1.3.5-zr" alt="Antigravity transcript.jsonl proof: 0 Antigravity tokens on direct ZRagy turns vs Local Auto-Handoff" width="100%" />
</p>

- **Direct ZRagy turns (`0` Antigravity tokens):** `zragy-hook` runs on `PreInvocation`, sends the prompt straight to Gemini Web, injects the reply via `metadata.user_markdown`, and returns `"terminationBehavior": "terminate"` before Antigravity invokes its LLM (`model: null`, no `PLANNER_RESPONSE`).
- **When local tokens are used:** Only on `@local` / Auto-Handoff turns (file edits, `git`, terminal) where `terminate` is `false`, or `/zragy-veo` (lightweight `flash_lite` MCP bridge). The next normal chat turn returns immediately to `0` Antigravity tokens.
</details>

## Install & Login

### Antigravity Desktop (macOS, Linux, Windows)

1. **Install:**
   ```bash
   agy plugin install https://github.com/zamallrock/zragy
   ```
2. **Setup:** On **Windows**, run `/zragy-setup` once (or `scripts\zragy-setup.cmd`) to download `zragy-windows-x86_64.zip` and configure `hooks.json` / `mcp_config.json` to launch native `.exe` binaries directly, then restart Antigravity Desktop. On **macOS / Linux**, `scripts/zragy-run.sh` fetches the prebuilt native binary automatically (or compiles locally if `cargo` is available).
3. **Login & accounts:** Run `/zragy-login` to sign in via an isolated per-account browser profile (loopback CDP, with `--headless=new` refresh and `/zragy-login /path/to/cookies.txt` fallback). Repeat to add more accounts, switch with `zragy_account` or `~/.config/zragy/bin/zragy account use <email>`, and sign out with `/zragy-logout`.

### Antigravity ZR (Android)

The Android ARM64 package lives in [antigravity-android-zr-plugins](https://github.com/zamallrock/antigravity-android-zr-plugins):

1. Open **Plugins > Marketplace > Built for Antigravity ZR** and tap **Add** on **ZRagy** (precompiled ARM64, no root, zero extra downloads).
2. Open **Settings > Application ZR > ZRagy (Gemini Web)** and tap **+ Add Gemini Web Account** to sign in via the built-in WebView (`0600` credential storage and automatic model slash sync; `cookies.txt` import is available as fallback).
3. Tap any connected account row to switch instantly (green dot = active, automatic HTTP `429` failover). Optional: enable **Auto-enable on new chats** (`initialNumSteps <= 3`, respects `/zragy-off`).

## How Chat & Handoff Work

Turn ZRagy on once per chat with `/zragy` (auto-best) or `/zragy-<model>` (for example `/zragy-neon`).

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/chat-handoff-desktop.png" alt="ZRagy Desktop Chat: Without Handoff vs With Auto-Handoff" width="100%" />
</p>

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/chat-handoff-android.png" alt="ZRagy Android Chat: Without Handoff vs With Auto-Handoff" width="600" />
</p>

| Chat Reply Indicator | Who Executed | Quota Used | Relay State After |
| :--- | :--- | :--- | :--- |
| Ends with `> [ZRagy \| model \| /agent \| 0 Antigravity tokens]` | **Gemini Web** | Gemini Web quota (`0` Antigravity tokens) | Stays **ON** |
| Ends with `> [ZRagy \| banana \| mcp]` or `> [ZRagy \| veo \| mcp]` | **Gemini Web (MCP)** | Gemini Web media quota + lightweight `flash_lite` bridge | Stays **ON** |
| No footer + local tools (`@local` / file paths / Auto-Handoff) | **Antigravity Local** | Antigravity quota | Stays **ON** (next normal chat returns to Gemini Web) |
| No footer after `/zragy-off` | **Antigravity Local** | Antigravity quota | **OFF** (stays local until `/zragy` is turned on again) |

## Slash Commands & Storage

### Core Relay & Account Commands

| Command | Action |
| :--- | :--- |
| `/zragy-setup` | **Desktop Windows only.** Download `zragy-windows-x86_64.zip` and configure direct `.exe` hooks/MCP. |
| `/zragy-login` | **Desktop only.** Sign in via isolated browser window (or `cookies.txt` path) and sync models. |
| `/zragy` | Enable Gemini Web relay using `auto-best` (highest available tier). |
| `/zragy-<slug>` | Dynamic model command synced from your active account (e.g. `auto`, `helium`, `neon`, `carbon`, `deep-think`, `ultra`). Stale commands are removed on account switch. |
| `@local <prompt>` | Bypass ZRagy for a single turn and run straight on Antigravity Local while keeping relay ON. |
| `/zragy-status` | Show relay ON/OFF, `Direct 0-token`, model, active account, `/agent` support, last transport, daily count, binding, and unsynced delta (0 local tokens). |
| `/zragy-off` | Turn off relay immediately and return to local Antigravity (keeps the bound Gemini Web thread intact). |
| `/zragy-reset` | Clear bound Gemini Web thread ID and advance `last_synced_step_index` for a clean session (0 local tokens). |
| `/zragy-logout` | **Desktop only.** Sign out active account (or `<email>` / `all`), clear its profile, switch to backup if present, and resync models. |

### Optional Media Commands

These extras are optional and only active when you explicitly call them:

- `/zragy-banana`: optional image generation/editing via Gemini Web (`FEATURE_MODE_IMAGE_GENERATION = 14`, direct 0-token inline preview).
- `/zragy-veo` (alias `/zragy-video`): optional `720p` MP4 video generation via Gemini Web (`FEATURE_MODE_VIDEO_GENERATION = 11`, inline poster + preview link).
- `/zragy save` (`1..N` or `all`): saves optional preview media from `~/.config/zragy/cache/previews/` to `Pictures/ZRagy/` or `Movies/ZRagy/` (0 local tokens).

### Storage Paths

| Data | Desktop Path | Android Path |
| :--- | :--- | :--- |
| Config, accounts, relay bindings | `~/.config/zragy/` | `$HOME/.config/zragy/` |
| Desktop browser profiles | `~/.config/zragy/profiles/<email>/` | N/A (Android uses WebView) |
| Optional preview cache (max 40 files) | `~/.config/zragy/cache/previews/` | `$HOME/.config/zragy/cache/previews/` |
| Saved optional images (`/zragy save`) | `~/Pictures/ZRagy/` | `/storage/emulated/0/Pictures/ZRagy/` |
| Saved optional videos (`/zragy save`) | `~/Movies/ZRagy/` | `/storage/emulated/0/Movies/ZRagy/` |

## Security & Troubleshooting

- **Gemini Web history:** Prompts, uploaded files, and generated media sent while ZRagy is active are saved in your Google account's Gemini Web history (`https://gemini.google.com/app`) and follow your Gemini Apps Activity settings. Avoid sending confidential secrets.
- **Upload & download hardening:** `upload_file` resolves symlinks and blocks sensitive files (`.env`, `.netrc`, `hosts.yml`, `cookies.txt`, `.keystore`, `.jks`, `.pem`, `.key`, `.pass`, `.kdbx`, `~/.config/zragy/`, `~/.ssh/`, `~/.keys/`). Media downloads allow only verified `https://` Google domains with HTTPS-only redirects (`max-redirs = 5`) and minimal cookies.
- **Credential safety & session notice:** Directories use `0700` and files `0600` (atomic writes, symlink protection), cookies pass to `curl` only via stdin (`--config -`), and ZRagy uses your personal Gemini Web session (with `RotateCookies` refresh) rather than a paid API. Follow Google's Terms of Service and never commit `~/.config/zragy/accounts/`.
- **Quick fixes:**
  - *Model commands mismatch active account:* Run `zragy sync` or `zragy sync-skills` (or tap the account row in Android Settings).
  - *Session error or HTTP 403:* Refresh session via `/zragy-login` (Desktop) or WebView sign-in (Android).
  - *Optional Veo video stays `pending`:* Run `zragy veo-fetch <conversation_id>` (or call `zragy_generate_video` with `conversation_id`).
  - *Auto Mode enabled on an unwanted chat:* Run `/zragy-off` in that chat (locks `explicit_off = true`) or disable Auto Mode in Settings.

<details>
<summary><strong>Developer Reference: Binaries, 9 MCP Tools, CLI & Build from Source</strong></summary>

### Architecture & Binaries

| Binary | Role |
| :--- | :--- |
| `zragy` | CLI for status, model/skill sync, chat, history, config, accounts, and optional media helpers. |
| `zragy-hook` | `PreInvocation` hook (`180s` timeout) emitting strict protojson with `invocationNum == 0` debouncing, subagent/wakeup guards, direct 0-token relay (`ZRAGY_HOOK_DIRECT=0` disables direct mode), Hybrid Auto-Handoff, 2-way delta sync, and 0-token local commands. |
| `zragy-mcp` | JSON-RPC 2.0 MCP stdio server exposing 9 tools. |

### MCP Tools (9)

| Tool | Purpose |
| :--- | :--- |
| `zragy_relay_chat` | Chat, web search, or multimodal Vision/file uploads (`files: [...]`) with optional `feature_mode` and `429` failover. |
| `zragy_history` | List (`list`), read (`read`), or bind (`bind`) Gemini Web `c_xxx` conversations. |
| `zragy_model` | List (`list`), set default (`set`), or sync models and dynamic slash skills (`sync`). |
| `zragy_account` | List (`list`), switch (`use`), remove (`remove`), or sign in on Desktop (`login`, optional `cookies_path`). |
| `zragy_status` | Return JSON status summary for the current session. |
| `zragy_task_start` | Run a standalone Gemini Web query without toggling active chat relay. |
| `zragy_task_status` | Check binding metadata for a standalone session key. |
| `zragy_generate_image` | Optional **Nano Banana 3** image generation/editing (`prompt`, `aspect_ratio`, `files`, `session_key`). |
| `zragy_generate_video` | Optional **Google Veo** video generation (`prompt`, `files`, `conversation_id`, `wait_secs`). |

### CLI Reference

```bash
zragy version
zragy status
zragy login
zragy login --cookies /path/to/cookies.txt --email you@gmail.com
zragy sync
zragy sync-skills

# Chat and multimodal file analysis
zragy chat "Explain how async Rust works"
zragy chat --file /path/to/photo.png "Describe this image"

# History, config, and accounts
zragy history list
zragy history read c_xxxxxxxxxxxxxxxx
zragy config set default-relay true
zragy config set default-model auto-best
zragy account list
zragy account use you@gmail.com
zragy account remove you@gmail.com
zragy account import-cookies /path/to/cookies.txt --email you@gmail.com

# Optional media helpers
zragy banana "Minimalist purple neon emblem"
zragy veo "Purple neon logo slowly rotating in space"
zragy veo-fetch c_xxxxxxxxxxxxxxxx --wait 60
zragy save latest all
```

### Build from Source

Requirements: Rust (`rustc` / `cargo`), Python 3, and `curl`. Zero external crates needed.

```bash
git clone https://github.com/zamallrock/zragy.git
cd zragy
# On Android where /storage/emulated/0 is noexec:
# export CARGO_TARGET_DIR="$PREFIX/tmp/zragy-target"
cargo test && cargo build --release && python3 pack_plugin.py
```

Pass `--stage dist/zragy-plugin` to `pack_plugin.py` for offline `agy plugin install ./dist/zragy-plugin`.

</details>

## License

Copyright 2026 zamallrock. Licensed under the [Apache License 2.0](LICENSE).
