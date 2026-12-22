---
name: zragy
description: Route research, planning, and second-opinion review to Gemini Web quota with 1-to-1 conversation binding and automatic multi-account 429 failover.
---

# ZRagy Commands

- `/zragy` — Enable Gemini Web relay for this conversation using `auto-best`.
- `/zragy-<slug>` — Enable relay with a specific synced model (for example `/zragy-helium`, `/zragy-neon`, `/zragy-carbon`).
- `/zragy-off` — Turn off relay and return immediately to the local Antigravity model (keeps the bound Gemini Web conversation ID intact).
- `/zragy status` — Show ON/OFF status, active account email, model, local daily request count, and binding state.
- `/zragy reset` — Clear the bound Gemini Web conversation ID and start fresh in this chat.

When relay mode is enabled, delegate the user prompt to a lightweight `flash_lite` subagent calling MCP `zragy_relay_chat` with `session_key`, `message`, `model`, and optional `prior_context` (first turn only) or `local_context` (delta after `/zragy-off` resume).
