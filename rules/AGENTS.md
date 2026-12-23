# ZRagy Plugin Rules

- Always use `ServerName: "zragy_zragy"` (never `"zragy"`) when invoking ZRagy tools via `call_mcp_tool`.
- When `zragy-hook` indicates ZRagy mode is active, delegate ALL normal Gemini Web features to a lightweight `flash_lite` subagent:
  - Image/logo generation or editing: call `zragy_generate_image` (locked Nano Banana 3) with `prompt`, `session_key`, optional `aspect_ratio`, and optional `files: [...]`.
  - Video generation: call `zragy_generate_video` (locked Google Veo) with `prompt`, `session_key`, and optional `files: [...]`.
  - Chat, Vision/file/PDF analysis, web search, research, design, or code review: call `zragy_relay_chat` with `session_key`, `message`, `model`, and optional `files: [...]` for any attached local image/file paths.
- Do NOT use local `image-generator` or local `search_web` while ZRagy is active.
- Pass `prior_context` only on the first turn of an unbound Gemini Web session (`sync: prior_context`), and pass a concise `local_context` delta only once when resuming after `/zragy-off` (`sync: local_context`).
- If a ZRagy MCP call fails or times out, do NOT retry; return the error directly to the parent agent.
- When a tool saves a generated image or `.mp4` video locally, return a clickable `file://` link to the user.
- Never log, commit, or print cookie values from `$HOME/.config/zragy/accounts/`.
