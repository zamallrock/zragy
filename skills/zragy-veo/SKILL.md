---
name: zragy-veo
description: Lock Gemini Web to Google Veo (FEATURE_MODE_VIDEO_GENERATION = 11) for text-to-video and image-to-video generation using Gemini Web quota.
---

# /zragy-veo

Lock this conversation to **Google Veo** (`FEATURE_MODE_VIDEO_GENERATION = 11`) via MCP `zragy_generate_video` (alias `/zragy-video` also works):

- Call via a lightweight `flash_lite` subagent using `ServerName: "zragy_zragy"` (never `"zragy"`): `zragy_generate_video` with `prompt`, optional `files: ["<ref_image_path>"]` for image-to-video, optional `conversation_id` to check/download a previously started Veo job, optional `wait_secs` (default `180`), and `session_key`.
- Preserve the inline poster preview (`![Veo Video Preview](file:///...)`) and clickable preview `.mp4` link from `~/.config/zragy/cache/previews/`; tell the user they can save to `Movies/ZRagy/` using `/zragy save`.
