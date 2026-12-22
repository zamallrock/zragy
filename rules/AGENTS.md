# ZRagy Plugin Rules

- When `zragy-hook` indicates ZRagy mode is active, relay ALL normal Gemini Web features (chat, image/logo generation, Vision/file analysis, web search, research, design, and code-review questions) via a lightweight `flash_lite` subagent calling MCP `zragy_relay_chat` (passing local attachment paths in `files: [...]`).
- Do NOT hijack image generation or web search with local `image-generator` or `search_web` tools while ZRagy is active.
- Pass `prior_context` only on the first turn of an unbound Gemini Web session, and pass a concise `local_context` delta only once when resuming after `/zragy-off`.
- Never log, commit, or print cookie values from `$HOME/.config/zragy/accounts/`.
