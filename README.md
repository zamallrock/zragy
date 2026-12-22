# ZRagy

Clean-room Pure Rust (`std`-only, Apache-2.0) plugin connecting Gemini Web quota to **Antigravity ZR (Android, no root)** and **Antigravity Desktop**.

## Components
- `zragy` — CLI (`status`, `sync`, `chat`, `config`, `account list|use|remove|import-cookies`).
- `zragy-hook` — `PreInvocation` hook enforcing strict `PreInvocationHookResult` protojson, `invocationNum == 0` debouncing, 0-token local control commands (`/zragy-off`, `/zragy status`, `/zragy reset`), and local-execution handoff warnings.
- `zragy-mcp` — JSON-RPC 2.0 MCP stdio server (`zragy_relay_chat`, `zragy_model`, `zragy_account`, `zragy_status`, `zragy_task_start`, `zragy_task_status`).

## Security
- Zero external crates.
- All account slots and relay bindings stored under `$HOME/.config/zragy/` (`0700` dirs, `0600` files).
- Cookies are passed to `curl` exclusively via `--config -` on stdin so they never appear in process arguments.
