---
name: zragy-setup
description: One-time Desktop setup for ZRagy (especially Windows without sh/Git Bash on PATH). Downloads native binaries and configures hooks.json and mcp_config.json automatically.
---

# /zragy-setup

Run the one-time setup for the installed ZRagy plugin on **Antigravity Desktop**:

- **Windows:** Execute `scripts\zragy-setup.cmd` inside the ZRagy plugin directory. It downloads `zragy-windows-x86_64.zip` into `%USERPROFILE%\.config\zragy\bin\` and rewrites `hooks.json` and `mcp_config.json` to invoke `zragy-hook.exe` and `zragy-mcp.exe` directly (no `sh` or `PATH` edits required).
- **macOS / Linux:** Execute `sh ./scripts/zragy-run.sh --bootstrap` inside the ZRagy plugin directory.
- After setup finishes, tell the user to restart Antigravity Desktop once, then run `/zragy-status` or `/zragy-login`.
