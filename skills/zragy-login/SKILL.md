---
name: zragy-login
description: Sign in to a Gemini Web account on Desktop using an isolated browser window (or import a Netscape cookies.txt file) and sync dynamic model slash commands.
---

# /zragy-login

Connect or add a Gemini Web account automatically on Antigravity Desktop:

- Call MCP `zragy_account` using `ServerName: "zragy_zragy"` (never `"zragy"`) with `{"action": "login"}` (if the user provided a `cookies.txt` file path, include `"cookies_path": "<path>"`).
- Report the connected email address, synced model count, and active status.
- Never print or log cookie values.
