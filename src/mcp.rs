// Clean-room JSON-RPC 2.0 MCP stdio server for ZRagy (zero external crates).

use crate::desktop_login::{desktop_browser_login, import_cookies_and_sync};
use crate::doctor::run_doctor;
use crate::gemini_client::{
    ensure_fresh_account_cookie, is_gemini_generic_error_reply, list_remote_chats,
    looks_like_image_request_with_media, parse_feature_mode, pick_model,
    poll_and_download_video_to, read_remote_chat, send_chat_auto, start_video_generation,
    sync_models, ClientError, GeneratedImage, VideoGenerationResult, FEATURE_MODE_NANO_BANANA,
};
use crate::hook_logic::format_preview_images_markdown;
use crate::json::{obj, parse_json, JsonValue};
use crate::storage::{
    account_id_from_email, account_identity_key, account_matches_target, load_accounts,
    load_config, load_relay, mark_rate_limited_429, now_ms, path_to_file_uri, pick_ready_account,
    preview_cache_dir, record_usage, remove_account, save_config, save_relay,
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

fn str_prop(description: &str) -> JsonValue {
    obj(vec![
        ("type", JsonValue::String("string".to_string())),
        ("description", JsonValue::String(description.to_string())),
    ])
}

fn str_prop_default(description: &str, default: &str) -> JsonValue {
    obj(vec![
        ("type", JsonValue::String("string".to_string())),
        ("description", JsonValue::String(description.to_string())),
        ("default", JsonValue::String(default.to_string())),
    ])
}

fn enum_prop(description: &str, values: &[&str], default: Option<&str>) -> JsonValue {
    let mut fields = vec![
        ("type", JsonValue::String("string".to_string())),
        ("description", JsonValue::String(description.to_string())),
        (
            "enum",
            JsonValue::Array(
                values
                    .iter()
                    .map(|v| JsonValue::String((*v).to_string()))
                    .collect(),
            ),
        ),
    ];
    if let Some(def) = default {
        fields.push(("default", JsonValue::String(def.to_string())));
    }
    obj(fields)
}

fn bool_prop(description: &str, default: bool) -> JsonValue {
    obj(vec![
        ("type", JsonValue::String("boolean".to_string())),
        ("description", JsonValue::String(description.to_string())),
        ("default", JsonValue::Bool(default)),
    ])
}

fn int_prop(description: &str, default: f64, min: f64, max: f64) -> JsonValue {
    obj(vec![
        ("type", JsonValue::String("integer".to_string())),
        ("description", JsonValue::String(description.to_string())),
        ("default", JsonValue::Number(default)),
        ("minimum", JsonValue::Number(min)),
        ("maximum", JsonValue::Number(max)),
    ])
}

fn str_array_prop(description: &str) -> JsonValue {
    obj(vec![
        ("type", JsonValue::String("array".to_string())),
        (
            "items",
            obj(vec![("type", JsonValue::String("string".to_string()))]),
        ),
        ("description", JsonValue::String(description.to_string())),
    ])
}

fn tool_annotations(
    title: &str,
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    open_world: bool,
) -> JsonValue {
    obj(vec![
        ("title", JsonValue::String(title.to_string())),
        ("readOnlyHint", JsonValue::Bool(read_only)),
        ("destructiveHint", JsonValue::Bool(destructive)),
        ("idempotentHint", JsonValue::Bool(idempotent)),
        ("openWorldHint", JsonValue::Bool(open_world)),
    ])
}

fn tool_def(
    name: &str,
    description: &str,
    properties: JsonValue,
    required: Vec<&str>,
    annotations: JsonValue,
) -> JsonValue {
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
                ("additionalProperties", JsonValue::Bool(false)),
            ]),
        ),
        ("annotations", annotations),
    ])
}

fn list_tools_result() -> JsonValue {
    obj(vec![(
        "tools",
        JsonValue::Array(vec![
            tool_def(
                "zragy_relay_chat",
                "Send a prompt (text Q&A, web search grounding, or multimodal Vision/file analysis) to the Gemini Web thread bound 1-to-1 to an Antigravity conversation (session_key), with optional prior_context/local_context sync and automatic HTTP 429 multi-account failover. Use this for ongoing bound conversations; use zragy_task_start for standalone queries that should not touch active chat relay state. Returns the Gemini Web reply text plus any cached preview file:// links, or an error if no Gemini Web account is connected.",
                obj(vec![
                    (
                        "session_key",
                        str_prop("Antigravity conversation ID or session key bound 1-to-1 to a Gemini Web thread (e.g. 'conv-123')."),
                    ),
                    (
                        "message",
                        str_prop("Prompt text to send to Gemini Web. May be empty only when local file paths are supplied in 'files'."),
                    ),
                    (
                        "model",
                        str_prop("Optional Gemini Web model slug or alias (e.g. 'auto-best', 'neon', 'helium', 'carbon', 'banana'). Defaults to the session's active relay model."),
                    ),
                    (
                        "effort",
                        enum_prop(
                            "Optional thinking effort hint for Gemini /agent transport.",
                            &["auto", "low", "medium", "high", "max"],
                            Some("auto"),
                        ),
                    ),
                    (
                        "transport",
                        enum_prop(
                            "Optional Gemini Web transport override ('auto' tries /agent with automatic /app fallback).",
                            &["auto", "agent", "app"],
                            Some("auto"),
                        ),
                    ),
                    (
                        "feature_mode",
                        enum_prop(
                            "Optional Gemini Web feature lock: 'banana'/'image' (Nano Banana 3), 'deep_research', 'canvas', or 'learning'.",
                            &["banana", "image", "deep_research", "canvas", "learning"],
                            None,
                        ),
                    ),
                    (
                        "files",
                        str_array_prop("Optional local file or image paths (PNG, JPG, WebP, PDF, Office docs, text, code; max 25 MB) to upload to Gemini Web for Vision or document analysis. Sensitive files (.env, .netrc, keys, cookies) are blocked."),
                    ),
                    (
                        "prior_context",
                        str_prop("Optional compact summary of prior Antigravity turns, injected once before the first Gemini Web turn when prior_synced is false."),
                    ),
                    (
                        "local_context",
                        str_prop("Optional summary of local Antigravity coding turns performed while relay was off or handed off, injected once when dirty_since_off is true."),
                    ),
                ]),
                vec!["session_key", "message"],
                tool_annotations("Relay Chat to Bound Gemini Web Thread", false, false, false, true),
            ),
            tool_def(
                "zragy_model",
                "Inspect, set, or sync Gemini Web models for ZRagy. Supports action='list' (returns JSON with default_model and available_models from the active account), action='set' (updates local default_model to the specified model slug), and action='sync' (queries Gemini Web for all connected accounts, updates available_models and /agent support, and regenerates dynamic /zragy-<slug> slash skills). Returns structured JSON for list/sync or a confirmation message for set.",
                obj(vec![
                    (
                        "action",
                        enum_prop(
                            "Model operation: 'list' reads cached models, 'set' changes default_model, 'sync' refreshes models and dynamic skills from Gemini Web.",
                            &["list", "set", "sync"],
                            Some("list"),
                        ),
                    ),
                    (
                        "model",
                        str_prop("Target model slug or alias used when action='set' (e.g. 'auto-best', 'neon', 'helium', 'carbon'). Ignored for 'list' and 'sync'."),
                    ),
                ]),
                vec![],
                tool_annotations("Manage Gemini Web Models", false, false, true, true),
            ),
            tool_def(
                "zragy_account",
                "Manage connected Gemini Web accounts in ~/.config/zragy/accounts/. Supports action='list' (returns JSON array with id, email, status, requests_today, models_count, agent_supported), action='use' (switches active account and resyncs dynamic skills), action='remove' (deletes a stored account and resyncs skills), and action='login' (Desktop: opens an isolated Chromium/Chrome/Edge/Brave window via loopback CDP or imports Netscape cookies.txt when cookies_path is set).",
                obj(vec![
                    (
                        "action",
                        enum_prop(
                            "Account operation: 'list' inspects accounts, 'use' activates an account, 'remove' deletes an account, 'login' signs in or imports cookies.txt.",
                            &["list", "use", "remove", "login"],
                            Some("list"),
                        ),
                    ),
                    (
                        "id_or_email",
                        str_prop("Account ID or Google email address (e.g. 'user@gmail.com'). Required for action='use' and action='remove'; optional email label override for action='login' with cookies_path."),
                    ),
                    (
                        "cookies_path",
                        str_prop("Optional absolute path to a Netscape cookies.txt file for action='login', importing credentials without opening a browser window."),
                    ),
                    (
                        "timeout_secs",
                        int_prop(
                            "Maximum seconds to wait for interactive Desktop browser login when action='login' without cookies_path.",
                            240.0,
                            10.0,
                            600.0,
                        ),
                    ),
                ]),
                vec![],
                tool_annotations("Manage Connected Gemini Web Accounts", false, true, false, true),
            ),
            tool_def(
                "zragy_status",
                "Inspect the active ZRagy relay state for a bound session or run full installation diagnostics. By default returns JSON with relay_enabled, model, effort, transport, gemini_conversation_id, dirty_since_off, accounts_total, active_email, agent_supported, and requests_today. Set doctor=true to run local manifest, hooks, MCP, binary, permission, and context-budget checks (and network=true to also verify live Gemini Web auth). Use zragy_task_status instead to inspect a standalone task session key.",
                obj(vec![
                    (
                        "session_key",
                        str_prop_default(
                            "Antigravity conversation ID or session key whose bound relay state to inspect (ignored when doctor=true).",
                            "default",
                        ),
                    ),
                    (
                        "doctor",
                        bool_prop(
                            "When true, runs full local ZRagy installation and configuration diagnostics instead of returning session status.",
                            false,
                        ),
                    ),
                    (
                        "network",
                        bool_prop(
                            "When true alongside doctor=true, performs a live Gemini Web session and /agent reachability check.",
                            false,
                        ),
                    ),
                ]),
                vec![],
                tool_annotations("Inspect ZRagy Relay Status and Diagnostics", true, false, true, true),
            ),
            tool_def(
                "zragy_task_start",
                "Run a standalone Gemini Web query (text, web search, or multimodal files/images) without toggling or modifying the active Antigravity chat relay state. Stores binding metadata under session_key so it can be checked later via zragy_task_status. Use zragy_relay_chat instead when continuing a 1-to-1 bound Antigravity conversation. Returns the Gemini Web response text and any cached preview links.",
                obj(vec![
                    (
                        "message",
                        str_prop("Prompt text to execute on Gemini Web as a standalone query."),
                    ),
                    (
                        "session_key",
                        str_prop_default(
                            "Optional custom key under which standalone task metadata is saved for later lookup via zragy_task_status.",
                            "task-standalone",
                        ),
                    ),
                    (
                        "model",
                        str_prop("Optional Gemini Web model slug or alias (e.g. 'auto-best', 'neon', 'helium'). Defaults to the configured default model."),
                    ),
                    (
                        "effort",
                        enum_prop(
                            "Optional thinking effort hint for Gemini /agent transport.",
                            &["auto", "low", "medium", "high", "max"],
                            Some("auto"),
                        ),
                    ),
                    (
                        "transport",
                        enum_prop(
                            "Optional Gemini Web transport override ('auto' tries /agent with automatic /app fallback).",
                            &["auto", "agent", "app"],
                            Some("auto"),
                        ),
                    ),
                    (
                        "files",
                        str_array_prop("Optional local file or image paths (PNG, JPG, WebP, PDF, docs, code; max 25 MB) to upload with the standalone query."),
                    ),
                ]),
                vec!["message"],
                tool_annotations("Run Standalone Gemini Web Query", false, false, false, true),
            ),
            tool_def(
                "zragy_task_status",
                "Read local binding metadata for a standalone ZRagy task session created by zragy_task_start without making network calls. Returns JSON with session_key, gemini_conversation_id, model, and account_email. Use zragy_status instead for active bound chat relay state, daily counters, or doctor diagnostics.",
                obj(vec![(
                    "session_key",
                    str_prop("Standalone task session key previously passed to zragy_task_start (e.g. 'task-standalone' or a custom task ID)."),
                )]),
                vec!["session_key"],
                tool_annotations("Inspect Standalone Task Session Binding", true, false, true, false),
            ),
            tool_def(
                "zragy_generate_image",
                "Generate or edit images directly with Gemini Web Nano Banana 3 (locked FEATURE_MODE_IMAGE_GENERATION = 14) using Gemini Web quota. Preview-first: caches images in ~/.config/zragy/cache/previews/ (max 40 files) and returns Markdown image previews, file:// links, and a '> [ZRagy | banana | mcp]' footer; users save to Pictures/ZRagy/ via /zragy save. Supports automatic HTTP 429 account failover.",
                obj(vec![
                    (
                        "prompt",
                        str_prop("Detailed image description or editing instruction for Nano Banana 3."),
                    ),
                    (
                        "aspect_ratio",
                        enum_prop(
                            "Optional output aspect ratio appended to the generation prompt.",
                            &["1:1", "16:9", "9:16", "4:3", "3:4"],
                            None,
                        ),
                    ),
                    (
                        "files",
                        str_array_prop("Optional local reference image paths (PNG, JPG, WebP) for Nano Banana image-to-image editing."),
                    ),
                    (
                        "session_key",
                        str_prop_default(
                            "Optional session key used to record cached preview image paths for /zragy save.",
                            "banana-standalone",
                        ),
                    ),
                ]),
                vec!["prompt"],
                tool_annotations("Generate or Edit Image with Nano Banana 3", false, false, false, true),
            ),
            tool_def(
                "zragy_generate_video",
                "Generate a 720p MP4 video with Google Veo on Gemini Web (locked FEATURE_MODE_VIDEO_GENERATION = 11, supports text-to-video and image-to-video via files), poll until ready, and cache the .mp4 preview in ~/.config/zragy/cache/previews/ (max 40 files; users save to Movies/ZRagy/ via /zragy save). Also accepts an existing conversation_id (c_xxx) to poll and download a previously started Veo job. Returns Markdown poster preview, file:// video link, conversation_id, and '> [ZRagy | veo | mcp]' footer.",
                obj(vec![
                    (
                        "prompt",
                        str_prop("Video description for Google Veo. Required when starting a new video job; omit only when polling an existing job with conversation_id."),
                    ),
                    (
                        "files",
                        str_array_prop("Optional local reference image path(s) for Veo image-to-video generation."),
                    ),
                    (
                        "conversation_id",
                        str_prop("Optional existing Gemini Web conversation ID (format 'c_xxxxxxxxxxxxxxxx') returned by a prior Veo call to poll and download a pending render."),
                    ),
                    (
                        "wait_secs",
                        int_prop(
                            "Maximum seconds to poll for Veo rendering completion (0 starts the job and returns immediately with status='pending').",
                            180.0,
                            0.0,
                            600.0,
                        ),
                    ),
                    (
                        "session_key",
                        str_prop_default(
                            "Optional session key used to record cached preview video paths for /zragy save.",
                            "veo-standalone",
                        ),
                    ),
                ]),
                vec![],
                tool_annotations("Generate or Poll Video with Google Veo", false, false, false, true),
            ),
            tool_def(
                "zragy_history",
                "List, read, or bind remote Gemini Web conversations from the active account. Supports action='list' (returns JSON array of {conversation_id, title}), action='read' (fetches full conversation text for a c_xxx conversation_id), and action='bind' (links a local Antigravity session_key to an existing c_xxx conversation_id and enables relay). Use zragy_status instead to inspect local relay state without querying remote history.",
                obj(vec![
                    (
                        "action",
                        enum_prop(
                            "History operation: 'list' fetches recent Gemini Web threads, 'read' downloads transcript text for conversation_id, 'bind' attaches session_key to conversation_id.",
                            &["list", "read", "bind"],
                            Some("list"),
                        ),
                    ),
                    (
                        "conversation_id",
                        str_prop("Gemini Web conversation ID starting with 'c_' (e.g. 'c_0123456789abcdef'). Required for action='read' and action='bind'."),
                    ),
                    (
                        "session_key",
                        str_prop_default(
                            "Local Antigravity session key to bind when action='bind'.",
                            "default",
                        ),
                    ),
                    (
                        "limit",
                        int_prop(
                            "Maximum number of recent Gemini Web conversations to return when action='list'.",
                            15.0,
                            1.0,
                            100.0,
                        ),
                    ),
                ]),
                vec![],
                tool_annotations("List, Read, or Bind Gemini Web Conversations", false, false, true, true),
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
            if args.get("doctor").and_then(|v| v.as_bool()) == Some(true) {
                let check_network = args
                    .get("network")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let report = run_doctor(base, None, check_network);
                return text_result(
                    &report.to_json_value().to_json_pretty(),
                    report.has_failures(),
                );
            }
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
                (
                    "gemini_conversation_id",
                    JsonValue::String(relay.gemini_conversation_id),
                ),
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
                                (
                                    "models_count",
                                    JsonValue::Number(a.available_models.len() as f64),
                                ),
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
                        .unwrap_or("")
                        .trim();
                    if target.is_empty() {
                        return text_result("Missing required parameter: id_or_email", true);
                    }
                    if let Some(acc) = accounts.iter().find(|a| account_matches_target(a, target)) {
                        cfg.active_account_id = acc.id.clone();
                        match save_config(base, &cfg) {
                            Ok(_) => {
                                let _ = sync_dynamic_model_skills(base, None);
                                let label = if acc.email.is_empty() {
                                    acc.id.as_str()
                                } else {
                                    acc.email.as_str()
                                };
                                text_result(&format!("Active account set to {}", label), false)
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
                        .unwrap_or("")
                        .trim();
                    if target.is_empty() {
                        return text_result("Missing required parameter: id_or_email", true);
                    }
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
                        Ok(outcome) => {
                            text_result(&outcome.to_json_value().to_json_pretty(), false)
                        }
                        Err(e) => text_result(&crate::hook_logic::redact_sensitive_text(&e), true),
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
                let model = args
                    .get("model")
                    .and_then(|v| v.as_str())
                    .unwrap_or("auto-best");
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
                                (
                                    "models_count",
                                    JsonValue::Number(acc.available_models.len() as f64),
                                ),
                            ]));
                            synced += 1;
                        }
                        Err(e) => {
                            results.push(obj(vec![
                                ("id", JsonValue::String(acc.id.clone())),
                                ("email", JsonValue::String(acc.email.clone())),
                                ("ok", JsonValue::Bool(false)),
                                (
                                    "error",
                                    JsonValue::String(crate::hook_logic::redact_sensitive_text(
                                        &e.to_string(),
                                    )),
                                ),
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
            let session_key =
                args.get("session_key")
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
                        if s.trim().is_empty() {
                            continue;
                        }
                        let cleaned = crate::hook_logic::normalize_media_uri(s);
                        if cleaned.is_empty() {
                            return text_result(
                                "upload blocked for security: invalid control character in path",
                                true,
                            );
                        }
                        files.push(cleaned);
                    }
                }
            } else if let Some(s) = args.get("file").and_then(|v| v.as_str()) {
                if !s.trim().is_empty() {
                    let cleaned = crate::hook_logic::normalize_media_uri(s);
                    if cleaned.is_empty() {
                        return text_result(
                            "upload blocked for security: invalid control character in path",
                            true,
                        );
                    }
                    files.push(cleaned);
                }
            }
            let raw_message = match args
                .get("prompt")
                .or_else(|| args.get("message"))
                .and_then(|v| v.as_str())
            {
                Some(m) if !m.trim().is_empty() => m,
                _ if !is_banana_tool && !files.is_empty() => {
                    crate::hook_logic::DEFAULT_MEDIA_PROMPT
                }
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
                .unwrap_or(if is_banana_tool {
                    "banana"
                } else {
                    &relay.model
                })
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
            let raw_context_prefix = if !relay.prior_synced {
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
            let sanitized_context_prefix =
                crate::hook_logic::sanitize_outbound_context(raw_context_prefix, 5000);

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
                    a.id == cfg.active_account_id
                        && a.cooldown_until_ms <= now
                        && !a.cookie.is_empty()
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
                let model_id = picked_model.map(|m| m.mode_id.clone()).unwrap_or_default();
                let mode_cat = picked_model.map(|m| m.mode_category).unwrap_or(0);
                let acc_identity = account_identity_key(&accounts[idx]);
                let relay_identity = if !relay.account_id.is_empty() {
                    relay.account_id.clone()
                } else if !relay.account_email.is_empty() {
                    account_id_from_email(&relay.account_email)
                } else {
                    String::new()
                };
                let switched_account = !relay_identity.is_empty() && relay_identity != acc_identity;
                let use_conv = if switched_account {
                    ""
                } else {
                    &relay.gemini_conversation_id
                };
                let use_req = if switched_account {
                    ""
                } else {
                    &relay.parent_request_id
                };
                let use_resp = if switched_account {
                    ""
                } else {
                    &relay.parent_response_id
                };
                // Strict cross-account isolation: never forward prior account context to a new account.
                let context_prefix = if switched_account {
                    ""
                } else {
                    sanitized_context_prefix.as_str()
                };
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
                let mut preserve_bound_thread = false;
                if matches!(res, Err(ClientError::Parse(_))) && !use_conv.is_empty() {
                    if !files.is_empty() && !use_conv.is_empty() {
                        preserve_bound_thread = true;
                    }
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
                    Ok((mut reply, mut transport_used)) => {
                        if !is_banana_tool
                            && feature_mode.is_none()
                            && reply.images.is_empty()
                            && is_gemini_generic_error_reply(&reply.text)
                        {
                            if looks_like_image_request_with_media(message, !files.is_empty()) {
                                let had_bound_conv = !use_conv.is_empty();
                                type RetryCallResult = (
                                    Result<
                                        (crate::gemini_client::ChatReply, &'static str),
                                        ClientError,
                                    >,
                                    bool,
                                );
                                let mut retry_res: Option<RetryCallResult> = None;
                                if had_bound_conv {
                                    let r1 = send_chat_auto(
                                        base,
                                        &mut accounts[idx],
                                        message,
                                        &model_id,
                                        mode_cat,
                                        &requested_effort,
                                        use_conv,
                                        use_req,
                                        use_resp,
                                        "",
                                        &files,
                                        Some(FEATURE_MODE_NANO_BANANA),
                                        "app",
                                    );
                                    match r1 {
                                        Ok((ref rr, _))
                                            if !rr.images.is_empty()
                                                || !is_gemini_generic_error_reply(&rr.text) =>
                                        {
                                            retry_res = Some((r1, true));
                                        }
                                        Err(ClientError::RateLimited429(_))
                                        | Err(ClientError::AuthExpired(_)) => {
                                            retry_res = Some((r1, true));
                                        }
                                        _ => {}
                                    }
                                }
                                if retry_res.is_none() {
                                    let r2 = send_chat_auto(
                                        base,
                                        &mut accounts[idx],
                                        message,
                                        &model_id,
                                        mode_cat,
                                        &requested_effort,
                                        "",
                                        "",
                                        "",
                                        "",
                                        &files,
                                        Some(FEATURE_MODE_NANO_BANANA),
                                        "app",
                                    );
                                    retry_res = Some((r2, false));
                                }
                                match retry_res {
                                    Some((Ok((retry_reply, retry_transport)), used_bound))
                                        if !retry_reply.images.is_empty()
                                            || !is_gemini_generic_error_reply(
                                                &retry_reply.text,
                                            ) =>
                                    {
                                        let _ = record_usage(
                                            base,
                                            &mut accounts[idx],
                                            message.len(),
                                            retry_reply.text.len(),
                                        );
                                        relay.account_id = acc_identity.clone();
                                        relay.account_email = accounts[idx].email.clone();
                                        relay.model = requested_model;
                                        relay.effort = requested_effort;
                                        relay.last_transport = retry_transport.to_string();
                                        if used_bound || relay.gemini_conversation_id.is_empty() {
                                            relay.gemini_conversation_id =
                                                retry_reply.conversation_id;
                                            relay.parent_request_id = retry_reply.request_id;
                                            relay.parent_response_id = retry_reply.response_id;
                                        }
                                        let new_previews: Vec<String> = retry_reply
                                            .images
                                            .iter()
                                            .filter_map(|i| i.saved_path.clone())
                                            .collect();
                                        if !new_previews.is_empty() {
                                            relay.last_preview_media = new_previews;
                                        }
                                        let _ = save_relay(base, &relay);
                                        return text_result(
                                            &format_banana_mcp_output(
                                                &retry_reply.text,
                                                &retry_reply.images,
                                            ),
                                            false,
                                        );
                                    }
                                    Some((Err(ClientError::RateLimited429(msg)), _)) => {
                                        let _ = mark_rate_limited_429(
                                            base,
                                            &mut accounts[idx],
                                            COOLDOWN_429_MS,
                                        );
                                        last_err = msg;
                                        continue;
                                    }
                                    Some((Err(ClientError::AuthExpired(msg)), _)) => {
                                        return text_result(
                                            &crate::hook_logic::redact_sensitive_text(&msg),
                                            true,
                                        );
                                    }
                                    _ => {}
                                }
                            } else if transport_used == "agent"
                                || !use_conv.is_empty()
                                || !files.is_empty()
                            {
                                match send_chat_auto(
                                    base,
                                    &mut accounts[idx],
                                    message,
                                    "",
                                    0,
                                    &requested_effort,
                                    "",
                                    "",
                                    "",
                                    context_prefix,
                                    &files,
                                    None,
                                    "app",
                                ) {
                                    Ok((retry_reply, retry_transport)) => {
                                        if !is_gemini_generic_error_reply(&retry_reply.text) {
                                            reply = retry_reply;
                                            transport_used = retry_transport;
                                            if !files.is_empty() && !use_conv.is_empty() {
                                                preserve_bound_thread = true;
                                            }
                                        }
                                    }
                                    Err(ClientError::RateLimited429(msg)) => {
                                        let _ = mark_rate_limited_429(
                                            base,
                                            &mut accounts[idx],
                                            COOLDOWN_429_MS,
                                        );
                                        last_err = msg;
                                        continue;
                                    }
                                    Err(ClientError::AuthExpired(msg)) => {
                                        return text_result(
                                            &crate::hook_logic::redact_sensitive_text(&msg),
                                            true,
                                        );
                                    }
                                    Err(_) => {}
                                }
                            }
                        }
                        let _ =
                            record_usage(base, &mut accounts[idx], message.len(), reply.text.len());
                        relay.account_id = acc_identity.clone();
                        relay.account_email = accounts[idx].email.clone();
                        relay.model = requested_model;
                        relay.effort = requested_effort;
                        let skip_bind_on_generic_error = use_conv.is_empty()
                            && reply.images.is_empty()
                            && is_gemini_generic_error_reply(&reply.text);
                        if preserve_bound_thread {
                            relay.dirty_since_off = true;
                        } else if skip_bind_on_generic_error {
                            // Keep relay unbound so the next turn starts cleanly.
                        } else {
                            relay.last_transport = transport_used.to_string();
                            relay.gemini_conversation_id = reply.conversation_id;
                            relay.parent_request_id = reply.request_id;
                            relay.parent_response_id = reply.response_id;
                            relay.prior_synced = true;
                            relay.dirty_since_off = false;
                        }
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
                        return text_result(
                            &crate::hook_logic::redact_sensitive_text(&e.to_string()),
                            true,
                        );
                    }
                }
            }
            text_result(&crate::hook_logic::redact_sensitive_text(&last_err), true)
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
                .unwrap_or(180)
                .min(600);
            if existing_cid.is_empty() && prompt.is_empty() {
                return text_result("prompt or conversation_id is required", true);
            }
            let mut files: Vec<String> = Vec::new();
            if let Some(arr) = args.get("files").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        if s.trim().is_empty() {
                            continue;
                        }
                        let cleaned = crate::hook_logic::normalize_media_uri(s);
                        if cleaned.is_empty() {
                            return text_result(
                                "upload blocked for security: invalid control character in path",
                                true,
                            );
                        }
                        files.push(cleaned);
                    }
                }
            } else if let Some(s) = args.get("file").and_then(|v| v.as_str()) {
                if !s.trim().is_empty() {
                    let cleaned = crate::hook_logic::normalize_media_uri(s);
                    if cleaned.is_empty() {
                        return text_result(
                            "upload blocked for security: invalid control character in path",
                            true,
                        );
                    }
                    files.push(cleaned);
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
            let bound_acc_id = if !existing_cid.is_empty() {
                if !relay.account_id.is_empty() {
                    relay.account_id.clone()
                } else if !relay.account_email.is_empty() {
                    account_id_from_email(&relay.account_email)
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            let mut last_err = String::from("no ready account available");
            for _ in 0..accounts.len() {
                let now = now_ms();
                let idx = if !bound_acc_id.is_empty() {
                    match accounts.iter().position(|a| {
                        account_identity_key(a) == bound_acc_id
                            && a.cooldown_until_ms <= now
                            && !a.cookie.is_empty()
                    }) {
                        Some(pos) => pos,
                        None => {
                            return text_result(
                                "The account that owns this Veo conversation_id is unavailable or rate-limited.",
                                true,
                            );
                        }
                    }
                } else if let Some(pos) = accounts.iter().position(|a| {
                    a.id == cfg.active_account_id
                        && a.cooldown_until_ms <= now
                        && !a.cookie.is_empty()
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
                let mut started_this_call = false;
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
                            relay.account_id = account_identity_key(&accounts[idx]);
                            relay.account_email = accounts[idx].email.clone();
                            relay.model = "veo".to_string();
                            relay.gemini_conversation_id = started.conversation_id.clone();
                            relay.prior_synced = true;
                            relay.dirty_since_off = false;
                            let _ = save_relay(base, &relay);
                            if wait_secs == 0 {
                                let msg = format_veo_pending_output(
                                    &started.message,
                                    &started.conversation_id,
                                );
                                return text_result(&msg, false);
                            }
                            started_this_call = true;
                            started.conversation_id
                        }
                        Err(ClientError::RateLimited429(msg)) => {
                            let _ =
                                mark_rate_limited_429(base, &mut accounts[idx], COOLDOWN_429_MS);
                            last_err = msg;
                            continue;
                        }
                        Err(e) => {
                            return text_result(
                                &crate::hook_logic::redact_sensitive_text(&e.to_string()),
                                true,
                            )
                        }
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
                        if started_this_call || !existing_cid.is_empty() {
                            // Never poll or duplicate a bound Veo job across a different account.
                            let pending = format_veo_pending_output(
                                "Rate-limited (429) while polling this Veo job. Retry later with the same conversation_id.",
                                &cid_to_poll,
                            );
                            return text_result(&pending, false);
                        }
                        last_err = msg;
                        continue;
                    }
                    Err(e) => {
                        return text_result(
                            &crate::hook_logic::redact_sensitive_text(&e.to_string()),
                            true,
                        )
                    }
                }
            }
            text_result(&crate::hook_logic::redact_sensitive_text(&last_err), true)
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
            match action {
                "list" => {
                    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(15) as usize;
                    let mut res = list_remote_chats(&accounts[active_idx].cookie, limit);
                    if matches!(res, Err(ClientError::AuthExpired(_)))
                        && ensure_fresh_account_cookie(base, &mut accounts[active_idx], true)
                    {
                        res = list_remote_chats(&accounts[active_idx].cookie, limit);
                    }
                    match res {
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
                        Err(e) => text_result(
                            &crate::hook_logic::redact_sensitive_text(&e.to_string()),
                            true,
                        ),
                    }
                }
                "read" => {
                    let cid = args
                        .get("conversation_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let mut res = read_remote_chat(&accounts[active_idx].cookie, cid);
                    if matches!(res, Err(ClientError::AuthExpired(_)))
                        && ensure_fresh_account_cookie(base, &mut accounts[active_idx], true)
                    {
                        res = read_remote_chat(&accounts[active_idx].cookie, cid);
                    }
                    match res {
                        Ok(txt) => text_result(&txt, false),
                        Err(e) => text_result(
                            &crate::hook_logic::redact_sensitive_text(&e.to_string()),
                            true,
                        ),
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
                    relay.account_id = account_identity_key(&accounts[active_idx]);
                    relay.account_email = accounts[active_idx].email.clone();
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
                (
                    "gemini_conversation_id",
                    JsonValue::String(relay.gemini_conversation_id),
                ),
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
    let id_val = id?;

    let result = match method {
        "initialize" => obj(vec![
            (
                "protocolVersion",
                JsonValue::String("2024-11-05".to_string()),
            ),
            ("capabilities", obj(vec![("tools", obj(vec![]))])),
            (
                "serverInfo",
                obj(vec![
                    ("name", JsonValue::String("zragy".to_string())),
                    (
                        "version",
                        JsonValue::String(env!("CARGO_PKG_VERSION").to_string()),
                    ),
                ]),
            ),
        ]),
        "tools/list" => list_tools_result(),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or_else(|| obj(vec![]));
            let tname = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| obj(vec![]));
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
                            (
                                "message",
                                JsonValue::String(format!("Method not found: {}", method)),
                            ),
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

const MAX_RPC_LINE_BYTES: usize = 16 * 1024 * 1024;

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    limit: usize,
) -> io::Result<Option<bool>> {
    buf.clear();
    let mut overflow = false;
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            if buf.is_empty() && !overflow {
                return Ok(None);
            }
            return Ok(Some(overflow));
        }
        if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
            let chunk = &avail[..nl];
            if !overflow {
                if buf.len().saturating_add(chunk.len()) <= limit {
                    buf.extend_from_slice(chunk);
                } else {
                    buf.clear();
                    overflow = true;
                }
            }
            reader.consume(nl + 1);
            return Ok(Some(overflow));
        }
        let len = avail.len();
        if !overflow {
            if buf.len().saturating_add(len) <= limit {
                buf.extend_from_slice(avail);
            } else {
                buf.clear();
                overflow = true;
            }
        }
        reader.consume(len);
    }
}

pub fn serve_stdio() {
    let base = zragy_home();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut out = stdout.lock();
    let mut line_buf = Vec::new();
    while let Ok(Some(overflow)) = read_bounded_line(&mut reader, &mut line_buf, MAX_RPC_LINE_BYTES)
    {
        if overflow {
            let err_resp = obj(vec![
                ("jsonrpc", JsonValue::String("2.0".to_string())),
                ("id", JsonValue::Null),
                (
                    "error",
                    obj(vec![
                        ("code", JsonValue::Number(-32600.0)),
                        (
                            "message",
                            JsonValue::String("Request exceeds 16 MiB limit".to_string()),
                        ),
                    ]),
                ),
            ])
            .to_json_string();
            if writeln!(out, "{}", err_resp).is_err() || out.flush().is_err() {
                break;
            }
            continue;
        }
        let line = String::from_utf8_lossy(&line_buf);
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
