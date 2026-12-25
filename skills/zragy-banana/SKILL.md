---
name: zragy-banana
description: Lock Gemini Web to Nano Banana 3 (FEATURE_MODE_IMAGE_GENERATION = 14) for image generation and editing using Gemini Web quota.
---

# /zragy-banana

Lock this conversation to **Gemini Web Nano Banana 3** (`FEATURE_MODE_IMAGE_GENERATION = 14`):

- Direct mode handles `/zragy-banana` prompts with 0 Antigravity tokens and shows inline previews (`![Gemini Preview](file:///...)`) from the internal auto-pruned cache (`~/.config/zragy/cache/previews/`).
- If delegated to MCP, call via a lightweight `flash_lite` subagent using `ServerName: "zragy_zragy"` (never `"zragy"`): `zragy_generate_image` with `prompt`, optional `aspect_ratio` (`"1:1"`, `"16:9"`, `"9:16"`, `"4:3"`, `"3:4"`), optional `files: ["<ref_image_path>"]` for image-to-image editing, and `session_key`.
- Do NOT use local `image-generator`.
- Preserve the inline `![...](file:///...)` preview markdown and tell the user they can save to `Pictures/ZRagy/` using `/zragy save`.
