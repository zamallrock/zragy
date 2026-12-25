---
name: zragy
description: Route chat, image generation, multimodal Vision/file analysis, web search, and history to Gemini Web quota with 1-to-1 conversation binding and automatic multi-account 429 failover.
---

# ZRagy Commands

- `/zragy` — Enable Gemini Web relay for this conversation using `auto-best`.
- `/zragy-login` — Sign in to a Gemini Web account automatically on Desktop (opens an isolated Chromium/Chrome/Edge/Brave window, or pass a `cookies.txt` path as fallback).
- `/zragy-banana` — Lock Gemini Web to **Nano Banana 3** (`FEATURE_MODE_IMAGE_GENERATION = 14`) for direct 0-token image generation and editing (preview-first; save via `/zragy save`).
- `/zragy-veo` (alias `/zragy-video`) — Lock Gemini Web to **Google Veo** (`FEATURE_MODE_VIDEO_GENERATION = 11`) for text-to-video and image-to-video generation via MCP `zragy_generate_video` (preview-first; save via `/zragy save`).
- `/zragy save` — Save the latest preview image(s) to `Pictures/ZRagy/` or video to `Movies/ZRagy/` (0 local tokens; supports `/zragy save 1..N` and `/zragy save all`).
- `/zragy-<slug>` — Enable relay with a specific synced model (generated dynamically from the currently active account's models, including Free, Pro, and Ultra models such as `carbon`, `deep-think`, `ultra`, and localized model slugs).
- `/zragy-off` — Turn off relay and return immediately to the local Antigravity model (keeps the bound Gemini Web conversation ID intact).
- `/zragy status` — Show ON/OFF status, active account email, model, local daily request count, and binding state.
- `/zragy reset` — Clear the bound Gemini Web conversation ID and start fresh in this chat.

When relay mode is enabled, delegate ALL normal Gemini features to a lightweight `flash_lite` subagent using `ServerName: "zragy_zragy"` (never `"zragy"`): call MCP `zragy_generate_image` (locked Nano Banana 3) for image/logo generation or editing, call MCP `zragy_generate_video` (locked Google Veo) for video generation, and call MCP `zragy_relay_chat` with `session_key`, `message`, `model`, optional `files: ["<path>"]`, optional `prior_context` (first turn only), or `local_context` (delta after `/zragy-off` resume) for chat/Vision/web search/docs. Do NOT use local `image-generator` or local `search_web` while ZRagy is active. Use MCP `zragy_history` (`list`, `read`, `bind`) to browse or attach existing Gemini Web app conversations.
