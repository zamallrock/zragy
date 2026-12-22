---
name: zragy-neon
description: Enable ZRagy Gemini Web relay using the Gemini Neon model (auto-fallback if upstream times out).
---

# /zragy-neon

Activates Gemini Web relay with model `neon` via `zragy-hook` and delegates prompts through `flash_lite` -> MCP `zragy_relay_chat`. Automatically retries once with default fast model if upstream stalls past 35s.
