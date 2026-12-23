# ZRagy Plugin Rules

- Always use `ServerName: "zragy_zragy"` (never `"zragy"`) when invoking ZRagy tools via `call_mcp_tool`.
- When `zragy-hook` indicates ZRagy mode is active, relay ALL normal Gemini Web features via a lightweight `flash_lite` subagent: use MCP `zragy_generate_image` (locked Nano Banana 3) for image/logo generation and editing, MCP `zragy_generate_video` (locked Google Veo) for video generation, and MCP `zragy_relay_chat` (passing local attachment paths in `files: [...]`) for chat, Vision/file analysis, web search, research, design, and code-review questions.
- Do NOT hijack image generation or web search with local `image-generator` or `search_web` tools while ZRagy is active.
- Pass `prior_context` only on the first turn of an unbound Gemini Web session, and pass a concise `local_context` delta only once when resuming after `/zragy-off`.
- Never log, commit, or print cookie values from `$HOME/.config/zragy/accounts/`.
