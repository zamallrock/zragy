// Clean-room PreInvocation hook logic emitting strict PreInvocationHookResult protojson.

use crate::json::{obj, parse_json, JsonValue};
use crate::storage::{
    load_accounts, load_config, load_relay, now_ms, pick_ready_account, relay_exists, save_relay,
    sync_dynamic_model_skills_if_changed,
};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

fn system_step(model_text: &str, user_markdown: Option<&str>) -> JsonValue {
    let mut inner = vec![("systemMessage", JsonValue::String(model_text.to_string()))];
    if let Some(md) = user_markdown {
        inner.push((
            "metadata",
            obj(vec![("user_markdown", JsonValue::String(md.to_string()))]),
        ));
    }
    obj(vec![("systemMessage", obj(inner))])
}

fn hook_result(steps: Vec<JsonValue>, terminate: bool) -> String {
    let mut pairs = vec![("injectSteps", JsonValue::Array(steps))];
    if terminate {
        pairs.push((
            "terminationBehavior",
            JsonValue::String("terminate".to_string()),
        ));
    }
    obj(pairs).to_json_string()
}

fn looks_like_local_exec(prompt: &str) -> bool {
    let lower = prompt.to_ascii_lowercase();
    let triggers = [
        "edit file",
        "ubah file",
        "build apk",
        "compile",
        "cargo ",
        "git ",
        "hapus file",
        "jalankan ",
        "perbaiki file",
        "run test",
    ];
    triggers.iter().any(|t| lower.contains(t))
}

fn parse_slash_command(trimmed: &str) -> Option<(&str, &str)> {
    let first_ws = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let cmd = &trimmed[..first_ws];
    let rest = trimmed[first_ws..].trim();
    if cmd == "/zragy" || cmd == "/zragy-off" || cmd.starts_with("/zragy-") {
        Some((cmd, rest))
    } else {
        None
    }
}

fn is_non_user_wakeup(input: &JsonValue) -> bool {
    let tpath = input
        .get("transcriptPath")
        .or_else(|| input.get("transcript_path"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if tpath.is_empty() {
        return false;
    }
    let mut f = match File::open(tpath) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let len = match f.metadata() {
        Ok(m) => m.len(),
        Err(_) => return false,
    };
    let start = len.saturating_sub(8192);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&buf);
    let last_line = match text.lines().rev().find(|l| !l.trim().is_empty()) {
        Some(l) => l.trim(),
        None => return false,
    };
    let val = match parse_json(last_line) {
        Ok(v) => v,
        Err(_) => return false,
    };
    match val.get("type").and_then(|v| v.as_str()) {
        Some(t) => t != "USER_INPUT",
        None => false,
    }
}

pub fn handle_pre_invocation(base: &Path, stdin_json: &str) -> String {
    let input = match parse_json(stdin_json) {
        Ok(v) => v,
        Err(_) => return "{}".to_string(),
    };

    // Debounce strictly on invocationNum == 0 (PreInvocation fires before every model call).
    let inv_num = input
        .get("invocationNum")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if inv_num != 0 {
        return "{}".to_string();
    }

    // Never hijack subagents.
    let parent_conv = input
        .get("parentConversationId")
        .or_else(|| input.get("parent_conversation_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if !parent_conv.is_empty() {
        return "{}".to_string();
    }

    // Fast (<1ms when unchanged) dynamic model skill sync following active account.
    let _ = sync_dynamic_model_skills_if_changed(base);

    let conv_id = input
        .get("conversationId")
        .or_else(|| input.get("conversation_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("default");
    let last_input = input
        .get("lastUserInput")
        .or_else(|| input.get("last_user_input"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();

    if last_input.is_empty() {
        return "{}".to_string();
    }

    // Skip duplicate hook injections triggered by subagent/task wakeups instead of a new user turn.
    if is_non_user_wakeup(&input) {
        return "{}".to_string();
    }

    let cfg = load_config(base);
    let mut state = load_relay(base, conv_id, &cfg.default_model);
    let accounts = load_accounts(base);
    let now = now_ms();

    if let Some((cmd, rest)) = parse_slash_command(last_input) {
        if cmd == "/zragy-off" {
            state.relay_enabled = false;
            state.explicit_off = true;
            if !state.gemini_conversation_id.is_empty() {
                state.dirty_since_off = true;
            }
            let _ = save_relay(base, &state);
            let msg = if state.gemini_conversation_id.is_empty() {
                "ZRagy OFF. Returned to local Antigravity model."
            } else {
                "ZRagy OFF. Returned to local Antigravity model (Gemini Web binding preserved)."
            };
            return hook_result(vec![system_step("", Some(msg))], true);
        }

        if cmd == "/zragy-status" || (cmd == "/zragy" && rest.eq_ignore_ascii_case("status")) {
            let active_acc = pick_ready_account(&accounts, &cfg.active_account_id, now);
            let acc_label = active_acc
                .map(|a| {
                    if a.email.is_empty() {
                        a.id.as_str()
                    } else {
                        a.email.as_str()
                    }
                })
                .unwrap_or("(none)");
            let req_today = active_acc.map(|a| a.requests_today).unwrap_or(0);
            let conv_label = if state.gemini_conversation_id.is_empty() {
                "(unbound)"
            } else {
                state.gemini_conversation_id.as_str()
            };
            let agent_label = if active_acc.map(|a| a.agent_supported).unwrap_or(false) {
                "supported"
            } else {
                "fallback (/app)"
            };
            let transport_label = if state.last_transport.is_empty() {
                "auto"
            } else {
                state.last_transport.as_str()
            };
            let md = format!(
                "**ZRagy Status**\n- Relay: `{}`\n- Model: `{}`\n- Active account: `{}`\n- Agent (/agent): `{}`\n- Last transport: `{}`\n- Local requests today: `{}`\n- Gemini Web binding: `{}`\n- Unsynced local delta: `{}`",
                if state.relay_enabled { "ON" } else { "OFF" },
                state.model,
                acc_label,
                agent_label,
                transport_label,
                req_today,
                conv_label,
                if state.dirty_since_off { "yes" } else { "no" }
            );
            return hook_result(vec![system_step("", Some(&md))], true);
        }

        if cmd == "/zragy-reset" || (cmd == "/zragy" && rest.eq_ignore_ascii_case("reset")) {
            state.gemini_conversation_id.clear();
            state.parent_request_id.clear();
            state.parent_response_id.clear();
            state.prior_synced = false;
            state.dirty_since_off = false;
            let _ = save_relay(base, &state);
            return hook_result(
                vec![system_step(
                    "",
                    Some("ZRagy reset. Cleared previous Gemini Web conversation binding."),
                )],
                true,
            );
        }

        if cmd == "/zragy-login"
            || (cmd == "/zragy"
                && (rest.eq_ignore_ascii_case("login")
                    || rest.to_ascii_lowercase().starts_with("login ")))
        {
            let cookies_arg = if cmd == "/zragy-login" {
                rest.trim()
            } else {
                rest[5..].trim()
            };
            let call_note = if cookies_arg.is_empty() {
                "Call zragy_account (server: zragy_zragy, args: {\"action\": \"login\"}) without changing relay state. Report email and synced model count (never print cookies). On headless Android, direct user to Settings > Application ZR > ZRagy (Gemini Web).".to_string()
            } else {
                format!(
                    "Call zragy_account (server: zragy_zragy, args: {{\"action\": \"login\", \"cookies_path\": \"{}\"}}) without changing relay state. Report email and synced model count (never print cookies).",
                    cookies_arg.replace('\\', "\\\\").replace('"', "\\\"")
                )
            };
            return hook_result(vec![system_step(&call_note, None)], false);
        }

        // Activate /zragy or /zragy-<slug>.
        let requested_model = if let Some(slug) = cmd.strip_prefix("/zragy-") {
            match slug.to_ascii_lowercase().as_str() {
                "banana" | "nano-banana" | "nanobanana" | "image" | "imagen" => {
                    "banana".to_string()
                }
                "veo" | "video" => "veo".to_string(),
                "" => cfg.default_model.clone(),
                _ => slug.to_string(),
            }
        } else {
            cfg.default_model.clone()
        };

        let is_banana = requested_model == "banana";
        let is_veo = requested_model == "veo";
        state.relay_enabled = true;
        state.explicit_off = false;
        state.model = requested_model.clone();
        if let Some(acc) = pick_ready_account(&accounts, &cfg.active_account_id, now) {
            state.account_email = acc.email.clone();
        }
        let _ = save_relay(base, &state);

        let sync_tag = if !state.prior_synced {
            ", sync: prior_context"
        } else if state.dirty_since_off {
            ", sync: local_context"
        } else {
            ""
        };
        let prompt_note = if is_veo {
            if rest.is_empty() {
                format!(
                    "ZRagy mode: Google Veo locked (session_key: {}, server: zragy_zragy). Confirm to user; relay next prompts via flash_lite -> zragy_generate_video per ZRagy Plugin Rules.",
                    state.session_key
                )
            } else {
                format!(
                    "ZRagy mode: Google Veo locked (session_key: {}, server: zragy_zragy). Delegate via flash_lite -> zragy_generate_video per ZRagy Plugin Rules.",
                    state.session_key
                )
            }
        } else if is_banana {
            if rest.is_empty() {
                format!(
                    "ZRagy mode: Nano Banana 3 locked (session_key: {}, server: zragy_zragy). Confirm to user; relay next prompts via flash_lite -> zragy_generate_image per ZRagy Plugin Rules.",
                    state.session_key
                )
            } else {
                format!(
                    "ZRagy mode: Nano Banana 3 locked (session_key: {}, server: zragy_zragy). Delegate via flash_lite -> zragy_generate_image per ZRagy Plugin Rules.",
                    state.session_key
                )
            }
        } else if rest.is_empty() {
            format!(
                "ZRagy relay ON (model: {}, session_key: {}, server: zragy_zragy{}). Confirm to user and relay subsequent messages via flash_lite -> zragy_relay_chat per ZRagy Plugin Rules.",
                requested_model, state.session_key, sync_tag
            )
        } else {
            format!(
                "ZRagy relay ON (model: {}, session_key: {}, server: zragy_zragy{}). MANDATORY: do NOT answer directly; delegate via flash_lite -> zragy_relay_chat / zragy_generate_image / zragy_generate_video per ZRagy Plugin Rules.",
                requested_model, state.session_key, sync_tag
            )
        };
        return hook_result(vec![system_step(&prompt_note, None)], false);
    }

    // Normal (non-slash) message.
    let initial_steps = input
        .get("initialNumSteps")
        .or_else(|| input.get("initial_num_steps"))
        .and_then(|v| v.as_u64());
    let is_new_chat = initial_steps.map(|n| n <= 3).unwrap_or(true);
    if !state.relay_enabled
        && !state.explicit_off
        && cfg.default_relay
        && !relay_exists(base, conv_id)
        && is_new_chat
    {
        state.relay_enabled = true;
        let _ = save_relay(base, &state);
    }

    if state.relay_enabled {
        if looks_like_local_exec(last_input) {
            let warn = "ZRagy mode is active. For local file edits, builds, or tests, run `/zragy-off` so the local Antigravity model can execute them (Gemini Web binding is preserved).";
            return hook_result(vec![system_step(warn, Some(warn))], false);
        }
        let sync_tag = if !state.prior_synced {
            ", sync: prior_context"
        } else if state.dirty_since_off {
            ", sync: local_context"
        } else {
            ""
        };
        let instr = if state.model == "veo" {
            format!(
                "ZRagy mode: Google Veo locked (session_key: {}, server: zragy_zragy). Delegate via flash_lite -> zragy_generate_video per ZRagy Plugin Rules.",
                state.session_key
            )
        } else if state.model == "banana" {
            format!(
                "ZRagy mode: Nano Banana 3 locked (session_key: {}, server: zragy_zragy). Delegate via flash_lite -> zragy_generate_image per ZRagy Plugin Rules.",
                state.session_key
            )
        } else {
            format!(
                "ZRagy relay ON (model: {}, session_key: {}, server: zragy_zragy{}). MANDATORY: do NOT answer directly; delegate via flash_lite -> zragy_relay_chat / zragy_generate_image / zragy_generate_video per ZRagy Plugin Rules.",
                state.model, state.session_key, sync_tag
            )
        };
        return hook_result(vec![system_step(&instr, None)], false);
    }

    // Relay OFF: if already bound to a Gemini Web conversation, mark dirty for next resume.
    if !state.gemini_conversation_id.is_empty() && !state.dirty_since_off {
        state.dirty_since_off = true;
        let _ = save_relay(base, &state);
    }
    "{}".to_string()
}
