// Clean-room PreInvocation hook logic emitting strict PreInvocationHookResult protojson.

use crate::json::{obj, parse_json, JsonValue};
use crate::storage::{
    load_accounts, load_config, load_relay, now_ms, pick_ready_account, save_relay,
};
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
        "edit ",
        "ubah ",
        "build",
        "compile",
        "cargo ",
        "git ",
        "test ",
        "perbaiki file",
        "hapus file",
        "jalankan ",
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

    let conv_id = input
        .get("conversationId")
        .and_then(|v| v.as_str())
        .unwrap_or("default");
    let last_input = input
        .get("lastUserInput")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();

    let cfg = load_config(base);
    let mut state = load_relay(base, conv_id, &cfg.default_model);
    let accounts = load_accounts(base);
    let now = now_ms();

    if let Some((cmd, rest)) = parse_slash_command(last_input) {
        if cmd == "/zragy-off" {
            state.relay_enabled = false;
            if !state.gemini_conversation_id.is_empty() {
                state.dirty_since_off = true;
            }
            let _ = save_relay(base, &state);
            let msg = if state.gemini_conversation_id.is_empty() {
                "ZRagy OFF. Kembali ke model Antigravity lokal."
            } else {
                "ZRagy OFF. Kembali ke model Antigravity lokal. Ikatan percakapan Gemini Web tetap tersimpan."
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
                .unwrap_or("(belum ada akun)");
            let req_today = active_acc.map(|a| a.requests_today).unwrap_or(0);
            let conv_label = if state.gemini_conversation_id.is_empty() {
                "(belum terikat)"
            } else {
                state.gemini_conversation_id.as_str()
            };
            let md = format!(
                "**ZRagy Status**\n- Relay: `{}`\n- Model: `{}`\n- Akun aktif: `{}`\n- Request lokal hari ini: `{}`\n- Ikatan Gemini Web: `{}`\n- Delta belum tersinkron: `{}`",
                if state.relay_enabled { "ON" } else { "OFF" },
                state.model,
                acc_label,
                req_today,
                conv_label,
                if state.dirty_since_off { "ya" } else { "tidak" }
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
                    Some("ZRagy reset. Ikatan percakapan Gemini Web lama dihapus."),
                )],
                true,
            );
        }

        // Activate /zragy or /zragy-<slug>.
        let requested_model = if let Some(slug) = cmd.strip_prefix("/zragy-") {
            if !slug.is_empty() {
                slug.to_string()
            } else {
                cfg.default_model.clone()
            }
        } else {
            cfg.default_model.clone()
        };

        state.relay_enabled = true;
        state.model = requested_model.clone();
        if let Some(acc) = pick_ready_account(&accounts, &cfg.active_account_id, now) {
            state.account_email = acc.email.clone();
        }
        let _ = save_relay(base, &state);

        let sync_hint = if !state.prior_synced {
            " Sertakan ringkasan singkat percakapan awal di parameter `prior_context` (sekali saja)."
        } else if state.dirty_since_off {
            " Sertakan ringkasan perubahan lokal terbaru sejak /zragy-off di parameter `local_context` (sekali saja)."
        } else {
            ""
        };
        let prompt_note = if rest.is_empty() {
            format!(
                "ZRagy aktif (model `{}`). Sampaikan ke user bahwa mode ZRagy sudah aktif, atau teruskan pesan berikutnya ke subagent `flash_lite` -> MCP `zragy_relay_chat`.{}",
                requested_model, sync_hint
            )
        } else {
            format!(
                "ZRagy aktif (model `{}`). Delegasikan pesan user ke subagent ringan `flash_lite` untuk memanggil MCP `zragy_relay_chat` dengan `session_key=\"{}\"` dan `model=\"{}\"`.{}",
                requested_model, state.session_key, requested_model, sync_hint
            )
        };
        return hook_result(vec![system_step(&prompt_note, None)], false);
    }

    // Normal (non-slash) message.
    if !state.relay_enabled && cfg.default_relay {
        state.relay_enabled = true;
        let _ = save_relay(base, &state);
    }

    if state.relay_enabled {
        if looks_like_local_exec(last_input) {
            let warn = "Mode ZRagy aktif. Untuk edit/build/test lokal, ketik `/zragy-off` agar model Antigravity lokal mengeksekusinya (ikatan percakapan tetap tersimpan).";
            return hook_result(vec![system_step(warn, Some(warn))], false);
        }
        let sync_hint = if !state.prior_synced {
            " Sertakan `prior_context` singkat sekali saja."
        } else if state.dirty_since_off {
            " Sertakan `local_context` delta singkat sekali saja."
        } else {
            ""
        };
        let instr = format!(
            "Mode ZRagy aktif (model `{}`). Delegasikan pesan user ke subagent `flash_lite` -> MCP `zragy_relay_chat` (`session_key=\"{}\"`, `model=\"{}\"`).{}",
            state.model, state.session_key, state.model, sync_hint
        );
        return hook_result(vec![system_step(&instr, None)], false);
    }

    // Relay OFF: if already bound to a Gemini Web conversation, mark dirty for next resume.
    if !state.gemini_conversation_id.is_empty() && !state.dirty_since_off {
        state.dirty_since_off = true;
        let _ = save_relay(base, &state);
    }
    "{}".to_string()
}
