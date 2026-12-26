// Clean-room JSON-RPC 2.0 MCP stdio server for ZRagy (zero external crates).

use crate::desktop_login::{desktop_browser_login, import_cookies_and_sync};
use crate::gemini_client::{
    ensure_fresh_account_cookie, list_remote_chats, parse_feature_mode, pick_model,
    poll_and_download_video_to, read_remote_chat, send_chat_auto, start_video_generation,
    sync_models, ClientError, GeneratedImage, VideoGenerationResult, FEATURE_MODE_NANO_BANANA,
};
use crate::hook_logic::format_preview_images_markdown;
use crate::json::{obj, parse_json, JsonValue};
use crate::storage::{
    load_accounts, load_config, load_relay, mark_rate_limited_429, now_ms, path_to_file_uri,
    pick_ready_account, preview_cache_dir, record_usage, remove_account, save_config, save_relay,
    sync_dynamic_model_skills, zragy_home,
};
use std::io::{self, BufRead, Write};
use std::path::Path;

const COOLDOWN_429_MS: u64 = 5 * 60 * 1000;

pub fn format_mcp_footer(model: &str) -> String {
    format!("\n\n> [ZRagy | {} | mcp]", model)
}

pub fn format_banana_mcp_output(reply_text: &str, images: &[GeneratedImage]) -> String {
    let mut out_text = reply_text.to_string();
    out_text.push_str(&format_preview_images_markdown(images));
    out_text.push_str(&format_mcp_footer("banana"));
    out_text
}

pub fn format_veo_pending_output(message: &str, conversation_id: &str) -> String {
    format!(
        "{}\n- conversation_id: `{}`\n- status: `pending`{}",
        message,
        conversation_id,
        format_mcp_footer("veo")
    )
}

pub fn format_veo_poll_output(res: &VideoGenerationResult) -> String {
    if let Some(ref sp) = res.saved_path {
        let mp4_uri = path_to_file_uri(sp);
        let size_mb = std::fs::metadata(sp)
            .map(|m| m.len() as f64 / (1024.0 * 1024.0))
            .unwrap_or(0.0);
        let mut out = res.message.clone();
        if let Some(ref tp) = res.thumbnail_path {
            let thumb_uri = path_to_file_uri(tp);
            out.push_str(&format!("\n\n![Veo Video Preview]({})", thumb_uri));
        }
        out.push_str(&format!(
            "\n\n- [Putar Preview Video ({:.2} MB)]({})\n> Simpan ke Galeri (`Movies/ZRagy`): ketik `/zragy save`\n- conversation_id: `{}`{}",
            size_mb,
            mp4_uri,
            res.conversation_id,
            format_mcp_footer("veo")
        ));
        return out;
    }
    format!(
        "{}\n- status: `{}`\n- conversation_id: `{}`{}",
        res.message,
        res.status,
        res.conversation_id,
        format_mcp_footer("veo")
    )
}

fn tool_def(name: &str, description: &str, properties: JsonValue, required: Vec<&str>) -> JsonValue {
    obj(vec![
        ("name", JsonValue::String(name.to_string())),
        ("description", JsonValue::String(description.to_string())),
        (
            "inputSchema",
            obj(vec![
                ("type", JsonValue::String("object".to_string())),
                ("properties", properties),
                (
                    "required",
                    JsonValue::Array(
                        required
                            .into_iter()
                            .map(|r| JsonValue::String(r.to_string()))
                            .collect(),
                    ),
                ),
            ]),
        ),
    ])
}

fn list_tools_result() -> JsonValue {
    obj(vec![(
        "tools",
        JsonValue::Array(vec![
            tool_def(
                "zragy_relay_chat",
                "Relay a prompt (text, image generation, web search, or multimodal Vision/file analysis) to the bound Gemini Web conversation (1-to-1 with Antigravity conversationId), with optional prior_context/local_context sync and automatic 429 failover.",
                obj(vec![
                    ("session_key", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("message", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("model", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    (
                        "effort",
                        obj(vec![
                            ("type", JsonValue::String("string".to_string())),
                            (
                                "description",
                                JsonValue::String(
                                    "Optional thinking effort for Gemini /agent: auto, low, medium, high, or max.".to_string(),
                                ),
                            ),
                        ]),
                    ),
                    (
                        "transport",
                        obj(vec![
                            ("type", JsonValue::String("string".to_string())),
                            (
                                "description",
                                JsonValue::String(
                                    "Optional transport override: auto (default, /agent with /app fallback), agent, or app.".to_string(),
                                ),
                            ),
                        ]),
                    ),
                    (
                        "feature_mode",
                        obj(vec![
                            ("type", JsonValue::String("string".to_string())),
                            (
                                "description",
                                JsonValue::String(
                                    "Optional Gemini Web tool lock: banana/image (14, Nano Banana 3), deep_research (1), canvas (2), learning (24).".to_string(),
                                ),
                            ),
                        ]),
                    ),
                    (
                        "files",
                        obj(vec![
                            ("type", JsonValue::String("array".to_string())),
                            ("items", obj(vec![("type", JsonValue::String("string".to_string()))])),
                            (
                                "description",
                                JsonValue::String(
                                    "Optional local file or image paths (PNG, JPG, PDF, code, text) to upload to Gemini Web for Vision/document analysis.".to_string(),
                                ),
                            ),
                        ]),
                    ),
                    ("prior_context", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("local_context", obj(vec![("type", JsonValue::String("string".to_string()))])),
                ]),
                vec!["session_key", "message"],
            ),
            tool_def(
                "zragy_model",
                "List available Gemini Web models from synced account metadata or set the default model.",
                obj(vec![
                    ("action", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("model", obj(vec![("type", JsonValue::String("string".to_string()))])),
                ]),
                vec![],
            ),
            tool_def(
                "zragy_account",
                "List, switch, remove, or log in to connected Gemini Web accounts (action: list, use, remove, login). On Desktop, action=login opens an isolated Chromium/Chrome/Edge/Brave window to sign in automatically, or imports a Netscape cookies.txt when cookies_path is provided.",
                obj(vec![
                    ("action", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("id_or_email", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("cookies_path", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("timeout_secs", obj(vec![("type", JsonValue::String("number".to_string()))])),
                ]),
                vec![],
            ),
            tool_def(
                "zragy_status",
                "Show current ZRagy relay status, active account email, model, and local daily request counter.",
                obj(vec![(
                    "session_key",
                    obj(vec![("type", JsonValue::String("string".to_string()))]),
                )]),
                vec![],
            ),
            tool_def(
                "zragy_task_start",
                "Start a standalone Gemini Web query (supports images/files) without toggling the active chat relay.",
                obj(vec![
                    ("message", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    (
                        "session_key",
                        obj(vec![
                            ("type", JsonValue::String("string".to_string())),
                            (
                                "description",
                                JsonValue::String(
                                    "Optional custom session key to inspect later with zragy_task_status.".to_string(),
                                ),
                            ),
                        ]),
                    ),
                    ("model", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("effort", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("transport", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    (
                        "files",
                        obj(vec![
                            ("type", JsonValue::String("array".to_string())),
                            ("items", obj(vec![("type", JsonValue::String("string".to_string()))])),
                        ]),
                    ),
                ]),
                vec!["message"],
            ),
            tool_def(
                "zragy_task_status",
                "Check status of a standalone ZRagy session key.",
                obj(vec![(
                    "session_key",
                    obj(vec![("type", JsonValue::String("string".to_string()))]),
                )]),
                vec!["session_key"],
            ),
            tool_def(
                "zragy_generate_image",
                "Generate or edit images directly with Gemini Web Nano Banana 3 (locked FEATURE_MODE_IMAGE_GENERATION = 14) using Gemini Web quota. Preview-first: caches images in ~/.config/zragy/cache/previews/ (max 40 files) and returns file:// links; users save to Pictures/ZRagy/ via /zragy save.",
                obj(vec![
                    (
                        "prompt",
                        obj(vec![
                            ("type", JsonValue::String("string".to_string())),
                            (
                                "description",
                                JsonValue::String("Image description or edit instruction.".to_string()),
                            ),
                        ]),
                    ),
                    (
                        "aspect_ratio",
                        obj(vec![
                            ("type", JsonValue::String("string".to_string())),
                            (
                                "description",
                                JsonValue::String(
                                    "Optional aspect ratio: 1:1, 16:9, 9:16, 4:3, or 3:4.".to_string(),
                                ),
                            ),
                        ]),
                    ),
                    (
                        "files",
                        obj(vec![
                            ("type", JsonValue::String("array".to_string())),
                            ("items", obj(vec![("type", JsonValue::String("string".to_string()))])),
                            (
                                "description",
                                JsonValue::String(
                                    "Optional local reference image paths for Nano Banana image-to-image editing.".to_string(),
                                ),
                            ),
                        ]),
                    ),
                    ("session_key", obj(vec![("type", JsonValue::String("string".to_string()))])),
                ]),
                vec!["prompt"],
            ),
            tool_def(
                "zragy_generate_video",
                "Generate a video with Google Veo on Gemini Web (locked FEATURE_MODE_VIDEO_GENERATION = 11, supports text-to-video and image-to-video via files), poll until ready, and cache the .mp4 preview in ~/.config/zragy/cache/previews/ (max 40 files; users save to Movies/ZRagy/ via /zragy save). Also accepts conversation_id to check/download a previously started Veo job.",
                obj(vec![
                    (
                        "prompt",
                        obj(vec![
                            ("type", JsonValue::String("string".to_string())),
                            (
                                "description",
                                JsonValue::String("Video description to generate with Google Veo.".to_string()),
                            ),
                        ]),
                    ),
                    (
                        "files",
                        obj(vec![
                            ("type", JsonValue::String("array".to_string())),
                            ("items", obj(vec![("type", JsonValue::String("string".to_string()))])),
                            (
                                "description",
                                JsonValue::String(
                                    "Optional local reference image path(s) for Veo image-to-video.".to_string(),
                                ),
                            ),
                        ]),
                    ),
                    (
                        "conversation_id",
                        obj(vec![
                            ("type", JsonValue::String("string".to_string())),
                            (
                                "description",
                                JsonValue::String(
                                    "Optional existing Gemini Web c_xxx conversation ID to poll/download a previously started Veo video.".to_string(),
                                ),
                            ),
                        ]),
                    ),
                    (
                        "wait_secs",
                        obj(vec![
                            ("type", JsonValue::String("number".to_string())),
                            (
                                "description",
                                JsonValue::String(
                                    "Maximum seconds to poll for Veo rendering completion (default 180).".to_string(),
                                ),
                            ),
                        ]),
                    ),
                    ("session_key", obj(vec![("type", JsonValue::String("string".to_string()))])),
                ]),
                vec![],
            ),
            tool_def(
                "zragy_history",
                "List recent Gemini Web conversations, read a conversation by c_xxx ID, or bind the current Antigravity session to an existing Gemini Web conversation.",
                obj(vec![
                    ("action", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("conversation_id", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("session_key", obj(vec![("type", JsonValue::String("string".to_string()))])),
                    ("limit", obj(vec![("type", JsonValue::String("number".to_string()))])),
                ]),
                vec![],
            ),
        ]),
    )])
}

fn text_result(text: &str, is_error: bool) -> JsonValue {
    obj(vec![
        (
            "content",
            JsonValue::Array(vec![obj(vec![
                ("type", JsonValue::String("text".to_string())),
                ("text", JsonValue::String(text.to_string())),
            ])]),
        ),
        ("isError", JsonValue::Bool(is_error)),
    ])
}

fn call_tool(base: &Path, name: &str, args: &JsonValue) -> JsonValue {
    match name {
        "zragy_status" => {
            let session_key = args
                .get("session_key")
                .and_then(|v| v.as_str())
                .unwrap_or("default");
            let cfg = load_config(base);
            let relay = load_relay(base, session_key, &cfg.default_model);
            let accounts = load_accounts(base);
            let now = now_ms();
            let active = pick_ready_account(&accounts, &cfg.active_account_id, now);
            let summary = obj(vec![
                ("relay_enabled", JsonValue::Bool(relay.relay_enabled)),
                ("model", JsonValue::String(relay.model)),
                ("effort", JsonValue::String(relay.effort)),
                ("transport", JsonValue::String(relay.last_transport)),
                ("gemini_conversation_id", JsonValue::String(relay.gemini_conversation_id)),
                ("dirty_since_off", JsonValue::Bool(relay.dirty_since_off)),
                ("accounts_total", JsonValue::Number(accounts.len() as f64)),
                (
                    "active_email",
                    JsonValue::String(active.map(|a| a.email.clone()).unwrap_or_default()),
                ),
                (
                    "agent_supported",
                    JsonValue::Bool(active.map(|a| a.agent_supported).unwrap_or(false)),
                ),
                (
                    "requests_today",
                    JsonValue::Number(active.map(|a| a.requests_today as f64).unwrap_or(0.0)),
                ),
            ]);
            text_result(&summary.to_json_pretty(), false)
        }
        "zragy_account" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("list");
            let mut cfg = load_config(base);
            let accounts = load_accounts(base);
            let now = now_ms();
            match action {
                "list" => {
                    let items = accounts
                        .iter()
                        .map(|a| {
                            let status = if a.cooldown_until_ms > now {
                                "cooldown_429"
                            } else if a.id == cfg.active_account_id {
                                "active"
                            } else {
                                "ready"
                            };
                            obj(vec![
                                ("id", JsonValue::String(a.id.clone())),
                                ("email", JsonValue::String(a.email.clone())),
                                ("status", JsonValue::String(status.to_string())),
                                ("requests_today", JsonValue::Number(a.requests_today as f64)),
                                ("models_count", JsonValue::Number(a.available_models.len() as f64)),
                                ("agent_supported", JsonValue::Bool(a.agent_supported)),
                            ])
                        })
                        .collect();
                    text_result(&JsonValue::Array(items).to_json_pretty(), false)
                }
                "use" => {
                    let target = args
                        .get("id_or_email")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if let Some(acc) = accounts
                        .iter()
                        .find(|a| a.id == target || a.email.eq_ignore_ascii_case(target))
                    {
                        cfg.active_account_id = acc.id.clone();
                        match save_config(base, &cfg) {
                            Ok(_) => {
                                let _ = sync_dynamic_model_skills(base, None);
                                text_result(&format!("Active account set to {}", acc.email), false)
                            }
                            Err(e) => text_result(&e, true),
                        }
                    } else {
                        text_result(&format!("Account not found: {}", target), true)
                    }
                }
                "remove" => {
                    let target = args
                        .get("id_or_email")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    match remove_account(base, target) {
                        Ok(true) => {
                            let _ = sync_dynamic_model_skills(base, None);
                            text_result(&format!("Removed account {}", target), false)
                        }
                        Ok(false) => text_result(&format!("Account not found: {}", target), true),
                        Err(e) => text_result(&e, true),
                    }
                }
                "login" => {
                    let cookies_path = args
                        .get("cookies_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let email_opt = args
                        .get("id_or_email")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty());
                    let res = if !cookies_path.is_empty() {
                        import_cookies_and_sync(base, cookies_path, email_opt)
                    } else {
                        let timeout_secs = args
                            .get("timeout_secs")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(240);
                        desktop_browser_login(base, timeout_secs)
                    };
                    match res {
                        Ok(outcome) => text_result(&outcome.to_json_value().to_json_pretty(), false),
                        Err(e) => text_result(&e, true),
                    }
                }
                _ => text_result(&format!("Unknown action: {}", action), true),
            }
        }
        "zragy_model" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("list");
            let mut cfg = load_config(base);
            if action == "set" {
                let model = args.get("model").and_then(|v| v.as_str()).unwrap_or("auto-best");
                cfg.default_model = model.to_string();
                return match save_config(base, &cfg) {
                    Ok(_) => text_result(&format!("Default model set to {}", model), false),
                    Err(e) => text_result(&e, true),
                };
            }
            if action == "sync" {
                let mut accounts = load_accounts(base);
                if accounts.is_empty() {
                    return text_result("No accounts connected to sync.", true);
                }
                let mut synced = 0usize;
                let mut results = Vec::new();
                for acc in accounts.iter_mut() {
                    let _ = ensure_fresh_account_cookie(base, acc, false);
                    let mut sync_res = sync_models(&acc.cookie);
                    if matches!(sync_res, Err(ClientError::AuthExpired(_)))
                        && ensure_fresh_account_cookie(base, acc, true)
                    {
                        sync_res = sync_models(&acc.cookie);
                    }
                    match sync_res {
                        Ok((meta, models)) => {
                            if acc.email.is_empty() && !meta.email.is_empty() {
                                acc.email = meta.email;
                            }
                            acc.agent_supported = meta.agent_supported;
                            if !meta.locale.is_empty() {
                                acc.locale = meta.locale;
                            }
                            if !models.is_empty() {
                                acc.available_models = models;
                            }
                            let _ = crate::storage::save_account(base, acc);
                            results.push(obj(vec![
                                ("id", JsonValue::String(acc.id.clone())),
                                ("email", JsonValue::String(acc.email.clone())),
                                ("ok", JsonValue::Bool(true)),
                                ("agent_supported", JsonValue::Bool(acc.agent_supported)),
                                ("models_count", JsonValue::Number(acc.available_models.len() as f64)),
                            ]));
                            synced += 1;
                        }
                        Err(e) => {
                            results.push(obj(vec![
                                ("id", JsonValue::String(acc.id.clone())),
                                ("email", JsonValue::String(acc.email.clone())),
                                ("ok", JsonValue::Bool(false)),
                                ("error", JsonValue::String(e.to_string())),
                            ]));
                        }
                    }
                }
                let _ = sync_dynamic_model_skills(base, None);
                let res = obj(vec![
                    ("synced", JsonValue::Number(synced as f64)),
                    ("total", JsonValue::Number(accounts.len() as f64)),
                    ("accounts", JsonValue::Array(results)),
                ]);
                return text_result(&res.to_json_pretty(), synced == 0);
            }
            let accounts = load_accounts(base);
            let active = pick_ready_account(&accounts, &cfg.active_account_id, now_ms());
            let models = active
                .map(|a| {
                    a.available_models
                        .iter()
                        .map(|m| {
                            obj(vec![
                                ("mode_id", JsonValue::String(m.mode_id.clone())),
                                ("slug", JsonValue::String(m.slug.clone())),
                                ("display_name", JsonValue::String(m.display_name.clone())),
                                ("tier", JsonValue::Number(m.tier as f64)),
                                ("mode_category", JsonValue::Number(m.mode_category as f64)),
                            ])
                        })
                        .collect()
                })
                .unwrap_or_default();
            let res = obj(vec![
                ("default_model", JsonValue::String(cfg.default_model)),
                ("available_models", JsonValue::Array(models)),
            ]);
            text_result(&res.to_json_pretty(), false)
        }
        "zragy_relay_chat" | "zragy_task_start" | "zragy_generate_image" => {
            let is_banana_tool = name == "zragy_generate_image";
            let session_key = args
                .get("session_key")
                .and_then(|v| v.as_str())
                .unwrap_or(if is_banana_tool {
                    "banana-standalone"
                } else {
                    "task-standalone"
                });
            let mut files: Vec<String> = Vec::new();
            if let Some(arr) = args.get("files").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        let cleaned = crate::hook_logic::normalize_media_uri(s);
                        if !cleaned.is_empty() {
                            files.push(cleaned.to_string());
                        }
                    }
                }
            } else if let Some(s) = args.get("file").and_then(|v| v.as_str()) {
                let cleaned = crate::hook_logic::normalize_media_uri(s);
                if !cleaned.is_empty() {
                    files.push(cleaned.to_string());
                }
            }
            let raw_message = match args
                .get("prompt")
                .or_else(|| args.get("message"))
                .and_then(|v| v.as_str())
            {
                Some(m) if !m.trim().is_empty() => m,
                _ if !is_banana_tool && !files.is_empty() => crate::hook_logic::DEFAULT_MEDIA_PROMPT,
                _ => {
                    return text_result(
                        if is_banana_tool {
                            "prompt is required"
                        } else {
                            "message is required"
                        },
                        true,
                    )
                }
            };
            let aspect_ratio = if is_banana_tool {
                args.get("aspect_ratio")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("")
            } else {
                ""
            };
            let message_owned = if !aspect_ratio.is_empty() {
                format!("{}\nAspect ratio: {}.", raw_message.trim(), aspect_ratio)
            } else {
                raw_message.to_string()
            };
            let message = message_owned.as_str();
            let cfg = load_config(base);
            let mut relay = load_relay(base, session_key, &cfg.default_model);
            let requested_model = args
                .get("model")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(if is_banana_tool { "banana" } else { &relay.model })
                .to_string();
            let requested_effort = args
                .get("effort")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&relay.effort)
                .to_string();
            let requested_transport = args
                .get("transport")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("auto")
                .to_string();
            let explicit_feature_mode = args
                .get("feature_mode")
                .and_then(|v| v.as_str())
                .and_then(parse_feature_mode);
            let feature_mode = if is_banana_tool {
                Some(FEATURE_MODE_NANO_BANANA)
            } else if explicit_feature_mode.is_some() {
                explicit_feature_mode
            } else if matches!(
                requested_model.trim().to_ascii_lowercase().as_str(),
                "banana" | "nano-banana" | "nanobanana" | "image" | "imagen"
            ) {
                Some(FEATURE_MODE_NANO_BANANA)
            } else {
                None
            };
            let context_prefix = if !relay.prior_synced {
                args.get("prior_context")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
            } else if relay.dirty_since_off {
                args.get("local_context")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
            } else {
                ""
            };

            let mut accounts = load_accounts(base);
            if accounts.is_empty() {
                return text_result(
                    "No Gemini Web accounts connected. Login via Settings > Application ZR > Gemini Web (Android) or `zragy account import-cookies`.",
                    true,
                );
            }

            let mut last_err = String::from("no ready account available");
            for _ in 0..accounts.len() {
                let now = now_ms();
                let idx = if let Some(pos) = accounts.iter().position(|a| {
                    a.id == cfg.active_account_id && a.cooldown_until_ms <= now && !a.cookie.is_empty()
                }) {
                    pos
                } else if let Some(pos) = accounts
                    .iter()
                    .position(|a| a.cooldown_until_ms <= now && !a.cookie.is_empty())
                {
                    pos
                } else {
                    break;
                };

                let picked_model = pick_model(&accounts[idx].available_models, &requested_model);
                let model_id = picked_model
                    .map(|m| m.mode_id.clone())
                    .unwrap_or_default();
                let mode_cat = picked_model.map(|m| m.mode_category).unwrap_or(0);
                let switched_account = !relay.account_email.is_empty()
                    && !relay.account_email.eq_ignore_ascii_case(&accounts[idx].email);
                let use_conv = if switched_account { "" } else { &relay.gemini_conversation_id };
                let use_req = if switched_account { "" } else { &relay.parent_request_id };
                let use_resp = if switched_account { "" } else { &relay.parent_response_id };
                let _ = ensure_fresh_account_cookie(base, &mut accounts[idx], false);
                let mut res = send_chat_auto(
                    base,
                    &mut accounts[idx],
                    message,
                    &model_id,
                    mode_cat,
                    &requested_effort,
                    use_conv,
                    use_req,
                    use_resp,
                    context_prefix,
                    &files,
                    feature_mode,
                    &requested_transport,
                );
                if matches!(res, Err(ClientError::AuthExpired(_)))
                    && ensure_fresh_account_cookie(base, &mut accounts[idx], true)
                {
                    res = send_chat_auto(
                        base,
                        &mut accounts[idx],
                        message,
                        &model_id,
                        mode_cat,
                        &requested_effort,
                        use_conv,
                        use_req,
                        use_resp,
                        context_prefix,
                        &files,
                        feature_mode,
                        &requested_transport,
                    );
                }
                if matches!(res, Err(ClientError::Parse(_))) && !use_conv.is_empty() {
                    res = send_chat_auto(
                        base,
                        &mut accounts[idx],
                        message,
                        &model_id,
                        mode_cat,
                        &requested_effort,
                        "",
                        "",
                        "",
                        context_prefix,
                        &files,
                        feature_mode,
                        &requested_transport,
                    );
                }
                match res {
                    Ok((reply, transport_used)) => {
                        let _ = record_usage(base, &mut accounts[idx], message.len(), reply.text.len());
                        relay.account_email = accounts[idx].email.clone();
                        relay.model = requested_model;
                        relay.effort = requested_effort;
                        relay.last_transport = transport_used.to_string();
                        relay.gemini_conversation_id = reply.conversation_id;
                        relay.parent_request_id = reply.request_id;
                        relay.parent_response_id = reply.response_id;
                        relay.prior_synced = true;
                        relay.dirty_since_off = false;
                        let new_previews: Vec<String> = reply
                            .images
                            .iter()
                            .filter_map(|i| i.saved_path.clone())
                            .collect();
                        if !new_previews.is_empty() {
                            relay.last_preview_media = new_previews;
                        }
                        let _ = save_relay(base, &relay);
                        let out_text = if is_banana_tool {
                            format_banana_mcp_output(&reply.text, &reply.images)
                        } else {
                            let mut out_text = reply.text;
                            out_text.push_str(&format_preview_images_markdown(&reply.images));
                            out_text
                        };
                        return text_result(&out_text, false);
                    }
                    Err(ClientError::RateLimited429(msg)) => {
                        let _ = mark_rate_limited_429(base, &mut accounts[idx], COOLDOWN_429_MS);
                        last_err = msg;
                        continue;
                    }
                    Err(e) => {
                        return text_result(&e.to_string(), true);
                    }
                }
            }
            text_result(&last_err, true)
        }
        "zragy_generate_video" => {
            let session_key = args
                .get("session_key")
                .and_then(|v| v.as_str())
                .unwrap_or("veo-standalone");
            let existing_cid = args
                .get("conversation_id")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .unwrap_or("");
            let prompt = args
                .get("prompt")
                .or_else(|| args.get("message"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .unwrap_or("");
            let wait_secs = args
                .get("wait_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(180);
            if existing_cid.is_empty() && prompt.is_empty() {
                return text_result("prompt or conversation_id is required", true);
            }
            let mut files: Vec<String> = Vec::new();
            if let Some(arr) = args.get("files").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        if !s.trim().is_empty() {
                            files.push(s.trim().to_string());
                        }
                    }
                }
            } else if let Some(s) = args.get("file").and_then(|v| v.as_str()) {
                if !s.trim().is_empty() {
                    files.push(s.trim().to_string());
                }
            }

            let cfg = load_config(base);
            let mut relay = load_relay(base, session_key, &cfg.default_model);
            let mut accounts = load_accounts(base);
            if accounts.is_empty() {
                return text_result(
                    "No Gemini Web accounts connected. Login via Settings > Application ZR > Gemini Web (Android) or `zragy account import-cookies`.",
                    true,
                );
            }
            let mut last_err = String::from("no ready account available");
            for _ in 0..accounts.len() {
                let now = now_ms();
                let idx = if let Some(pos) = accounts.iter().position(|a| {
                    a.id == cfg.active_account_id && a.cooldown_until_ms <= now && !a.cookie.is_empty()
                }) {
                    pos
                } else if let Some(pos) = accounts
                    .iter()
                    .position(|a| a.cooldown_until_ms <= now && !a.cookie.is_empty())
                {
                    pos
                } else {
                    break;
                };

                let _ = ensure_fresh_account_cookie(base, &mut accounts[idx], false);
                let cid_to_poll = if !existing_cid.is_empty() {
                    existing_cid.to_string()
                } else {
                    let mut start_res =
                        start_video_generation(&accounts[idx].cookie, prompt, "", "", "", &files);
                    if matches!(start_res, Err(ClientError::AuthExpired(_)))
                        && ensure_fresh_account_cookie(base, &mut accounts[idx], true)
                    {
                        start_res = start_video_generation(
                            &accounts[idx].cookie,
                            prompt,
                            "",
                            "",
                            "",
                            &files,
                        );
                    }
                    match start_res {
                        Ok(started) => {
                            let _ = record_usage(
                                base,
                                &mut accounts[idx],
                                prompt.len(),
                                started.message.len(),
                            );
                            relay.account_email = accounts[idx].email.clone();
                            relay.model = "veo".to_string();
                            relay.gemini_conversation_id = started.conversation_id.clone();
                            relay.prior_synced = true;
                            relay.dirty_since_off = false;
                            let _ = save_relay(base, &relay);
                            if wait_secs == 0 {
                                let msg = format_veo_pending_output(&started.message, &started.conversation_id);
                                return text_result(&msg, false);
                            }
                            started.conversation_id
                        }
                        Err(ClientError::RateLimited429(msg)) => {
                            let _ = mark_rate_limited_429(base, &mut accounts[idx], COOLDOWN_429_MS);
                            last_err = msg;
                            continue;
                        }
                        Err(e) => return text_result(&e.to_string(), true),
                    }
                };

                match poll_and_download_video_to(
                    &accounts[idx].cookie,
                    &cid_to_poll,
                    wait_secs,
                    &preview_cache_dir(base),
                    Some(40),
                ) {
                    Ok(res) => {
                        if let Some(ref sp) = res.saved_path {
                            relay.last_preview_media = vec![sp.clone()];
                            let _ = save_relay(base, &relay);
                            let out = format_veo_poll_output(&res);
                            return text_result(&out, false);
                        }
                        let out = format_veo_poll_output(&res);
                        return text_result(&out, res.status == "failed");
                    }
                    Err(ClientError::RateLimited429(msg)) => {
                        let _ = mark_rate_limited_429(base, &mut accounts[idx], COOLDOWN_429_MS);
                        last_err = msg;
                        continue;
                    }
                    Err(e) => return text_result(&e.to_string(), true),
                }
            }
            text_result(&last_err, true)
        }
        "zragy_history" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("list");
            let cfg = load_config(base);
            let mut accounts = load_accounts(base);
            let now = now_ms();
            let active_idx = if let Some(pos) = accounts.iter().position(|a| {
                a.id == cfg.active_account_id && a.cooldown_until_ms <= now && !a.cookie.is_empty()
            }) {
                pos
            } else if let Some(pos) = accounts
                .iter()
                .position(|a| a.cooldown_until_ms <= now && !a.cookie.is_empty())
            {
                pos
            } else {
                return text_result("No Gemini Web account connected.", true);
            };
            let _ = ensure_fresh_account_cookie(base, &mut accounts[active_idx], false);
            let active = &accounts[active_idx];
            match action {
                "list" => {
                    let limit = args
                        .get("limit")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(15) as usize;
                    match list_remote_chats(&active.cookie, limit) {
                        Ok(items) => {
                            let arr = items
                                .into_iter()
                                .map(|c| {
                                    obj(vec![
                                        ("conversation_id", JsonValue::String(c.conversation_id)),
                                        ("title", JsonValue::String(c.title)),
                                    ])
                                })
                                .collect();
                            text_result(&JsonValue::Array(arr).to_json_pretty(), false)
                        }
                        Err(e) => text_result(&e.to_string(), true),
                    }
                }
                "read" => {
                    let cid = args
                        .get("conversation_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    match read_remote_chat(&active.cookie, cid) {
                        Ok(txt) => text_result(&txt, false),
                        Err(e) => text_result(&e.to_string(), true),
                    }
                }
                "bind" => {
                    let cid = args
                        .get("conversation_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let sk = args
                        .get("session_key")
                        .and_then(|v| v.as_str())
                        .unwrap_or("default");
                    if !cid.starts_with("c_") {
                        return text_result("conversation_id must start with c_", true);
                    }
                    let mut relay = load_relay(base, sk, &cfg.default_model);
                    relay.relay_enabled = true;
                    relay.explicit_off = false;
                    relay.account_email = active.email.clone();
                    relay.gemini_conversation_id = cid.to_string();
                    relay.parent_request_id.clear();
                    relay.parent_response_id.clear();
                    relay.prior_synced = true;
                    relay.dirty_since_off = false;
                    match save_relay(base, &relay) {
                        Ok(_) => text_result(&format!("Bound session {} to {}", sk, cid), false),
                        Err(e) => text_result(&e, true),
                    }
                }
                _ => text_result(&format!("Unknown action: {}", action), true),
            }
        }
        "zragy_task_status" => {
            let session_key = args
                .get("session_key")
                .and_then(|v| v.as_str())
                .unwrap_or("task-standalone");
            let cfg = load_config(base);
            let relay = load_relay(base, session_key, &cfg.default_model);
            let res = obj(vec![
                ("session_key", JsonValue::String(relay.session_key)),
                ("gemini_conversation_id", JsonValue::String(relay.gemini_conversation_id)),
                ("model", JsonValue::String(relay.model)),
                ("account_email", JsonValue::String(relay.account_email)),
            ]);
            text_result(&res.to_json_pretty(), false)
        }
        _ => text_result(&format!("Unknown tool: {}", name), true),
    }
}

pub fn handle_rpc_line(base: &Path, line: &str) -> Option<String> {
    let req = match parse_json(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(
                obj(vec![
                    ("jsonrpc", JsonValue::String("2.0".to_string())),
                    ("id", JsonValue::Null),
                    (
                        "error",
                        obj(vec![
                            ("code", JsonValue::Number(-32700.0)),
                            ("message", JsonValue::String(e)),
                        ]),
                    ),
                ])
                .to_json_string(),
            );
        }
    };

    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let id = req.get("id").cloned();

    // Notifications do not receive responses.
    let id_val = match id {
        Some(v) => v,
        None => return None,
    };

    let result = match method {
        "initialize" => obj(vec![
            ("protocolVersion", JsonValue::String("2024-11-05".to_string())),
            (
                "capabilities",
                obj(vec![("tools", obj(vec![]))]),
            ),
            (
                "serverInfo",
                obj(vec![
                    ("name", JsonValue::String("zragy".to_string())),
                    ("version", JsonValue::String(env!("CARGO_PKG_VERSION").to_string())),
                ]),
            ),
        ]),
        "tools/list" => list_tools_result(),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or_else(|| obj(vec![]));
            let tname = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| obj(vec![]));
            call_tool(base, tname, &args)
        }
        "ping" => obj(vec![]),
        _ => {
            return Some(
                obj(vec![
                    ("jsonrpc", JsonValue::String("2.0".to_string())),
                    ("id", id_val),
                    (
                        "error",
                        obj(vec![
                            ("code", JsonValue::Number(-32601.0)),
                            ("message", JsonValue::String(format!("Method not found: {}", method))),
                        ]),
                    ),
                ])
                .to_json_string(),
            );
        }
    };

    Some(
        obj(vec![
            ("jsonrpc", JsonValue::String("2.0".to_string())),
            ("id", id_val),
            ("result", result),
        ])
        .to_json_string(),
    )
}

pub fn serve_stdio() {
    let base = zragy_home();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_rpc_line(&base, &line) {
            if writeln!(out, "{}", resp).is_err() || out.flush().is_err() {
                break;
            }
        }
    }
}
