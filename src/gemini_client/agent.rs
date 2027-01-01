// Gemini Web /agent GraphQL subscription transport and protobuf extension builders.

use super::{
    clean_reply_text, collect_generated_images, curl_request, curl_request_meta,
    fetch_session_meta, is_valid_mode_id, AgentChatOutcome, ChatReply, ClientError, GeneratedImage,
    CLIENT_CAPABILITIES_IDS,
};
use crate::desktop_login::base64_encode;
use crate::json::{obj, parse_json, JsonValue};

pub fn fetch_graphql_xsrf(cookie: &str) -> Result<String, ClientError> {
    let headers = vec![
        ("Accept", "text/plain".to_string()),
        ("Origin", "https://gemini.google.com".to_string()),
        ("Referer", "https://gemini.google.com/".to_string()),
    ];
    let (code, body) = curl_request(
        "https://gemini.google.com/_/BardChatUi/graphql/xsrfToken",
        cookie,
        None,
        None,
        &headers,
        20,
        None,
        false,
    )?;
    let tok = body.trim().trim_matches(|c| c == '\r' || c == '\n');
    if code != 200
        || tok.is_empty()
        || tok.starts_with('<')
        || tok.contains('\n')
        || tok.contains('\r')
        || tok.len() > 512
    {
        return Err(ClientError::Parse(format!(
            "invalid GraphQL XSRF token response (HTTP {})",
            code
        )));
    }
    Ok(tok.to_string())
}

pub fn parse_thinking_level(effort: &str) -> (&'static str, u32) {
    match effort.trim().to_ascii_lowercase().as_str() {
        "low" | "standard" => ("THINKING_LEVEL_STANDARD", 1),
        "medium" => ("THINKING_LEVEL_MEDIUM", 4),
        "high" | "extended" => ("THINKING_LEVEL_EXTENDED", 2),
        "max" | "xhigh" | "deep" | "deep-think" => ("THINKING_LEVEL_DEEP_THINK", 3),
        _ => ("THINKING_LEVEL_UNSPECIFIED", 0),
    }
}

pub fn mode_category_enum(num: u32) -> &'static str {
    match num {
        1 => "MODE_CATEGORY_FAST",
        2 => "MODE_CATEGORY_THINKING",
        3 => "MODE_CATEGORY_PRO",
        4 => "MODE_CATEGORY_AUTO",
        5 => "MODE_CATEGORY_FAST_DYNAMIC_THINKING",
        6 => "MODE_CATEGORY_FLASH_LITE",
        7 => "MODE_CATEGORY_FLASH_PLUS",
        8 => "MODE_CATEGORY_ULTRA",
        _ => "",
    }
}

fn proto_varint(mut n: u64, out: &mut Vec<u8>) {
    loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        if n != 0 {
            out.push(b | 0x80);
        } else {
            out.push(b);
            break;
        }
    }
}

fn proto_pv(field: u64, val: u64, out: &mut Vec<u8>) {
    proto_varint(field << 3, out);
    proto_varint(val, out);
}

fn proto_pb(field: u64, data: &[u8], out: &mut Vec<u8>) {
    proto_varint((field << 3) | 2, out);
    proto_varint(data.len() as u64, out);
    out.extend_from_slice(data);
}

fn proto_ps(field: u64, s: &str, out: &mut Vec<u8>) {
    proto_pb(field, s.as_bytes(), out);
}

fn proto_pp(field: u64, vals: &[u32], out: &mut Vec<u8>) {
    let mut inner = Vec::new();
    for &v in vals {
        proto_varint(v as u64, &mut inner);
    }
    proto_pb(field, &inner, out);
}

fn gen_uuid_v4() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id() as u64;
    let mut s1 = nanos ^ (pid.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut s2 = seq.wrapping_mul(0xBF58_476D_1CE4_E5B9) ^ nanos.rotate_left(17);
    s1 = s1.wrapping_add(0x94D0_49BB_1331_11EB);
    s2 = s2.wrapping_add(0xD6E8_FEB8_6659_FD93);
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&s1.to_le_bytes());
    b[8..].copy_from_slice(&s2.to_le_bytes());
    b[6] = (b[6] & 0x0F) | 0x40;
    b[8] = (b[8] & 0x3F) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3],
        b[4], b[5],
        b[6], b[7],
        b[8], b[9],
        b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub fn build_ext_525001261(
    bl: &str,
    locale: &str,
    timezone: &str,
    mode_category_num: u32,
    thinking_level_num: u32,
    mode_id: &str,
) -> String {
    let eff_locale = if locale.trim().is_empty() {
        "en-US"
    } else {
        locale.trim()
    };
    let eff_tz = if timezone.trim().is_empty() {
        "UTC"
    } else {
        timezone.trim()
    };
    let mut raw = Vec::with_capacity(128);
    proto_pv(1, 1, &mut raw);
    if !mode_id.trim().is_empty() {
        proto_ps(5, mode_id.trim(), &mut raw);
    }
    proto_ps(7, eff_locale, &mut raw);
    proto_pp(9, CLIENT_CAPABILITIES_IDS, &mut raw);
    if mode_category_num > 0 {
        proto_pv(15, mode_category_num as u64, &mut raw);
    }
    if thinking_level_num > 0 {
        proto_pv(16, thinking_level_num as u64, &mut raw);
    }
    proto_ps(17, &gen_uuid_v4(), &mut raw);
    let mut bl_inner = Vec::new();
    proto_ps(1, bl, &mut bl_inner);
    proto_pb(18, &bl_inner, &mut raw);
    proto_ps(28, eff_tz, &mut raw);
    base64_encode(&raw)
}

pub fn decode_graphql_stream_objects(raw: &str) -> Vec<JsonValue> {
    let trimmed = raw.trim_start();
    let without_xssi = trimmed
        .strip_prefix(")]}'")
        .map(|s| s.trim_start())
        .unwrap_or(trimmed);
    let start_slice = if let Some(rest) = without_xssi.strip_prefix('[') {
        rest
    } else {
        without_xssi
    };

    let mut out = Vec::new();
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut obj_start: Option<usize> = None;

    for (idx, ch) in start_slice.char_indices() {
        if depth > 0 {
            if in_string {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
                continue;
            }
            if ch == '"' {
                in_string = true;
                continue;
            }
            if ch == '{' || ch == '[' {
                depth += 1;
            } else if ch == '}' || ch == ']' {
                depth -= 1;
                if depth == 0 {
                    if let Some(s) = obj_start.take() {
                        let slice = &start_slice[s..idx + ch.len_utf8()];
                        if let Ok(val) = parse_json(slice) {
                            out.push(val);
                        }
                    }
                }
            }
            continue;
        }
        if ch == '{' {
            obj_start = Some(idx);
            depth = 1;
            in_string = false;
            escaped = false;
        } else if ch == ']' {
            break;
        }
    }
    out
}

fn extract_gql_error_code(err: &JsonValue) -> String {
    if let Some(c) = err.get("code") {
        if let Some(n) = c.as_u64() {
            return n.to_string();
        }
        if let Some(s) = c.as_str() {
            if !s.trim().is_empty() {
                return s.trim().to_string();
            }
        }
    }
    if let Some(details) = err.get("details").and_then(|v| v.as_array()) {
        for d in details {
            if let Some(bc) = d
                .get("metadata")
                .and_then(|m| m.get("bard_error_code"))
                .and_then(|v| {
                    v.as_str()
                        .map(|s| s.to_string())
                        .or_else(|| v.as_u64().map(|n| n.to_string()))
                })
            {
                return bc;
            }
            if let Some(c) = d.get("code") {
                if let Some(n) = c.as_u64() {
                    return n.to_string();
                }
                if let Some(s) = c.as_str() {
                    return s.to_string();
                }
            }
        }
    }
    if let Some(status) = err.get("extensions").and_then(|e| e.get("status")) {
        let code = extract_gql_error_code(status);
        if !code.is_empty() {
            return code;
        }
    }
    if let Some(s) = err.get("status").and_then(|v| v.as_str()) {
        return s.trim().to_string();
    }
    String::new()
}

fn collect_ast_text(val: &JsonValue, out: &mut String) {
    match val {
        JsonValue::Object(map) => {
            if let Some(JsonValue::String(t)) = map.get("text") {
                out.push_str(t);
            }
            for (k, v) in map {
                if k == "constrainedChildren" || k == "children" {
                    collect_ast_text(v, out);
                }
            }
        }
        JsonValue::Array(arr) => {
            for item in arr {
                collect_ast_text(item, out);
            }
        }
        _ => {}
    }
}

pub fn parse_graphql_agent_reply(
    raw: &str,
    fallback_conv: &str,
    fallback_req: &str,
    fallback_resp: &str,
) -> Result<ChatReply, ClientError> {
    let items = decode_graphql_stream_objects(raw);
    let mut conv_id = fallback_conv.to_string();
    let mut req_id = fallback_req.to_string();
    let mut resp_id = fallback_resp.to_string();
    let mut best_text = String::new();
    let mut has_done_text = false;
    let mut image_urls: Vec<String> = Vec::new();
    let mut first_err: Option<(String, String)> = None;

    for item in &items {
        if let Some(errs) = item.get("errors").and_then(|v| v.as_array()) {
            for e in errs {
                if first_err.is_none() {
                    let code = extract_gql_error_code(e);
                    let msg = e
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("GraphQL error")
                        .to_string();
                    first_err = Some((code, msg));
                }
            }
        }
        if let Some(e) = item.get("error") {
            if first_err.is_none() {
                if let Some(s) = e.as_str() {
                    first_err = Some((String::new(), s.to_string()));
                } else {
                    let code = extract_gql_error_code(e);
                    let msg = e
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("GraphQL error")
                        .to_string();
                    first_err = Some((code, msg));
                }
            }
        }

        let gen = match item.get("data").and_then(|d| d.get("generate")) {
            Some(g) => g,
            None => continue,
        };
        if let Some(e) = gen.get("error") {
            if !matches!(e, JsonValue::Null) && first_err.is_none() {
                let code = extract_gql_error_code(e);
                let msg = e
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("generate error")
                    .to_string();
                first_err = Some((code, msg));
            }
        }
        if let Some(c) = gen.get("conversationId").and_then(|v| v.as_str()) {
            if !c.is_empty() {
                conv_id = c.to_string();
            }
        }
        if let Some(r) = gen.get("requestId").and_then(|v| v.as_str()) {
            if !r.is_empty() {
                req_id = r.to_string();
            }
        }
        if let Some(c) = gen
            .get("conversation")
            .and_then(|cv| cv.get("conversationId").or_else(|| cv.get("id")))
            .and_then(|v| v.as_str())
        {
            if !c.is_empty() && conv_id.is_empty() {
                conv_id = c.to_string();
            }
        }

        let turn = match gen.get("turn") {
            Some(t) => t,
            None => continue,
        };
        if let Some(cti) = turn.get("currentTurnIdentifiers") {
            if let Some(c) = cti.get("conversationId").and_then(|v| v.as_str()) {
                if !c.is_empty() {
                    conv_id = c.to_string();
                }
            }
            if let Some(r) = cti.get("requestId").and_then(|v| v.as_str()) {
                if !r.is_empty() {
                    req_id = r.to_string();
                }
            }
            if let Some(rp) = cti.get("responseId").and_then(|v| v.as_str()) {
                if !rp.is_empty() {
                    resp_id = rp.to_string();
                }
            }
        }
        let resp = turn.get("response").unwrap_or(turn);
        collect_generated_images(resp, &mut image_urls);
        let selected_id = resp
            .get("selectedResponseId")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !selected_id.is_empty() {
            resp_id = selected_id.to_string();
        } else if let Some(rp) = resp.get("responseId").and_then(|v| v.as_str()) {
            if !rp.is_empty() {
                resp_id = rp.to_string();
            }
        }

        let mut frame_text = String::new();
        if let Some(mr_list) = resp.get("modelResponses").and_then(|v| v.as_array()) {
            let chosen = mr_list
                .iter()
                .find(|m| {
                    !selected_id.is_empty()
                        && m.get("responseId").and_then(|v| v.as_str()) == Some(selected_id)
                })
                .or_else(|| mr_list.first());
            if let Some(mr) = chosen {
                if let Some(rp) = mr.get("responseId").and_then(|v| v.as_str()) {
                    if !rp.is_empty() && selected_id.is_empty() {
                        resp_id = rp.to_string();
                    }
                }
                if let Some(md) = mr.get("markdownResponse").and_then(|v| v.as_str()) {
                    if !md.trim().is_empty() {
                        frame_text = md.to_string();
                    }
                }
                if frame_text.is_empty() {
                    if let Some(tr) = mr.get("textResponse") {
                        if let Some(t) = tr.get("text").and_then(|v| v.as_str()) {
                            if !t.trim().is_empty() {
                                frame_text = t.to_string();
                            }
                        } else if let Some(t) = tr.as_str() {
                            if !t.trim().is_empty() {
                                frame_text = t.to_string();
                            }
                        }
                    }
                }
            }
        }
        if frame_text.is_empty() {
            if let Some(children) = resp
                .get("selectedParsedResponse")
                .and_then(|s| s.get("constrainedChildren"))
            {
                let mut ast_buf = String::new();
                collect_ast_text(children, &mut ast_buf);
                if !ast_buf.trim().is_empty() {
                    frame_text = ast_buf;
                }
            }
        }
        let is_done_phase = gen.get("phase").and_then(|v| v.as_str()) == Some("DONE");
        if !frame_text.trim().is_empty() {
            if is_done_phase {
                best_text = frame_text;
                has_done_text = true;
            } else if !has_done_text && frame_text.len() >= best_text.len() {
                best_text = frame_text;
            }
        }
    }

    let images: Vec<GeneratedImage> = image_urls
        .into_iter()
        .enumerate()
        .map(|(i, url)| GeneratedImage {
            url,
            alt: format!("Gemini Image {}", i + 1),
            saved_path: None,
        })
        .collect();
    let mut cleaned = clean_reply_text(&best_text);
    if !cleaned.is_empty() || !images.is_empty() {
        if cleaned.is_empty() {
            cleaned = "Gambar berhasil dibuat oleh Gemini Web.".to_string();
        }
        return Ok(ChatReply {
            text: cleaned,
            conversation_id: conv_id,
            request_id: req_id,
            response_id: resp_id,
            images,
        });
    }

    if let Some((code, msg)) = first_err {
        let up = code.to_ascii_uppercase();
        let detail = if code.is_empty() {
            msg
        } else {
            format!("code {}: {}", code, msg)
        };
        if matches!(
            up.as_str(),
            "429" | "8" | "1030" | "1037" | "1087" | "RESOURCE_EXHAUSTED"
        ) {
            return Err(ClientError::RateLimited429(detail));
        }
        if matches!(
            up.as_str(),
            "1061" | "7" | "16" | "401" | "403" | "UNAUTHENTICATED" | "PERMISSION_DENIED"
        ) {
            return Err(ClientError::AuthExpired(detail));
        }
        return Err(ClientError::Parse(detail));
    }

    Err(ClientError::Parse(
        "empty reply from Gemini /agent GraphQL stream".to_string(),
    ))
}

fn is_xsrf_400(code: u16, body: &str) -> bool {
    if code != 400 {
        return false;
    }
    let lower = body.to_ascii_lowercase();
    lower.contains("xsrf") || lower.contains("invalid_argument")
}

pub fn should_retry_agent_xsrf(code: u16, body: &str, used_cached_xsrf: bool) -> bool {
    is_xsrf_400(code, body) || (used_cached_xsrf && code == 400)
}

#[allow(clippy::too_many_arguments)]
pub fn send_agent_chat(
    cookie: &str,
    cached_xsrf: &str,
    message: &str,
    model_id: &str,
    mode_category_num: u32,
    effort: &str,
    conv_id: &str,
    req_id: &str,
    resp_id: &str,
    context_prefix: &str,
) -> Result<AgentChatOutcome, ClientError> {
    let meta = fetch_session_meta(cookie)?;
    if !meta.agent_supported {
        return Err(ClientError::Parse("agent_unsupported".to_string()));
    }
    let used_cached_xsrf = !cached_xsrf.trim().is_empty();
    let mut xsrf = if used_cached_xsrf {
        cached_xsrf.trim().to_string()
    } else {
        fetch_graphql_xsrf(cookie)?
    };
    let full_prompt = if context_prefix.trim().is_empty() {
        message.to_string()
    } else {
        format!("{}\n\n{}", context_prefix.trim(), message)
    };
    let turn_id = gen_uuid_v4();
    let (thinking_enum, thinking_num) = parse_thinking_level(effort);
    let mode_cat_enum = mode_category_enum(mode_category_num);

    let identifiers = if conv_id.is_empty() {
        obj(vec![])
    } else if !req_id.is_empty() && !resp_id.is_empty() {
        obj(vec![
            ("conversationId", JsonValue::String(conv_id.to_string())),
            ("parentRequestId", JsonValue::String(req_id.to_string())),
            ("parentResponseId", JsonValue::String(resp_id.to_string())),
        ])
    } else {
        obj(vec![(
            "conversationId",
            JsonValue::String(conv_id.to_string()),
        )])
    };

    let mut req_pairs = vec![
        (
            "query",
            obj(vec![
                ("text", JsonValue::String(full_prompt)),
                ("isZeroStatePrompt", JsonValue::Bool(false)),
            ]),
        ),
        ("enableTokenStreaming", JsonValue::Bool(true)),
        ("disableQuiz", JsonValue::Bool(false)),
        (
            "clientCapabilities",
            JsonValue::Array(vec![
                JsonValue::String("AST".to_string()),
                JsonValue::String("MULTI_MODE_PICKER".to_string()),
            ]),
        ),
        ("isAgentChat", JsonValue::Bool(true)),
        (
            "userSelectedFeatureMode",
            JsonValue::String("FEATURE_MODE_REMY".to_string()),
        ),
        ("clientTurnId", JsonValue::String(turn_id.clone())),
        ("identifiers", identifiers),
    ];
    if is_valid_mode_id(model_id) {
        req_pairs.push(("requestedModeId", JsonValue::String(model_id.to_string())));
    }
    if !mode_cat_enum.is_empty() {
        req_pairs.push((
            "requestedModeCategory",
            JsonValue::String(mode_cat_enum.to_string()),
        ));
    }
    if thinking_num > 0 {
        req_pairs.push((
            "requestedThinkingLevel",
            JsonValue::String(thinking_enum.to_string()),
        ));
    }

    let body = obj(vec![
        (
            "querySignature",
            JsonValue::String(meta.gql_signature.clone()),
        ),
        (
            "variables",
            obj(vec![
                (
                    "input",
                    obj(vec![
                        ("request", obj(req_pairs)),
                        ("clientTurnId", JsonValue::String(turn_id)),
                    ]),
                ),
                ("turnConnections", JsonValue::Array(Vec::new())),
                ("sidebarConnections", JsonValue::Array(Vec::new())),
                ("isAgentDirectMessage", JsonValue::Bool(false)),
            ]),
        ),
    ])
    .to_json_string();

    let ext_hdr = build_ext_525001261(
        &meta.build_label,
        &meta.locale,
        "UTC",
        mode_category_num,
        thinking_num,
        model_id,
    );
    let url = "https://gemini.google.com/_/BardChatUi/graphql/schemas/GEMINI_WEB_GRAPHQL/executeSubscription";

    let build_headers = |tok: &str| -> Vec<(&str, String)> {
        vec![
            ("Origin", "https://gemini.google.com".to_string()),
            ("Referer", "https://gemini.google.com/".to_string()),
            ("Accept", "application/json".to_string()),
            ("X-Framework-XSRF-Token", tok.to_string()),
            ("x-goog-ext-525001261-bin", ext_hdr.clone()),
        ]
    };

    let (mut code, _eff, mut resp) = curl_request_meta(
        url,
        cookie,
        Some(&body),
        Some("application/json"),
        &build_headers(&xsrf),
        120,
        Some(45),
        true,
        false,
        true,
    )?;

    if should_retry_agent_xsrf(code, &resp, used_cached_xsrf) {
        if let Ok(fresh_xsrf) = fetch_graphql_xsrf(cookie) {
            xsrf = fresh_xsrf;
            let retry = curl_request_meta(
                url,
                cookie,
                Some(&body),
                Some("application/json"),
                &build_headers(&xsrf),
                120,
                Some(45),
                true,
                false,
                true,
            )?;
            code = retry.0;
            resp = retry.2;
        }
    }

    if code == 429 {
        return Err(ClientError::RateLimited429(
            "upstream /agent returned HTTP 429".to_string(),
        ));
    }
    if code == 401 || code == 403 {
        return Err(ClientError::AuthExpired(format!(
            "upstream /agent HTTP {}",
            code
        )));
    }
    if code >= 400 {
        return Err(ClientError::Parse(format!("upstream /agent HTTP {}", code)));
    }

    let reply = parse_graphql_agent_reply(&resp, conv_id, req_id, resp_id)?;
    Ok(AgentChatOutcome {
        reply,
        xsrf_token: xsrf,
        agent_supported: true,
        locale: meta.locale,
    })
}
