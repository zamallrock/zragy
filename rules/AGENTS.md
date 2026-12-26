# ZRagy Plugin Rules

- Always use `ServerName: "zragy_zragy"` (never `"zragy"`) when invoking ZRagy tools via `call_mcp_tool`.
- Normal text chat and `/zragy-banana` run directly inside `zragy-hook` (0 Antigravity tokens, 1-to-1 binding preserved) when a ready Gemini Web account is connected (`ZRAGY_HOOK_DIRECT=0` disables direct mode). Explicit local requests (`@local`, file paths, `git`, `cargo`) pass straight through to Antigravity immediately, and casual local action requests can trigger AI Auto-Handoff (`[[ZRAGY_HANDOFF_LOCAL]]`) so Antigravity executes the same turn while keeping relay ON.
- When `zragy-hook` delegates to the host model (Google Veo or direct-mode fallback), the host model MUST NOT answer directly. Delegate to a lightweight `flash_lite` subagent:
  - Image/logo generation or editing: call `zragy_generate_image` (locked Nano Banana 3) with `prompt`, `session_key`, optional `aspect_ratio`, and optional `files: [...]`.
  - Video generation: call `zragy_generate_video` (locked Google Veo) with `prompt`, `session_key`, and optional `files: [...]`.
  - Chat, Vision/file/PDF analysis, web search, research, design, or code review: call `zragy_relay_chat` with `session_key`, `message`, `model`, and optional `files: [...]` for any attached local image/file paths.
- Gemini Web `/agent` (GraphQL) is automatically used for text turns (and extracts generated image previews) when the active account supports it, with automatic fallback to `/app` for Nano Banana 3, Google Veo, file uploads, and non-agent accounts.
- Do NOT use local `image-generator` or local `search_web` while ZRagy is active.
- Pass `prior_context` only on the first turn of an unbound Gemini Web session (`sync: prior_context`), and pass a concise `local_context` delta only once when resuming after `/zragy-off` (`sync: local_context`).
- If a ZRagy MCP call fails or times out, do NOT retry; return the error directly to the parent agent.
- Generated images and Veo videos are cached in `~/.config/zragy/cache/previews/` (preview-first; NOT auto-saved to Gallery). Preserve inline `![...](file:///...)` preview markdown, clickable `file://` links, and the trailing `> [ZRagy | ...]` footer line returned by tools; users save to `Pictures/ZRagy/` or `Movies/ZRagy/` via `/zragy save`.
- Never log, commit, or print cookie values from `$HOME/.config/zragy/accounts/`.
