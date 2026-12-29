<p align="center">
  <img src="assets/logo.png" alt="ZRagy Logo" width="340" />
</p>

<h1 align="center">ZRagy</h1>

<p align="center">
  <strong>English</strong> | <a href="README.id.md">Bahasa Indonesia</a>
</p>

<p align="center">
  <strong>ZRagy</strong> is a Pure Rust (<code>std</code>-only, zero external crates) plugin for <strong>Antigravity Desktop</strong> (macOS, Linux, Windows) and <strong>Antigravity ZR (Android)</strong>. It sends everyday chat to your separate Gemini Web quota (Free, Pro, or Ultra) while keeping each conversation bound to one thread across both sides. Other stdio MCP clients can run <code>zragy-mcp</code> standalone.
</p>

<p align="center">
  <a href="https://github.com/zamallrock/zragy/releases/latest"><img src="https://img.shields.io/github/v/release/zamallrock/zragy?label=release&color=6D28D9" alt="Latest release"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-std--only-B7410E?logo=rust&logoColor=white" alt="Pure Rust (std-only)"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/dependencies-0%20crates-16A34A" alt="Zero external crates"></a>
  <img src="https://img.shields.io/badge/Desktop%20%2B%20Android-compatible-0E7490" alt="Desktop and Android">
  <a href="https://zamallrock.github.io/zragy/"><img src="https://img.shields.io/badge/docs-GitHub%20Pages-690AAE?logo=githubpages&logoColor=white" alt="ZRagy Docs"></a>
  <a href="https://glama.ai/mcp/servers/zamallrock/zragy"><img src="https://glama.ai/mcp/servers/zamallrock/zragy/badges/score.svg" alt="Glama MCP Score"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache%202.0-FBBF24" alt="Apache 2.0 License"></a>
  <a href="https://www.tensorblock.co/mcp/servers/github-zamallrock-zragy-3c6e8f43"><img src="https://mcp-index.tensorblock.co/v1/servers/github-zamallrock-zragy-3c6e8f43/badge.svg" alt="Indexed on TensorBlock MCP Index"></a>
</p>

---

## Why ZRagy

<img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/mascot-smirk.webp" alt="ZRagy Mascot" align="right" width="112" />

- **Separate Gemini Web quota (0 Antigravity tokens):** Gemini Web and Antigravity track separate quotas. Regular chat, Q&A, web lookups, and file discussions run directly through `zragy-hook` (`/agent` with `/app` fallback), so local Antigravity tokens stay free for edits, builds, and tests. It also keeps answering if your local quota hits zero.
- **One thread on both sides, with Auto-Handoff:** Each Antigravity chat binds 1-to-1 to a Gemini Web thread (`c_xxx`) and syncs deltas using `last_synced_step_index`. Prompts that need local tools (`@local`, file paths, `git`, `cargo`, built-in slash commands, or edit requests) go straight to Antigravity Local without turning off `/zragy-off`. The next plain chat message returns to the same Gemini Web thread.
- **Per-account models, files, and account switching:** `/zragy-<model>` commands sync dynamically from your active Google account (Free, Pro, or Ultra). File uploads accept images, PDFs, Office/ODF/RTF docs, video, and code up to `25 MB`. You can keep multiple personal accounts connected with optional HTTP `429` failover.
- **Three small Rust binaries:** `zragy`, `zragy-hook`, and `zragy-mcp` compile strictly against `std` with no third-party crates.

<details>
<summary><strong>Proof from Antigravity engine log (0 Antigravity tokens on direct turns)</strong></summary>

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/zero-token-proof.png" alt="Antigravity transcript.jsonl log showing 0 Antigravity tokens on direct ZRagy turns vs Local Auto-Handoff" width="100%" />
</p>

- On direct turns (`0` Antigravity tokens), `zragy-hook` intercepts `PreInvocation`, calls Gemini Web, writes the reply into `metadata.user_markdown`, and returns `"terminationBehavior": "terminate"` before Antigravity calls its LLM (`model: null`, no `PLANNER_RESPONSE`).
- Local tokens are only spent on `@local` / Auto-Handoff turns (file edits, `git`, terminal commands) where `terminate` is `false`, or when calling `/zragy-veo` (via a `flash_lite` MCP call). The next plain message goes back to `0` local tokens.
</details>

## Install & Login

The `PreInvocation` hook plugin is built specifically for Antigravity Desktop and Antigravity ZR (Android). If you use another MCP client (Claude Desktop, Cursor, Windsurf), skip to [Standalone MCP](#standalone-mcp-mcpservers) inside the Developer Reference below.

### Antigravity Desktop (macOS, Linux, Windows)

1. Install the plugin:
   ```bash
   agy plugin install https://github.com/zamallrock/zragy
   ```
2. Run setup:
   - On **Windows**, run `/zragy-setup` once (or `scripts\zragy-setup.cmd`) to fetch `zragy-windows-x86_64.zip` and wire `hooks.json` / `mcp_config.json` to the native `.exe` binaries, then restart Antigravity Desktop.
   - On **macOS / Linux**, `scripts/zragy-run.sh` downloads the prebuilt binary on first run (or compiles locally if `cargo` is installed).
3. Sign in and verify: run `/zragy-login` to authenticate in an isolated per-account browser profile (loopback CDP, with `--headless=new` refresh and `/zragy-login /path/to/cookies.txt` fallback), then run `/zragy-status` to confirm your account and synced models. Repeat `/zragy-login` to add more personal accounts, switch via `zragy_account` or `~/.config/zragy/bin/zragy account use <email>`, and sign out with `/zragy-logout`.

### Antigravity ZR (Android)

The Android ARM64 package is published in [antigravity-android-zr-plugins](https://github.com/zamallrock/antigravity-android-zr-plugins):

1. Open **Plugins > Marketplace > Built for Antigravity ZR** and tap **Add** on **ZRagy** (precompiled ARM64, no root, no extra downloads).
2. Open **Settings > Application ZR > ZRagy (Gemini Web)** and tap **+ Add Gemini Web Account** to sign in with the built-in WebView (`0600` credential files, automatic model slash sync, optional `cookies.txt` import).
3. Tap an account row to switch (green dot = active, optional HTTP `429` failover). Turn on **Auto-enable on new chats** if you want ZRagy active on fresh chats (`initialNumSteps <= 3`; `/zragy-off` overrides it).

## How Chat & Auto-Handoff Work

Enable ZRagy once per chat with `/zragy` (`auto-best`) or a specific model such as `/zragy-neon`.

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/chat-handoff-desktop.png" alt="ZRagy Desktop Chat: Without Handoff vs With Auto-Handoff" width="100%" />
</p>

<p align="center">
  <img src="https://raw.githubusercontent.com/zamallrock/zragy/main/docs/images/chat-handoff-android.png" alt="ZRagy Android Chat: Without Handoff vs With Auto-Handoff" width="600" />
</p>

| Reply Indicator | Handled By | Quota Used | Relay State After |
| :--- | :--- | :--- | :--- |
| Ends with `> [ZRagy \| model \| /agent \| 0 Antigravity tokens]` | **Gemini Web** | Gemini Web (`0` Antigravity tokens) | Stays **ON** |
| Ends with `> [ZRagy \| banana \| mcp]` or `> [ZRagy \| veo \| mcp]` | **Gemini Web (MCP)** | Gemini Web media quota + `flash_lite` MCP call | Stays **ON** |
| No footer + local tools (`@local` / file paths / Auto-Handoff) | **Antigravity Local** | Antigravity | Stays **ON** (next plain chat returns to Gemini Web) |
| No footer after `/zragy-off` | **Antigravity Local** | Antigravity | **OFF** (stays local until `/zragy` is turned on again) |

## Slash Commands & Storage

### Core Relay & Account Commands

| Command | Action |
| :--- | :--- |
| `/zragy-setup` | **Desktop Windows only.** Download `zragy-windows-x86_64.zip` and point hooks/MCP at the `.exe` binaries. |
| `/zragy-login` | **Desktop only.** Sign in via isolated browser profile (or `cookies.txt` path) and sync models. |
| `/zragy` | Turn on Gemini Web relay with `auto-best` (highest tier on the active account). |
| `/zragy-<slug>` | Account-specific model command (e.g. `auto`, `helium`, `neon`, `carbon`, `deep-think`, `ultra`). Stale slugs are removed on account switch. |
| `@local <prompt>` | Run a single prompt on Antigravity Local while keeping the relay ON. |
| `/zragy-status` | Show ON/OFF state, `Direct 0-token`, model, active account, `/agent` support, last transport, daily count, thread binding, and unsynced delta (0 local tokens). |
| `/zragy-doctor [--network]` | Run local diagnostics (manifest, hooks, MCP, binaries, permissions, context budget) at 0 local tokens; pass `--network` to check live auth. CLI also supports `--json`. |
| `/zragy-off` | Turn off the relay and go back to local Antigravity (keeps the bound Gemini Web thread). |
| `/zragy-reset` | Drop the bound Gemini Web thread ID and advance `last_synced_step_index` to start fresh (0 local tokens). |
| `/zragy-logout` | **Desktop only.** Sign out the active account (or `<email>` / `all`), delete its browser profile, fall back to another account if present, and resync models. |

### Optional Media Commands

These only run when you explicitly invoke them:

- `/zragy-banana`: image generation or editing on Gemini Web (`FEATURE_MODE_IMAGE_GENERATION = 14`, direct 0-token inline preview).
- `/zragy-veo`: `720p` MP4 video generation on Gemini Web (`FEATURE_MODE_VIDEO_GENERATION = 11`, inline poster + preview link). In the CLI, both `zragy veo` and `zragy video` work.
- `/zragy save` (`1..N` or `all`): copy cached preview media from `~/.config/zragy/cache/previews/` to `Pictures/ZRagy/` or `Movies/ZRagy/` (0 local tokens).

### Storage Paths

| Data | Desktop Path | Android Path |
| :--- | :--- | :--- |
| Config, accounts, relay bindings | `~/.config/zragy/` | `$HOME/.config/zragy/` |
| Desktop browser profiles | `~/.config/zragy/profiles/<email>/` | N/A (Android uses WebView) |
| Optional preview cache (max 40 files) | `~/.config/zragy/cache/previews/` | `$HOME/.config/zragy/cache/previews/` |
| Saved images (`/zragy save`) | `~/Pictures/ZRagy/` | `/storage/emulated/0/Pictures/ZRagy/` |
| Saved videos (`/zragy save`) | `~/Movies/ZRagy/` | `/storage/emulated/0/Movies/ZRagy/` |

## Security & Troubleshooting

- **Outbound secret redaction:** Before syncing `prior_context` or `local_context` to Gemini Web, `zragy-hook` strips PEM private key blocks, prefixed tokens (`ghp_`, `AIza`, `ya29.`, `sk-`, `Bearer`), Google session cookies, and sensitive `key=value` pairs.
- **Strict cross-account isolation:** Switching accounts (manually or via HTTP `429` failover) opens a fresh thread on the target account without carrying context or history from the previous account.
- **Upload & download guards:** `upload_file` resolves symlinks and blocks sensitive Unix and Windows files (`.env*`, `.netrc`, `_netrc`, `.git-credentials`, `.npmrc`, `.pypirc`, `hosts.yml`, `cookies*`, `Login Data`, `Local State`, `NTUSER.DAT`, `keychain.db`, `.gemini/config/config.json`, `.docker/config.json`, `.cargo/credentials*`, `credentials*`, `secrets.*`, `service-account.json`, `token.json`, `.keystore`, `.jks`, `.p12`, `.pfx`, `.p8`, `.pem`, `.key`, `.ovpn`, `.pass`, `.kdbx`, plus `~/.config/zragy/`, `~/.ssh/`, and `~/.keys/`). Media downloads allow only verified `https://` Google hosts with HTTPS-only redirects (`max-redirs = 5`) and minimal cookies.
- **Credentials & Gemini Web history:** Config directories use `0700` and files `0600` (atomic writes, symlink checks). Cookies go to `curl` only via stdin (`--config -`), and sessions refresh via `RotateCookies`. Prompts and files sent while ZRagy is active live in your Google account's Gemini Web history (`https://gemini.google.com/app`), so keep secrets out of prompts and never commit `~/.config/zragy/accounts/`. Read the [Disclaimer](#disclaimer) before use.
- **Common fixes:**
  - *Model slugs do not match the active account:* Run `zragy sync` or `zragy sync-skills` (or tap the account row in Android Settings).
  - *Generic HTTP 200 error reply from Gemini Web:* ZRagy retries once automatically (routing image prompts to Nano Banana 3 without replacing your bound text thread, or falling back to `/app`).
  - *Expired session or HTTP 403:* Sign in again via `/zragy-login` (Desktop) or WebView (Android), or run `zragy refresh-cookies`.
  - *Veo job stays `pending`:* Run `zragy veo-fetch <conversation_id>` (or call `zragy_generate_video` with `conversation_id`).
  - *Auto-enable fired on the wrong chat:* Run `/zragy-off` in that chat (sets `explicit_off = true`) or disable Auto-enable in Settings.

<details>
<summary><strong>Developer Reference: Binaries, 9 MCP Tools, CLI & Build from Source</strong></summary>

### Architecture & Binaries

| Binary | Role |
| :--- | :--- |
| `zragy` | CLI for status, doctor, model/skill sync, chat, history, config, accounts, and media helpers. |
| `zragy-hook` | `PreInvocation` hook (`180s` timeout) emitting strict protojson with `invocationNum == 0` debouncing, subagent/wakeup guards, direct 0-token relay (`ZRAGY_HOOK_DIRECT=0` disables direct mode), Auto-Handoff, delta sync, and local commands. |
| `zragy-mcp` | JSON-RPC 2.0 MCP stdio server exposing 9 tools. |

### MCP Tools (9)

| Tool | Purpose |
| :--- | :--- |
| `zragy_relay_chat` | Chat, web search, or multimodal uploads (`files: [...]`) with optional `feature_mode` and `429` failover. |
| `zragy_history` | List (`list`), read (`read`), or bind (`bind`) Gemini Web `c_xxx` conversations. |
| `zragy_model` | List (`list`), set default (`set`), or sync models and dynamic slash skills (`sync`). |
| `zragy_account` | List (`list`), switch (`use`), remove (`remove`), or sign in on Desktop (`login`, optional `cookies_path`). |
| `zragy_status` | Return session status JSON (set `doctor: true` and optional `network: true` for diagnostics). |
| `zragy_task_start` | Run a standalone Gemini Web query without changing active chat relay state. |
| `zragy_task_status` | Inspect binding metadata for a standalone session key. |
| `zragy_generate_image` | Optional Nano Banana 3 image generation/editing (`prompt`, `aspect_ratio`, `files`, `session_key`). |
| `zragy_generate_video` | Optional Google Veo video generation (`prompt`, `files`, `conversation_id`, `wait_secs`). |

### Standalone MCP (`mcpServers`)

Antigravity wires `mcp_config.json` automatically during `agy plugin install`. To use `zragy-mcp` from Claude Desktop, Cursor, Windsurf, or a custom stdio MCP host, sign in once with `zragy login` and point your config at the native binary (or a container built from the root `Dockerfile`):

```json
{
  "mcpServers": {
    "zragy": {
      "command": "/path/to/zragy-mcp",
      "args": []
    }
  }
}
```

Optional environment variables: `ZRAGY_HOME` (override `~/.config/zragy`), `ZRAGY_BROWSER` (custom Chromium binary for Desktop login), `ZRAGY_MEDIA_DIR` / `ZRAGY_VIDEO_DIR` (custom save folders), and `ZRAGY_HOOK_DIRECT=0` (turn off direct 0-token hook mode inside Antigravity).

### CLI Reference

```bash
zragy version
zragy status
zragy doctor [--network] [--json]
zragy login
zragy login --cookies /path/to/cookies.txt --email you@gmail.com
zragy logout [<email>|all]
zragy refresh-cookies
zragy sync
zragy sync-skills

# Chat and file analysis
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
zragy veo "Purple neon logo slowly rotating in space"   # alias: zragy video
zragy veo-fetch c_xxxxxxxxxxxxxxxx --wait 60
zragy save latest all
```

### Build from Source

Requires Rust (`rustc` / `cargo`), Python 3, and `curl`. No external crates.

```bash
git clone https://github.com/zamallrock/zragy.git
cd zragy
# On Android where /storage/emulated/0 is noexec:
# export CARGO_TARGET_DIR="$PREFIX/tmp/zragy-target"
cargo test && cargo build --release && python3 pack_plugin.py
```

Pass `--stage dist/zragy-plugin` to `pack_plugin.py` for offline `agy plugin install ./dist/zragy-plugin`.

</details>

## Glama MCP Listing

<a href="https://glama.ai/mcp/servers/zamallrock/zragy">
  <img width="380" height="200" src="https://glama.ai/mcp/servers/zamallrock/zragy/badge" alt="ZRagy MCP server" />
</a>

Inspect tool schemas, live quality checks, and server metadata on [Glama](https://glama.ai/mcp/servers/zamallrock/zragy).

## Disclaimer

<details>
<summary><strong>Read Disclaimer (Unofficial Project, Local Execution, ToS &amp; Warranty)</strong></summary>

- **Unofficial independent project:** ZRagy is an independent, unofficial open-source community project. It is not affiliated with, endorsed by, or sponsored by Google. "Google" and "Gemini" are trademarks of Google LLC.
- **Local-only execution:** ZRagy runs strictly locally on your own device using your own signed-in Gemini Web session. It is not a hosted proxy, cloud relay, or reselling service.
- **Standard Antigravity extension scope:** ZRagy integrates strictly through standard Antigravity extension interfaces (`hooks`, `plugins`, `skills`, and `MCP`). It does not read or reuse Antigravity OAuth tokens, proxy Antigravity models externally, or modify the official Antigravity runtime.
- **Terms of Service & compatibility risk:** Because ZRagy interacts with the unofficial Gemini Web interface rather than the official Gemini API, upstream changes may break compatibility at any time. You are solely responsible for complying with Google's Terms of Service and accept any risk of rate limits, verification challenges, or account restrictions.
- **No warranty:** This software is provided "as is", without warranty of any kind, under the [Apache License 2.0](LICENSE).

</details>

## License

Copyright 2026 zamallrock. Licensed under the [Apache License 2.0](LICENSE).
