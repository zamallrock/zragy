// Clean-room HTTPS transport via `curl --config -` so cookies never leak in process argv.

use crate::json::{parse_json, JsonValue};
use crate::storage::ModelInfo;
use std::env;
use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct SessionMeta {
    pub csrf_token: String,
    pub build_label: String,
    pub session_id: String,
    pub email: String,
}

#[derive(Debug, Clone)]
pub struct ChatReply {
    pub text: String,
    pub conversation_id: String,
    pub request_id: String,
    pub response_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClientError {
    RateLimited429(String),
    AuthExpired(String),
    Network(String),
    Parse(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::RateLimited429(m) => write!(f, "rate limited (429): {}", m),
            ClientError::AuthExpired(m) => write!(f, "auth expired: {}", m),
            ClientError::Network(m) => write!(f, "network error: {}", m),
            ClientError::Parse(m) => write!(f, "parse error: {}", m),
        }
    }
}

fn curl_escape_cfg(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "")
        .replace('\n', "")
}

fn curl_request(
    url: &str,
    cookie: &str,
    post_body: Option<&str>,
    content_type: Option<&str>,
    extra_headers: &[(&str, String)],
    timeout_secs: u64,
    stall_timeout_secs: Option<u64>,
    allow_partial_timeout: bool,
) -> Result<(u16, String), ClientError> {
    let mut cfg = String::new();
    cfg.push_str(&format!("url = \"{}\"\n", curl_escape_cfg(url)));
    cfg.push_str("http1.1\n");
    cfg.push_str("silent\n");
    cfg.push_str("show-error\n");
    cfg.push_str("compressed\n");
    cfg.push_str(&format!("max-time = {}\n", timeout_secs));
    if let Some(st) = stall_timeout_secs {
        cfg.push_str("speed-limit = 100\n");
        cfg.push_str(&format!("speed-time = {}\n", st));
    }
    cfg.push_str("write-out = \"\\n__ZRAGY_HTTP__:%{http_code}\"\n");
    cfg.push_str("user-agent = \"Mozilla/5.0 (Linux; Android 14; Mobile) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36\"\n");
    if !cookie.trim().is_empty() {
        cfg.push_str(&format!("header = \"Cookie: {}\"\n", curl_escape_cfg(cookie)));
    }
    if let Some(ct) = content_type {
        cfg.push_str(&format!("header = \"Content-Type: {}\"\n", curl_escape_cfg(ct)));
    }
    for (k, v) in extra_headers {
        cfg.push_str(&format!(
            "header = \"{}: {}\"\n",
            curl_escape_cfg(k),
            curl_escape_cfg(v)
        ));
    }
    if let Some(body) = post_body {
        cfg.push_str(&format!("data-raw = \"{}\"\n", curl_escape_cfg(body)));
    }

    let mut cmd = Command::new("curl");
    cmd.arg("--config").arg("-");
    if let Ok(ca) = env::var("SSL_CERT_FILE") {
        if !ca.trim().is_empty() {
            cmd.env("SSL_CERT_FILE", ca);
        }
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| ClientError::Network(format!("spawn curl failed: {}", e)))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(cfg.as_bytes())
            .map_err(|e| ClientError::Network(format!("write curl config failed: {}", e)))?;
    }

    let out = child
        .wait_with_output()
        .map_err(|e| ClientError::Network(format!("wait curl failed: {}", e)))?;

    if !out.status.success() {
        let marker = "\n__ZRAGY_HTTP__:";
        if allow_partial_timeout && out.status.code() == Some(28) {
            let partial = String::from_utf8_lossy(&out.stdout).to_string();
            if partial.contains("wrb.fr") {
                let cleaned = if let Some(idx) = partial.rfind(marker) {
                    partial[..idx].to_string()
                } else {
                    partial
                };
                return Ok((200, cleaned));
            }
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(ClientError::Network(if stderr.is_empty() {
            format!("curl exit {}", out.status)
        } else {
            stderr
        }));
    }

    let full = String::from_utf8_lossy(&out.stdout).to_string();
    let marker = "\n__ZRAGY_HTTP__:";
    let (body, code) = if let Some(idx) = full.rfind(marker) {
        let code_str = full[idx + marker.len()..].trim();
        let code = code_str.parse::<u16>().unwrap_or(0);
        (full[..idx].to_string(), code)
    } else {
        (full, 0)
    };

    if code == 429 {
        return Err(ClientError::RateLimited429(
            "upstream returned HTTP 429".to_string(),
        ));
    }
    if code == 401 || code == 403 {
        return Err(ClientError::AuthExpired(format!("upstream HTTP {}", code)));
    }
    Ok((code, body))
}

fn extract_between(haystack: &str, prefix: &str, terminator: char) -> Option<String> {
    let idx = haystack.find(prefix)?;
    let rest = &haystack[idx + prefix.len()..];
    let end = rest.find(terminator)?;
    Some(rest[..end].to_string())
}

pub fn extract_email_from_html(html: &str) -> Option<String> {
    for marker in ["\"email\":\"", "\"oPEP7c\":\"", "aria-label=\"Google Account: "] {
        if let Some(idx) = html.find(marker) {
            let slice = &html[idx + marker.len()..];
            let end = slice
                .find(|c: char| c == '"' || c == ')' || c == ' ' || c == '<')
                .unwrap_or(slice.len().min(96));
            let cand = slice[..end].trim();
            if cand.contains('@') && cand.contains('.') && !cand.contains(' ') {
                return Some(cand.to_ascii_lowercase());
            }
        }
    }
    None
}

pub fn parse_session_meta_from_html(code: u16, html: &str, require_csrf: bool) -> Result<SessionMeta, ClientError> {
    if code == 302 || code == 303 {
        return Err(ClientError::AuthExpired(
            "redirected to Google login".to_string(),
        ));
    }
    let csrf_token = extract_between(html, "\"SNlM0e\":\"", '"')
        .unwrap_or_default();
    let build_label = extract_between(html, "\"cfb2h\":\"", '"')
        .unwrap_or_default();
    let session_id = extract_between(html, "\"FdrFJe\":\"", '"')
        .unwrap_or_default();
    let email = extract_email_from_html(html).unwrap_or_default();

    if csrf_token.is_empty() && require_csrf {
        return Err(ClientError::AuthExpired(
            "session token missing in Gemini page (cookie may be expired)".to_string(),
        ));
    }
    Ok(SessionMeta {
        csrf_token,
        build_label,
        session_id,
        email,
    })
}

pub fn fetch_session_meta(cookie: &str) -> Result<SessionMeta, ClientError> {
    let (code, html) = curl_request("https://gemini.google.com/app", cookie, None, None, &[], 20, None, false)?;
    parse_session_meta_from_html(code, &html, !cookie.is_empty())
}

pub fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

pub fn sync_models(cookie: &str) -> Result<(SessionMeta, Vec<ModelInfo>), ClientError> {
    let meta = fetch_session_meta(cookie)?;
    let url = format!(
        "https://gemini.google.com/_/BardChatUi/data/batchexecute?rpcids=otAQ7b&source-path=%2Fapp&bl={}&f.sid={}&rt=c",
        url_encode(&meta.build_label),
        url_encode(&meta.session_id)
    );
    let f_req = r#"[[["otAQ7b","[]",null,"generic"]]]"#;
    let body = format!(
        "f.req={}&at={}&",
        url_encode(f_req),
        url_encode(&meta.csrf_token)
    );
    let extra_headers = vec![
        ("Origin", "https://gemini.google.com".to_string()),
        ("Referer", "https://gemini.google.com/".to_string()),
        ("X-Same-Domain", "1".to_string()),
    ];
    let (_code, resp) = curl_request(
        &url,
        cookie,
        Some(&body),
        Some("application/x-www-form-urlencoded;charset=UTF-8"),
        &extra_headers,
        20,
        None,
        false,
    )?;
    let models = parse_models_from_batchexecute(&resp);
    Ok((meta, models))
}

pub fn parse_models_from_batchexecute(raw: &str) -> Vec<ModelInfo> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("[[") || !trimmed.contains("otAQ7b") {
            continue;
        }
        if let Ok(val) = parse_json(trimmed) {
            find_ot_aq7b_payloads(&val, &mut out);
        }
    }
    out.sort_by(|a, b| b.tier.cmp(&a.tier).then_with(|| a.slug.cmp(&b.slug)));
    out.dedup_by(|a, b| a.mode_id == b.mode_id);
    out
}

fn find_ot_aq7b_payloads(val: &JsonValue, out: &mut Vec<ModelInfo>) {
    if let Some(arr) = val.as_array() {
        if arr.get(1).and_then(|v| v.as_str()) == Some("otAQ7b") {
            if let Some(payload_str) = arr.get(2).and_then(|v| v.as_str()) {
                if let Ok(payload) = parse_json(payload_str) {
                    collect_models_recursive(&payload, out);
                    return;
                }
            }
        }
        for item in arr {
            find_ot_aq7b_payloads(item, out);
        }
    }
}

fn collect_models_recursive(val: &JsonValue, out: &mut Vec<ModelInfo>) {
    match val {
        JsonValue::Array(arr) => {
            if arr.len() >= 2 {
                if let (Some(id), Some(name)) = (arr[0].as_str(), arr[1].as_str()) {
                    let is_hex16 = id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit());
                    let trimmed_name = name.trim();
                    let name_is_hex16 = trimmed_name.len() == 16
                        && trimmed_name.chars().all(|c| c.is_ascii_hexdigit());
                    if is_hex16 && !trimmed_name.is_empty() && !name_is_hex16 {
                        let slug = slugify(trimmed_name);
                        let tier = infer_tier(&slug);
                        out.push(ModelInfo {
                            mode_id: id.to_string(),
                            slug: if slug.is_empty() { id.to_string() } else { slug },
                            display_name: trimmed_name.to_string(),
                            tier,
                        });
                    }
                }
            }
            for item in arr {
                collect_models_recursive(item, out);
            }
        }
        JsonValue::Object(map) => {
            for v in map.values() {
                collect_models_recursive(v, out);
            }
        }
        _ => {}
    }
}

fn infer_tier(slug: &str) -> u32 {
    if slug.contains("carbon") || slug.contains("ultra") {
        90
    } else if slug == "auto" || slug == "otomatis" {
        85
    } else if slug.contains("helium") || slug.contains("flash") {
        75
    } else if slug.contains("neon") || slug.contains("pro") {
        65
    } else {
        60
    }
}

pub fn pick_model<'a>(models: &'a [ModelInfo], requested: &str) -> Option<&'a ModelInfo> {
    if models.is_empty() {
        return None;
    }
    let req = requested.trim().to_ascii_lowercase();
    if req.is_empty() || req == "auto-best" {
        return models.iter().max_by_key(|m| m.tier);
    }
    models
        .iter()
        .find(|m| m.mode_id.eq_ignore_ascii_case(&req))
        .or_else(|| models.iter().find(|m| m.slug.eq_ignore_ascii_case(&req)))
        .or_else(|| models.iter().find(|m| m.slug.contains(&req)))
        .or_else(|| models.iter().max_by_key(|m| m.tier))
}

pub fn is_valid_mode_id(mode_id: &str) -> bool {
    mode_id.len() == 16 && mode_id.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn build_model_header(model_id: &str) -> Option<String> {
    if is_valid_mode_id(model_id) {
        Some(format!(
            "[1,null,null,null,\"{}\",null,null,0,[4],null,null,2]",
            model_id
        ))
    } else {
        None
    }
}

pub fn send_chat(
    cookie: &str,
    message: &str,
    model_id: &str,
    conv_id: &str,
    req_id: &str,
    resp_id: &str,
    context_prefix: &str,
) -> Result<ChatReply, ClientError> {
    let first = send_chat_once(cookie, message, model_id, conv_id, req_id, resp_id, context_prefix);
    match first {
        Err(ClientError::Network(ref m))
            if !model_id.is_empty() && (m.contains("timed out") || m.contains("too slow")) =>
        {
            send_chat_once(cookie, message, "", conv_id, req_id, resp_id, context_prefix)
        }
        other => other,
    }
}

fn send_chat_once(
    cookie: &str,
    message: &str,
    model_id: &str,
    conv_id: &str,
    req_id: &str,
    resp_id: &str,
    context_prefix: &str,
) -> Result<ChatReply, ClientError> {
    let meta = fetch_session_meta(cookie)?;
    let full_prompt = if context_prefix.trim().is_empty() {
        message.to_string()
    } else {
        format!("{}\n\n{}", context_prefix.trim(), message)
    };
    let inner = format!(
        "[[{}],null,[{},{},{}]]",
        JsonValue::String(full_prompt).to_json_string(),
        JsonValue::String(conv_id.to_string()).to_json_string(),
        JsonValue::String(req_id.to_string()).to_json_string(),
        JsonValue::String(resp_id.to_string()).to_json_string(),
    );
    let mut extra_headers: Vec<(&str, String)> = vec![
        ("Origin", "https://gemini.google.com".to_string()),
        ("Referer", "https://gemini.google.com/".to_string()),
        ("X-Same-Domain", "1".to_string()),
    ];
    if let Some(hval) = build_model_header(model_id) {
        extra_headers.push(("x-goog-ext-525001261-jspb", hval));
    }
    let reqid = (crate::storage::now_ms() % 900_000) + 100_000;
    let f_req = format!("[null,{}]", JsonValue::String(inner).to_json_string());
    let url = format!(
        "https://gemini.google.com/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate?bl={}&f.sid={}&_reqid={}&rt=c",
        url_encode(&meta.build_label),
        url_encode(&meta.session_id),
        reqid
    );
    let body = format!(
        "f.req={}&at={}&",
        url_encode(&f_req),
        url_encode(&meta.csrf_token)
    );
    let (_code, resp) = curl_request(
        &url,
        cookie,
        Some(&body),
        Some("application/x-www-form-urlencoded;charset=UTF-8"),
        &extra_headers,
        120,
        Some(30),
        true,
    )?;
    parse_stream_reply(&resp, conv_id, req_id, resp_id)
}

pub fn clean_reply_text(raw: &str) -> String {
    // Strip internal [cite: ...] tags without disturbing normal markdown links.
    let mut no_cite = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(idx) = rest.find("[cite:") {
        no_cite.push_str(&rest[..idx]);
        let after = &rest[idx..];
        if let Some(end) = after.find(']') {
            rest = &after[end + 1..];
        } else {
            rest = "";
            break;
        }
    }
    no_cite.push_str(rest);

    // Strip internal googleusercontent.com/lmdx_content/... URLs.
    let mut cleaned = String::with_capacity(no_cite.len());
    let mut cur = no_cite.as_str();
    loop {
        let next_http = cur.find("http://googleusercontent.com/lmdx_content/");
        let next_https = cur.find("https://googleusercontent.com/lmdx_content/");
        let pos = match (next_http, next_https) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        match pos {
            Some(idx) => {
                cleaned.push_str(&cur[..idx]);
                let after = &cur[idx..];
                let end = after
                    .find(|c: char| c.is_whitespace() || c == '"' || c == ')')
                    .unwrap_or(after.len());
                cur = &after[end..];
            }
            None => {
                cleaned.push_str(cur);
                break;
            }
        }
    }

    cleaned
        .lines()
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn parse_stream_reply(
    raw: &str,
    fallback_conv: &str,
    fallback_req: &str,
    fallback_resp: &str,
) -> Result<ChatReply, ClientError> {
    let mut best_text = String::new();
    let mut conv_id = fallback_conv.to_string();
    let mut req_id = fallback_req.to_string();
    let mut resp_id = fallback_resp.to_string();

    for line in raw.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("[[") || !trimmed.contains("wrb.fr") {
            continue;
        }
        let val = match parse_json(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let rows = match val.as_array() {
            Some(a) => a,
            None => continue,
        };
        for row_val in rows {
            let row = match row_val.as_array() {
                Some(r) => r,
                None => continue,
            };
            if row.first().and_then(|v| v.as_str()) != Some("wrb.fr") {
                continue;
            }
            let payload_str = match row.get(2).and_then(|v| v.as_str()) {
                Some(s) => s,
                None => continue,
            };
            let payload = match parse_json(payload_str) {
                Ok(p) => p,
                Err(_) => continue,
            };
            if let Some(meta) = payload.as_array().and_then(|a| a.get(1)).and_then(|v| v.as_array()) {
                if let Some(c) = meta.first().and_then(|v| v.as_str()) {
                    if !c.is_empty() {
                        conv_id = c.to_string();
                    }
                }
                if let Some(r) = meta.get(1).and_then(|v| v.as_str()) {
                    if !r.is_empty() {
                        req_id = r.to_string();
                    }
                }
            }
            if let Some(cands) = payload.as_array().and_then(|a| a.get(4)).and_then(|v| v.as_array()) {
                if let Some(first_cand) = cands.first().and_then(|v| v.as_array()) {
                    if let Some(rc) = first_cand.first().and_then(|v| v.as_str()) {
                        if !rc.is_empty() {
                            resp_id = rc.to_string();
                        }
                    }
                    if let Some(parts) = first_cand.get(1).and_then(|v| v.as_array()) {
                        if let Some(t) = parts.first().and_then(|v| v.as_str()) {
                            if t.len() >= best_text.len() {
                                best_text = t.to_string();
                            }
                        }
                    }
                }
            }
        }
    }

    let cleaned = clean_reply_text(&best_text);
    if cleaned.is_empty() {
        return Err(ClientError::Parse(
            "could not extract reply text from Gemini response".to_string(),
        ));
    }
    Ok(ChatReply {
        text: cleaned,
        conversation_id: conv_id,
        request_id: req_id,
        response_id: resp_id,
    })
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}
