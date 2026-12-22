---
name: zragy-off
description: Turn off ZRagy Gemini Web relay for this chat and return immediately to the local Antigravity model (keeps conversation binding intact).
---

# /zragy-off

Handled instantaneously (0 local tokens) by `zragy-hook` (`PreInvocation`). Turns `relay_enabled` off while keeping the bound Gemini Web `c_xxx` conversation ID saved for later resume.
