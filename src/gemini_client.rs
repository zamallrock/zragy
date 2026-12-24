// Clean-room HTTPS transport via `curl --config -` so cookies never leak in process argv.

use crate::json::{obj, parse_json, JsonValue};
use crate::storage::{media_output_dir, now_ms, save_account, video_output_dir, Account, ModelInfo};
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const DEFAULT_GQL_SUB_SIGNATURE: &str = "2//jkyLeqbh5nmFyM/1TSaWdaQv9jYNtCq858xN60Xi+M=";
const CLIENT_CAPABILITIES_IDS: &[u32] = &[4, 33, 22, 6, 16, 19, 20, 38];

#[derive(Debug, Clone)]
pub struct SessionMeta {
    pub csrf_token: String,
    pub build_label: String,
    pub session_id: String,
    pub email: String,
    pub agent_supported: bool,
    pub locale: String,
    pub gql_signature: String,
}

#[derive(Debug, Clone)]
pub struct AgentChatOutcome {
    pub reply: ChatReply,
    pub xsrf_token: String,
    pub agent_supported: bool,
    pub locale: String,
}

#[derive(Debug, Clone)]
pub struct GeneratedImage {
    pub url: String,
    pub alt: String,
    pub saved_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UploadedFile {
    pub upload_path: String,
    pub filename: String,
}

#[derive(Debug, Clone)]
pub struct RemoteChatItem {
    pub conversation_id: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct VideoGenerationResult {
    pub conversation_id: String,
    pub status: String,
    pub message: String,
    pub saved_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ChatReply {
    pub text: String,
    pub conversation_id: String,
    pub request_id: String,
    pub response_id: String,
    pub images: Vec<GeneratedImage>,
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

fn curl_request_meta(
    url: &str,
    cookie: &str,
    post_body: Option<&str>,
    content_type: Option<&str>,
    extra_headers: &[(&str, String)],
    timeout_secs: u64,
    stall_timeout_secs: Option<u64>,
    allow_partial_timeout: bool,
    follow_redirects: bool,
    allow_http_error: bool,
) -> Result<(u16, String, String), ClientError> {
    let mut cfg = String::new();
    cfg.push_str(&format!("url = \"{}\"\n", curl_escape_cfg(url)));
    cfg.push_str("silent\n");
    cfg.push_str("show-error\n");
    cfg.push_str("compressed\n");
    if follow_redirects {
        cfg.push_str("location\n");
    }
    cfg.push_str(&format!("max-time = {}\n", timeout_secs));
    if let Some(st) = stall_timeout_secs {
        cfg.push_str("speed-limit = 100\n");
        cfg.push_str(&format!("speed-time = {}\n", st));
    }
    cfg.push_str("write-out = \"\\n__ZRAGY_META__:%{http_code}|%{url_effective}\"\n");
    cfg.push_str("user-agent = \"Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36\"\n");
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

    let marker = "\n__ZRAGY_META__:";
    if !out.status.success() {
        if allow_partial_timeout && out.status.code() == Some(28) {
            let partial = String::from_utf8_lossy(&out.stdout).to_string();
            if partial.contains("wrb.fr") || partial.contains("\"generate\"") {
                let cleaned = if let Some(idx) = partial.rfind(marker) {
                    partial[..idx].to_string()
                } else {
                    partial
                };
                return Ok((200, url.to_string(), cleaned));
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
    let (body, code, effective_url) = if let Some(idx) = full.rfind(marker) {
        let meta_str = full[idx + marker.len()..].trim();
        let (code_str, eff) = meta_str.split_once('|').unwrap_or((meta_str, url));
        let code = code_str.trim().parse::<u16>().unwrap_or(0);
        (full[..idx].to_string(), code, eff.trim().to_string())
    } else {
        (full, 0, url.to_string())
    };

    if !allow_http_error {
        if code == 429 {
            return Err(ClientError::RateLimited429(
                "upstream returned HTTP 429".to_string(),
            ));
        }
        if code == 401 || code == 403 {
            return Err(ClientError::AuthExpired(format!("upstream HTTP {}", code)));
        }
    }
    Ok((code, effective_url, body))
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
    let (code, _eff, body) = curl_request_meta(
        url,
        cookie,
        post_body,
        content_type,
        extra_headers,
        timeout_secs,
        stall_timeout_secs,
        allow_partial_timeout,
        false,
        false,
    )?;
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

fn extract_locale_from_html(html: &str) -> String {
    if let Some(loc) = extract_between(html, "\"TuX5cc\":\"", '"') {
        let t = loc.trim();
        if (2..=16).contains(&t.len())
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return t.to_string();
        }
    }
    if let Some(html_pos) = html.find("<html") {
        let tag_end = html[html_pos..].find('>').unwrap_or(html.len() - html_pos);
        let tag = &html[html_pos..html_pos + tag_end];
        for marker in ["lang=\"", "lang='"] {
            let term = if marker.ends_with('"') { '"' } else { '\'' };
            if let Some(loc) = extract_between(tag, marker, term) {
                let t = loc.trim();
                if (2..=16).contains(&t.len())
                    && t.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                {
                    return t.to_string();
                }
            }
        }
    }
    "en-US".to_string()
}

fn extract_gql_signature_from_html(html: &str) -> String {
    let key = "graphqlSubscriptionChatTransportSubscription";
    let mut rest = html;
    while let Some(idx) = rest.find(key) {
        let after = &rest[idx + key.len()..];
        let trimmed = after
            .trim_start_matches(|c: char| c == '"' || c == '\'' || c == ' ' || c == ',' || c == ':');
        if let Some(end) = trimmed.find(|c: char| c == '"' || c == '\'') {
            let cand = &trimmed[..end];
            if (24..=80).contains(&cand.len())
                && cand
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'))
            {
                return cand.to_string();
            }
        }
        rest = after;
    }
    DEFAULT_GQL_SUB_SIGNATURE.to_string()
}

fn is_agent_effective_url(eff_url: &str) -> bool {
    let lower = eff_url.trim().to_ascii_lowercase();
    let without_scheme = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    let (host, path_and_query) = without_scheme
        .split_once('/')
        .map(|(h, p)| (h, format!("/{}", p)))
        .unwrap_or((without_scheme, "/".to_string()));
    if host != "gemini.google.com" {
        return false;
    }
    let path = path_and_query
        .split(&['?', '#'][..])
        .next()
        .unwrap_or("/")
        .trim_end_matches('/');
    path == "/agent"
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
    let locale = extract_locale_from_html(html);
    let gql_signature = extract_gql_signature_from_html(html);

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
        agent_supported: false,
        locale,
        gql_signature,
    })
}

pub const COOKIE_REFRESH_INTERVAL_MS: u64 = 15 * 60 * 1000;

/// Merge `Set-Cookie` headers into an existing `Cookie:` header string without ever
/// letting deletion headers (`Max-Age=0`, `1970`, empty value) wipe active session cookies.
pub fn merge_set_cookies(existing_cookie: &str, set_cookie_headers: &[String]) -> (String, bool) {
    let mut order: Vec<String> = Vec::new();
    let mut map: std::collections::HashMap<String, String> = std::collections::HashMap::new();

    for part in existing_cookie.split(';') {
        let p = part.trim();
        if let Some((k, v)) = p.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() && !val.is_empty() {
                if !map.contains_key(key) {
                    order.push(key.to_string());
                }
                map.insert(key.to_string(), val.to_string());
            }
        }
    }

    let mut changed = false;
    for hdr in set_cookie_headers {
        let lower = hdr.to_ascii_lowercase();
        // Never allow transient expiry/deletion headers to wipe stored cookies.
        if lower.contains("max-age=0") || lower.contains("01 jan 1970") || lower.contains("01-jan-1970") {
            continue;
        }
        let first = hdr.split(';').next().unwrap_or("").trim();
        if let Some((k, v)) = first.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key.is_empty() || val.is_empty() || val.eq_ignore_ascii_case("deleted") {
                continue;
            }
            match map.get(key) {
                Some(old) if old == val => {}
                Some(_) => {
                    map.insert(key.to_string(), val.to_string());
                    changed = true;
                }
                None => {
                    order.push(key.to_string());
                    map.insert(key.to_string(), val.to_string());
                    changed = true;
                }
            }
        }
    }

    let merged: Vec<String> = order
        .into_iter()
        .filter_map(|k| map.get(&k).map(|v| format!("{}={}", k, v)))
        .collect();
    (merged.join("; "), changed)
}

/// Call Google's live `RotateCookies` endpoint using curl stdin config (cookie never in argv).
pub fn rotate_google_cookies(cookie: &str) -> Result<(String, bool), String> {
    if cookie.trim().is_empty() {
        return Err("empty cookie".to_string());
    }
    let mut cfg = String::new();
    cfg.push_str("url = \"https://accounts.google.com/RotateCookies\"\n");
    cfg.push_str("request = \"POST\"\n");
    cfg.push_str("silent\n");
    cfg.push_str("show-error\n");
    cfg.push_str("include\n");
    cfg.push_str("max-time = 20\n");
    cfg.push_str("header = \"Content-Type: application/json\"\n");
    cfg.push_str("header = \"Origin: https://accounts.google.com\"\n");
    cfg.push_str("header = \"Referer: https://accounts.google.com/RotateCookiesPage\"\n");
    cfg.push_str("user-agent = \"Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36\"\n");
    cfg.push_str(&format!("header = \"Cookie: {}\"\n", curl_escape_cfg(cookie)));
    cfg.push_str("data-raw = \"[000,\\\"-0000000000000000000\\\"]\"\n");

    let mut child = Command::new("curl")
        .arg("--config")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn curl rotate: {}", e))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(cfg.as_bytes())
            .map_err(|e| format!("stdin curl rotate: {}", e))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("wait curl rotate: {}", e))?;
    if !out.status.success() {
        return Err(format!(
            "curl rotate failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let mut status_ok = false;
    let mut set_cookies: Vec<String> = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            // Stop at the first empty line after we have seen headers for the final response block.
            if status_ok || !set_cookies.is_empty() {
                break;
            }
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("http/") {
            status_ok = trimmed.contains(" 200");
        } else if let Some(rest) = trimmed
            .strip_prefix("set-cookie:")
            .or_else(|| trimmed.strip_prefix("Set-Cookie:"))
        {
            set_cookies.push(rest.trim().to_string());
        } else if lower.starts_with("set-cookie:") {
            if let Some((_, val)) = trimmed.split_once(':') {
                set_cookies.push(val.trim().to_string());
            }
        }
    }
    if !status_ok {
        return Err("RotateCookies returned non-200 status".to_string());
    }
    Ok(merge_set_cookies(cookie, &set_cookies))
}

/// Automatically refresh rotating Google session cookies (`__Secure-1PSIDTS`, `SIDCC`, etc.)
/// every 15 minutes (or immediately when `force == true`). Never deletes or clears an account.
pub fn ensure_fresh_account_cookie(base: &Path, acc: &mut Account, force: bool) -> bool {
    let now = now_ms();
    if !force
        && acc.last_cookie_refresh_ms > 0
        && now.saturating_sub(acc.last_cookie_refresh_ms) < COOKIE_REFRESH_INTERVAL_MS
    {
        return false;
    }
    match rotate_google_cookies(&acc.cookie) {
        Ok((merged, changed)) => {
            acc.last_cookie_refresh_ms = now;
            if changed && !merged.is_empty() {
                acc.cookie = merged;
            }
            let _ = save_account(base, acc);
            changed
        }
        Err(_) => false,
    }
}

pub fn fetch_session_meta(cookie: &str) -> Result<SessionMeta, ClientError> {
    let require_csrf = !cookie.is_empty();
    // Probe /agent first so accounts with Agent access automatically use GraphQL.
    if let Ok((code, eff_url, html)) = curl_request_meta(
        "https://gemini.google.com/agent",
        cookie,
        None,
        None,
        &[],
        20,
        None,
        false,
        true,
        true,
    ) {
        if eff_url.contains("accounts.google.com") {
            return Err(ClientError::AuthExpired(
                "redirected to Google login".to_string(),
            ));
        }
        if code == 200 && is_agent_effective_url(&eff_url) {
            if let Ok(mut meta) = parse_session_meta_from_html(code, &html, require_csrf) {
                meta.agent_supported = true;
                return Ok(meta);
            }
        }
    }

    let (code, eff_url, html) = curl_request_meta(
        "https://gemini.google.com/app",
        cookie,
        None,
        None,
        &[],
        20,
        None,
        false,
        true,
        false,
    )?;
    if eff_url.contains("accounts.google.com") {
        return Err(ClientError::AuthExpired(
            "redirected to Google login".to_string(),
        ));
    }
    parse_session_meta_from_html(code, &html, require_csrf)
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
    let source_path = if meta.agent_supported {
        "%2Fagent"
    } else {
        "%2Fapp"
    };
    let url = format!(
        "https://gemini.google.com/_/BardChatUi/data/batchexecute?rpcids=otAQ7b&source-path={}&bl={}&f.sid={}&rt=c",
        source_path,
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
                        let mode_category = arr
                            .get(17)
                            .and_then(|v| v.as_u64())
                            .filter(|&n| (1..=8).contains(&n))
                            .unwrap_or(0) as u32;
                        out.push(ModelInfo {
                            mode_id: id.to_string(),
                            slug: if slug.is_empty() { id.to_string() } else { slug },
                            display_name: trimmed_name.to_string(),
                            tier,
                            mode_category,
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
    if slug.contains("deep-think") || slug.contains("deepthink") {
        95
    } else if slug.contains("carbon") || slug.contains("ultra") {
        90
    } else if slug == "auto" || slug == "otomatis" {
        85
    } else if slug.contains("pro") || slug.contains("thinking") {
        80
    } else if slug.contains("helium") || slug.contains("flash") {
        75
    } else if slug.contains("neon") {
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

pub fn extract_minimal_media_cookie(full_cookie: &str) -> String {
    let mut keep_psid1: Option<String> = None;
    let mut keep_psidcc1: Option<String> = None;
    let mut keep_psidts1: Option<String> = None;
    let mut keep_sid: Option<String> = None;

    for pair in full_cookie.split(';') {
        let t = pair.trim();
        let (k, v) = match t.split_once('=') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => continue,
        };
        if v.is_empty() {
            continue;
        }
        match k {
            "__Secure-1PSID" => keep_psid1 = Some(format!("{}={}", k, v)),
            "__Secure-1PSIDCC" => keep_psidcc1 = Some(format!("{}={}", k, v)),
            "__Secure-1PSIDTS" => keep_psidts1 = Some(format!("{}={}", k, v)),
            "SID" => keep_sid = Some(format!("{}={}", k, v)),
            _ => {}
        }
    }

    let mut out = Vec::new();
    if let Some(p) = keep_psid1 {
        out.push(p);
    } else if let Some(s) = keep_sid {
        out.push(s);
    }
    if let Some(cc) = keep_psidcc1 {
        out.push(cc);
    }
    if let Some(ts) = keep_psidts1 {
        out.push(ts);
    }
    out.join("; ")
}

pub fn guess_mime_type(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "py" => "text/x-python",
        "rs" => "text/rust",
        "js" | "mjs" | "cjs" => "text/javascript",
        "ts" | "tsx" => "text/typescript",
        "html" | "htm" => "text/html",
        "xml" => "application/xml",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

pub fn detect_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some("jpg")
    } else if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        Some("png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.len() >= 4 && &bytes[0..4] == b"GIF8" {
        Some("gif")
    } else {
        None
    }
}

pub fn is_valid_mp4(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[4..8] == b"ftyp"
}

fn check_sensitive_path_str(raw: &str) -> Option<&'static str> {
    let norm = raw.replace('\\', "/").to_ascii_lowercase();
    let padded = if norm.starts_with('/') {
        norm.clone()
    } else {
        format!("/{}", norm)
    };
    const BLOCKED_DIRS: &[&str] = &[
        "/.config/zragy/",
        "/.config/gh/",
        "/.keys/",
        "/.ssh/",
        "/.gnupg/",
        "/.aws/",
        "/.kube/",
    ];
    for d in BLOCKED_DIRS {
        if padded.contains(d) {
            return Some("credential directory");
        }
    }
    if padded.ends_with("/.gemini/config/config.json") {
        return Some("config secret file");
    }
    let base = padded.rsplit('/').next().unwrap_or("");
    if base.is_empty() {
        return None;
    }
    const BLOCKED_NAMES: &[&str] = &[
        ".netrc",
        "_netrc",
        "hosts.yml",
        "cookies.txt",
        ".local-secrets",
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        "credentials",
        "credentials.json",
        "service-account.json",
        "token.json",
    ];
    if BLOCKED_NAMES.contains(&base) {
        return Some("credential file");
    }
    if base == ".env"
        || (base.starts_with(".env.")
            && !matches!(base, ".env.example" | ".env.sample" | ".env.template"))
    {
        return Some("environment secret file");
    }
    const BLOCKED_EXTS: &[&str] = &[
        ".keystore",
        ".jks",
        ".p12",
        ".pfx",
        ".pem",
        ".key",
        ".pass",
        ".kdbx",
    ];
    for ext in BLOCKED_EXTS {
        if base.ends_with(ext) {
            return Some("private key or keystore");
        }
    }
    None
}

pub fn is_sensitive_upload_path(path: &Path) -> Option<&'static str> {
    if let Some(reason) = check_sensitive_path_str(&path.to_string_lossy()) {
        return Some(reason);
    }
    if let Ok(canon) = fs::canonicalize(path) {
        if let Some(reason) = check_sensitive_path_str(&canon.to_string_lossy()) {
            return Some(reason);
        }
    }
    None
}

pub fn is_allowed_google_media_url(url: &str) -> bool {
    if url.is_empty() || !url.starts_with("https://") {
        return false;
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '@' || c == '\\') {
        return false;
    }
    let rest = &url["https://".len()..];
    let authority = rest.split(&['/', '?', '#'][..]).next().unwrap_or("");
    if authority.is_empty() || authority.starts_with('[') {
        return false;
    }
    let host = match authority.split_once(':') {
        Some((h, port)) => {
            if port != "443" {
                return false;
            }
            h
        }
        None => authority,
    };
    let host_lc = host.to_ascii_lowercase();
    if host_lc.is_empty() || host_lc.ends_with('.') {
        return false;
    }
    const ALLOWED_DOMAINS: &[&str] = &["googleusercontent.com", "google.com", "gstatic.com"];
    ALLOWED_DOMAINS
        .iter()
        .any(|d| host_lc == *d || host_lc.ends_with(&format!(".{}", d)))
}

pub fn upload_file(cookie: &str, file_path: &str) -> Result<UploadedFile, ClientError> {
    let p = Path::new(file_path);
    if let Some(reason) = is_sensitive_upload_path(p) {
        return Err(ClientError::Network(format!(
            "upload blocked for security: sensitive file ({})",
            reason
        )));
    }
    let meta = fs::metadata(p)
        .map_err(|e| ClientError::Network(format!("cannot read file {:?}: {}", p, e)))?;
    if !meta.is_file() {
        return Err(ClientError::Network(format!("not a regular file: {:?}", p)));
    }
    let len = meta.len();
    if len == 0 {
        return Err(ClientError::Network(format!("file is empty: {:?}", p)));
    }
    if len > 25 * 1024 * 1024 {
        return Err(ClientError::Network(format!("file exceeds 25 MB limit: {:?}", p)));
    }
    let filename = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("attachment")
        .to_string();
    let mime = guess_mime_type(file_path);

    let mut cfg = String::new();
    cfg.push_str("url = \"https://push.clients6.google.com/upload/\"\n");
    cfg.push_str("request = \"POST\"\n");
    cfg.push_str("silent\n");
    cfg.push_str("show-error\n");
    cfg.push_str("compressed\n");
    cfg.push_str("max-time = 60\n");
    cfg.push_str("write-out = \"\\n__ZRAGY_HTTP__:%{http_code}\"\n");
    cfg.push_str("user-agent = \"Mozilla/5.0 (Linux; Android 14; Mobile) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36\"\n");
    if !cookie.trim().is_empty() {
        cfg.push_str(&format!("header = \"Cookie: {}\"\n", curl_escape_cfg(cookie)));
    }
    cfg.push_str("header = \"Push-ID: feeds/mcudyrk2a4khkz\"\n");
    cfg.push_str("header = \"X-Goog-Upload-Command: upload, finalize\"\n");
    cfg.push_str("header = \"X-Goog-Upload-Protocol: raw\"\n");
    cfg.push_str(&format!("header = \"X-Goog-Upload-Header-Content-Length: {}\"\n", len));
    cfg.push_str(&format!("header = \"X-Goog-Upload-Header-Content-Type: {}\"\n", mime));
    cfg.push_str("header = \"Origin: https://gemini.google.com\"\n");
    cfg.push_str("header = \"Referer: https://gemini.google.com/\"\n");
    cfg.push_str(&format!("data-binary = \"@{}\"\n", curl_escape_cfg(file_path)));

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
        .map_err(|e| ClientError::Network(format!("spawn curl upload failed: {}", e)))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(cfg.as_bytes())
            .map_err(|e| ClientError::Network(format!("write curl upload config failed: {}", e)))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| ClientError::Network(format!("wait curl upload failed: {}", e)))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(ClientError::Network(format!("upload failed: {}", stderr)));
    }
    let full = String::from_utf8_lossy(&out.stdout).to_string();
    let marker = "\n__ZRAGY_HTTP__:";
    let (body, code) = if let Some(idx) = full.rfind(marker) {
        let code_str = full[idx + marker.len()..].trim();
        (full[..idx].trim().to_string(), code_str.parse::<u16>().unwrap_or(0))
    } else {
        (full.trim().to_string(), 0)
    };
    if code == 429 {
        return Err(ClientError::RateLimited429("upload HTTP 429".to_string()));
    }
    if code == 401 || code == 403 {
        return Err(ClientError::AuthExpired(format!("upload HTTP {}", code)));
    }
    if code != 200 || !body.starts_with('/') {
        return Err(ClientError::Network(format!(
            "upload unexpected HTTP {}: {}",
            code,
            &body[..body.len().min(120)]
        )));
    }
    Ok(UploadedFile {
        upload_path: body,
        filename,
    })
}

pub fn download_generated_image(
    cookie: &str,
    image_url: &str,
    out_dir: &Path,
    index: usize,
) -> Result<PathBuf, ClientError> {
    if !is_allowed_google_media_url(image_url) {
        return Err(ClientError::Network(
            "image download blocked for security: disallowed URL host".to_string(),
        ));
    }
    let min_cookie = extract_minimal_media_cookie(cookie);
    if min_cookie.is_empty() {
        return Err(ClientError::AuthExpired(
            "missing session cookie for image download".to_string(),
        ));
    }
    fs::create_dir_all(out_dir)
        .map_err(|e| ClientError::Network(format!("create_dir_all {:?}: {}", out_dir, e)))?;

    let candidates = [format!("{}=s2048", image_url), image_url.to_string()];
    let mut last_err = String::from("image download failed");
    let ts = now_ms();

    for (attempt, target_url) in candidates.iter().enumerate() {
        let tmp_path = out_dir.join(format!(".zragy-tmp-{}-{}-{}.bin", ts, index, attempt));
        let tmp_str = tmp_path.to_string_lossy().to_string();

        let mut cfg = String::new();
        cfg.push_str(&format!("url = \"{}\"\n", curl_escape_cfg(target_url)));
        cfg.push_str("silent\n");
        cfg.push_str("show-error\n");
        cfg.push_str("location\n");
        cfg.push_str("location-trusted\n");
        cfg.push_str("proto = \"=https\"\n");
        cfg.push_str("proto-redir = \"=https\"\n");
        cfg.push_str("max-redirs = 5\n");
        cfg.push_str("max-time = 30\n");
        cfg.push_str(&format!("output = \"{}\"\n", curl_escape_cfg(&tmp_str)));
        cfg.push_str("write-out = \"%{http_code}\"\n");
        cfg.push_str("user-agent = \"Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36\"\n");
        cfg.push_str(&format!("header = \"Cookie: {}\"\n", curl_escape_cfg(&min_cookie)));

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
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                last_err = format!("spawn curl download failed: {}", e);
                continue;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(cfg.as_bytes());
        }
        let out = match child.wait_with_output() {
            Ok(o) => o,
            Err(e) => {
                let _ = fs::remove_file(&tmp_path);
                last_err = format!("wait curl download failed: {}", e);
                continue;
            }
        };
        let code = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u16>()
            .unwrap_or(0);
        if out.status.success() && code == 200 {
            if let Ok(bytes) = fs::read(&tmp_path) {
                if let Some(ext) = detect_image_ext(&bytes) {
                    let final_path = out_dir.join(format!("zragy-img-{}-{}.{}", ts, index, ext));
                    if fs::rename(&tmp_path, &final_path).is_ok() {
                        return Ok(final_path);
                    }
                    // Fallback copy if cross-device rename fails.
                    if fs::write(&final_path, &bytes).is_ok() {
                        let _ = fs::remove_file(&tmp_path);
                        return Ok(final_path);
                    }
                } else {
                    last_err = format!("downloaded content is not a valid image ({} bytes)", bytes.len());
                }
            }
        } else {
            last_err = format!("image HTTP {}", code);
        }
        let _ = fs::remove_file(&tmp_path);
    }

    Err(ClientError::Network(last_err))
}

pub const FEATURE_MODE_DEEP_RESEARCH: u32 = 1;
pub const FEATURE_MODE_CANVAS: u32 = 2;
pub const FEATURE_MODE_VEO: u32 = 11;
pub const FEATURE_MODE_NANO_BANANA: u32 = 14;
pub const FEATURE_MODE_LEARNING: u32 = 24;

pub fn parse_feature_mode(raw: &str) -> Option<u32> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "veo" | "video" | "video_generation" | "11" => Some(FEATURE_MODE_VEO),
        "banana" | "nano-banana" | "nanobanana" | "image" | "imagen" | "image_generation"
        | "14" => Some(FEATURE_MODE_NANO_BANANA),
        "deep_research" | "deep-research" | "research" | "1" => Some(FEATURE_MODE_DEEP_RESEARCH),
        "canvas" | "immersive" | "2" => Some(FEATURE_MODE_CANVAS),
        "learning" | "24" => Some(FEATURE_MODE_LEARNING),
        _ => None,
    }
}

pub fn build_stream_inner_payload(
    full_prompt: &str,
    conv_id: &str,
    req_id: &str,
    resp_id: &str,
    uploaded: &[UploadedFile],
    feature_mode: Option<u32>,
) -> String {
    let prompt_field = if uploaded.is_empty() {
        format!("[{}]", JsonValue::String(full_prompt.to_string()).to_json_string())
    } else {
        let files_json = uploaded
            .iter()
            .map(|u| {
                format!(
                    "[[{},1],{}]",
                    JsonValue::String(u.upload_path.clone()).to_json_string(),
                    JsonValue::String(u.filename.clone()).to_json_string(),
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "[{},0,null,[{}]]",
            JsonValue::String(full_prompt.to_string()).to_json_string(),
            files_json
        )
    };
    let conv_field = format!(
        "[{},{},{}]",
        JsonValue::String(conv_id.to_string()).to_json_string(),
        JsonValue::String(req_id.to_string()).to_json_string(),
        JsonValue::String(resp_id.to_string()).to_json_string(),
    );
    match feature_mode {
        Some(fm) if fm > 0 => {
            // Proto field 2 (index 1) language ["en"] is required when setting field 50 (index 49).
            let nulls = std::iter::repeat("null")
                .take(46)
                .collect::<Vec<_>>()
                .join(",");
            format!("[{},[\"en\"],{},{},{}]", prompt_field, conv_field, nulls, fm)
        }
        _ => format!("[{},null,{}]", prompt_field, conv_field),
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
    files: &[String],
    feature_mode: Option<u32>,
) -> Result<ChatReply, ClientError> {
    let mut uploaded = Vec::new();
    for fpath in files {
        let trimmed = fpath.trim();
        if !trimmed.is_empty() {
            uploaded.push(upload_file(cookie, trimmed)?);
        }
    }
    // Omit model header when locking Nano Banana or Veo so Gemini Web routes directly to the native engine.
    let effective_model_id = if feature_mode == Some(FEATURE_MODE_NANO_BANANA)
        || feature_mode == Some(FEATURE_MODE_VEO)
    {
        ""
    } else {
        model_id
    };
    let first = send_chat_once(
        cookie,
        message,
        effective_model_id,
        conv_id,
        req_id,
        resp_id,
        context_prefix,
        &uploaded,
        feature_mode,
    );
    let mut reply = match first {
        Err(ClientError::Network(ref m))
            if !effective_model_id.is_empty()
                && (m.contains("timed out") || m.contains("too slow")) =>
        {
            send_chat_once(
                cookie,
                message,
                "",
                conv_id,
                req_id,
                resp_id,
                context_prefix,
                &uploaded,
                feature_mode,
            )?
        }
        other => other?,
    };

    if !reply.images.is_empty() {
        let out_dir = media_output_dir();
        for (i, img) in reply.images.iter_mut().take(4).enumerate() {
            if let Ok(saved) = download_generated_image(cookie, &img.url, &out_dir, i + 1) {
                img.saved_path = Some(saved.to_string_lossy().to_string());
            }
        }
    }
    Ok(reply)
}

fn send_chat_once(
    cookie: &str,
    message: &str,
    model_id: &str,
    conv_id: &str,
    req_id: &str,
    resp_id: &str,
    context_prefix: &str,
    uploaded: &[UploadedFile],
    feature_mode: Option<u32>,
) -> Result<ChatReply, ClientError> {
    let meta = fetch_session_meta(cookie)?;
    let full_prompt = if context_prefix.trim().is_empty() {
        message.to_string()
    } else {
        format!("{}\n\n{}", context_prefix.trim(), message)
    };
    let inner = build_stream_inner_payload(
        &full_prompt,
        conv_id,
        req_id,
        resp_id,
        uploaded,
        feature_mode,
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

    // Strip internal googleusercontent.com placeholder URLs (lmdx_content, image_generation_content, generated_video_content).
    let mut cleaned = no_cite;
    for needle in [
        "http://googleusercontent.com/lmdx_content/",
        "https://googleusercontent.com/lmdx_content/",
        "http://googleusercontent.com/image_generation_content/",
        "https://googleusercontent.com/image_generation_content/",
        "http://googleusercontent.com/generated_video_content/",
        "https://googleusercontent.com/generated_video_content/",
    ] {
        let mut next_out = String::with_capacity(cleaned.len());
        let mut cur = cleaned.as_str();
        while let Some(idx) = cur.find(needle) {
            next_out.push_str(&cur[..idx]);
            let after = &cur[idx..];
            let end = after
                .find(|c: char| c.is_whitespace() || c == '"' || c == ')')
                .unwrap_or(after.len());
            cur = &after[end..];
        }
        next_out.push_str(cur);
        cleaned = next_out;
    }

    cleaned
        .lines()
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn collect_generated_images(val: &JsonValue, urls: &mut Vec<String>) {
    match val {
        JsonValue::String(s) => {
            if s.starts_with("https://lh3.googleusercontent.com/gg-dl/")
                || s.starts_with("https://lh3.googleusercontent.com/gg/")
            {
                if !urls.iter().any(|u| u == s) {
                    urls.push(s.clone());
                }
            }
        }
        JsonValue::Array(arr) => {
            for item in arr {
                collect_generated_images(item, urls);
            }
        }
        JsonValue::Object(map) => {
            for v in map.values() {
                collect_generated_images(v, urls);
            }
        }
        _ => {}
    }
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
    let mut image_urls: Vec<String> = Vec::new();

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
            collect_generated_images(&payload, &mut image_urls);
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
    if cleaned.is_empty() {
        if !images.is_empty() {
            cleaned = "Gambar berhasil dibuat oleh Gemini Web.".to_string();
        } else {
            return Err(ClientError::Parse(
                "could not extract reply text from Gemini response".to_string(),
            ));
        }
    }
    Ok(ChatReply {
        text: cleaned,
        conversation_id: conv_id,
        request_id: req_id,
        response_id: resp_id,
        images,
    })
}

pub fn list_remote_chats(cookie: &str, limit: usize) -> Result<Vec<RemoteChatItem>, ClientError> {
    let meta = fetch_session_meta(cookie)?;
    let lim = limit.clamp(1, 30);
    let url = format!(
        "https://gemini.google.com/_/BardChatUi/data/batchexecute?rpcids=MaZiqc&source-path=%2Fapp&bl={}&f.sid={}&rt=c",
        url_encode(&meta.build_label),
        url_encode(&meta.session_id)
    );
    let inner_arg = format!("[{},null,[0,null,1]]", lim);
    let f_req = format!(
        "[[[\"MaZiqc\",{},null,\"generic\"]]]",
        JsonValue::String(inner_arg).to_json_string()
    );
    let body = format!(
        "f.req={}&at={}&",
        url_encode(&f_req),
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

    let mut items = Vec::new();
    for line in resp.lines() {
        let t = line.trim();
        if !t.starts_with("[[") || !t.contains("MaZiqc") {
            continue;
        }
        let val = match parse_json(t) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let rows = match val.as_array() {
            Some(a) => a,
            None => continue,
        };
        for row in rows {
            if let Some(arr) = row.as_array() {
                if arr.get(1).and_then(|v| v.as_str()) == Some("MaZiqc") {
                    if let Some(payload_str) = arr.get(2).and_then(|v| v.as_str()) {
                        if let Ok(payload) = parse_json(payload_str) {
                            collect_remote_chats(&payload, &mut items);
                        }
                    }
                }
            }
        }
    }
    items.truncate(lim);
    Ok(items)
}

fn collect_remote_chats(val: &JsonValue, out: &mut Vec<RemoteChatItem>) {
    match val {
        JsonValue::Array(arr) => {
            if arr.len() >= 2 {
                if let (Some(id), Some(title)) = (arr[0].as_str(), arr[1].as_str()) {
                    if id.starts_with("c_") && id.len() >= 10 && !title.trim().is_empty() {
                        if !out.iter().any(|x| x.conversation_id == id) {
                            out.push(RemoteChatItem {
                                conversation_id: id.to_string(),
                                title: title.trim().to_string(),
                            });
                        }
                        return;
                    }
                }
            }
            for item in arr {
                collect_remote_chats(item, out);
            }
        }
        _ => {}
    }
}

pub fn read_remote_chat(cookie: &str, conv_id: &str) -> Result<String, ClientError> {
    let cid = conv_id.trim();
    if !cid.starts_with("c_") {
        return Err(ClientError::Parse(
            "conversation_id must start with c_".to_string(),
        ));
    }
    let meta = fetch_session_meta(cookie)?;
    let bare = &cid[2..];
    let url = format!(
        "https://gemini.google.com/_/BardChatUi/data/batchexecute?rpcids=hNvQHb&source-path=%2Fapp%2F{}&bl={}&f.sid={}&rt=c",
        url_encode(bare),
        url_encode(&meta.build_label),
        url_encode(&meta.session_id)
    );
    let inner_arg = format!(
        "[{},10,null,1,[0],[4],null,1]",
        JsonValue::String(cid.to_string()).to_json_string()
    );
    let f_req = format!(
        "[[[\"hNvQHb\",{},null,\"generic\"]]]",
        JsonValue::String(inner_arg).to_json_string()
    );
    let body = format!(
        "f.req={}&at={}&",
        url_encode(&f_req),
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
        25,
        None,
        false,
    )?;

    let mut snippets = Vec::new();
    for line in resp.lines() {
        let t = line.trim();
        if !t.starts_with("[[") || !t.contains("hNvQHb") {
            continue;
        }
        let val = match parse_json(t) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(rows) = val.as_array() {
            for row in rows {
                if let Some(arr) = row.as_array() {
                    if arr.get(1).and_then(|v| v.as_str()) == Some("hNvQHb") {
                        if let Some(payload_str) = arr.get(2).and_then(|v| v.as_str()) {
                            if let Ok(payload) = parse_json(payload_str) {
                                collect_chat_turns(&payload, &mut snippets);
                            }
                        }
                    }
                }
            }
        }
    }
    if snippets.is_empty() {
        return Ok(format!("Percakapan {} ditemukan tetapi tidak ada teks yang bisa diekstrak.", cid));
    }
    Ok(snippets.join("\n\n---\n\n"))
}

fn collect_veo_video_candidates(val: &JsonValue, contrib: &mut Vec<String>, lh3: &mut Vec<String>) {
    match val {
        JsonValue::String(s) => {
            if s.starts_with("https://contribution.usercontent.google.com/download") {
                if !contrib.iter().any(|u| u == s) {
                    contrib.push(s.clone());
                }
            } else if s.starts_with("https://lh3.googleusercontent.com/gg/")
                || s.starts_with("https://lh3.googleusercontent.com/gg-dl/")
            {
                if !lh3.iter().any(|u| u == s) {
                    lh3.push(s.clone());
                }
            }
        }
        JsonValue::Array(arr) => {
            for item in arr {
                collect_veo_video_candidates(item, contrib, lh3);
            }
        }
        JsonValue::Object(map) => {
            for v in map.values() {
                collect_veo_video_candidates(v, contrib, lh3);
            }
        }
        _ => {}
    }
}

fn download_veo_mp4(
    cookie: &str,
    candidates: &[String],
    out_dir: &Path,
) -> Result<PathBuf, ClientError> {
    let min_cookie = extract_minimal_media_cookie(cookie);
    if min_cookie.is_empty() {
        return Err(ClientError::AuthExpired(
            "missing session cookie for video download".to_string(),
        ));
    }
    fs::create_dir_all(out_dir)
        .map_err(|e| ClientError::Network(format!("create_dir_all {:?}: {}", out_dir, e)))?;

    let mut last_err = String::from("no valid MP4 video found");
    let ts = now_ms();

    for (idx, target_url) in candidates.iter().enumerate() {
        if !is_allowed_google_media_url(target_url) {
            last_err = "video download blocked for security: disallowed URL host".to_string();
            continue;
        }
        let tmp_path = out_dir.join(format!(".zragy-veo-tmp-{}-{}.bin", ts, idx));
        let tmp_str = tmp_path.to_string_lossy().to_string();

        let mut cfg = String::new();
        cfg.push_str(&format!("url = \"{}\"\n", curl_escape_cfg(target_url)));
        cfg.push_str("silent\n");
        cfg.push_str("show-error\n");
        cfg.push_str("location\n");
        cfg.push_str("location-trusted\n");
        cfg.push_str("proto = \"=https\"\n");
        cfg.push_str("proto-redir = \"=https\"\n");
        cfg.push_str("max-redirs = 5\n");
        cfg.push_str("max-time = 90\n");
        cfg.push_str(&format!("output = \"{}\"\n", curl_escape_cfg(&tmp_str)));
        cfg.push_str("write-out = \"%{http_code}\"\n");
        cfg.push_str("user-agent = \"Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36\"\n");
        cfg.push_str(&format!("header = \"Cookie: {}\"\n", curl_escape_cfg(&min_cookie)));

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
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                last_err = format!("spawn curl video download failed: {}", e);
                continue;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(cfg.as_bytes());
        }
        let out = match child.wait_with_output() {
            Ok(o) => o,
            Err(e) => {
                let _ = fs::remove_file(&tmp_path);
                last_err = format!("wait curl video download failed: {}", e);
                continue;
            }
        };
        let code = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u16>()
            .unwrap_or(0);
        if out.status.success() && code == 200 {
            if let Ok(bytes) = fs::read(&tmp_path) {
                if is_valid_mp4(&bytes) {
                    let final_path = out_dir.join(format!("zragy-veo-{}.mp4", ts));
                    if fs::rename(&tmp_path, &final_path).is_ok() {
                        return Ok(final_path);
                    }
                    if fs::write(&final_path, &bytes).is_ok() {
                        let _ = fs::remove_file(&tmp_path);
                        return Ok(final_path);
                    }
                } else {
                    last_err = format!("candidate {} is not a valid MP4 ({} bytes)", idx, bytes.len());
                }
            }
        } else {
            last_err = format!("video HTTP {}", code);
        }
        let _ = fs::remove_file(&tmp_path);
    }

    Err(ClientError::Network(last_err))
}

pub fn start_video_generation(
    cookie: &str,
    prompt: &str,
    conv_id: &str,
    req_id: &str,
    resp_id: &str,
    files: &[String],
) -> Result<VideoGenerationResult, ClientError> {
    let mut uploaded = Vec::new();
    for fpath in files {
        let trimmed = fpath.trim();
        if !trimmed.is_empty() {
            uploaded.push(upload_file(cookie, trimmed)?);
        }
    }
    let meta = fetch_session_meta(cookie)?;
    let inner = build_stream_inner_payload(
        prompt,
        conv_id,
        req_id,
        resp_id,
        &uploaded,
        Some(FEATURE_MODE_VEO),
    );
    let extra_headers: Vec<(&str, String)> = vec![
        ("Origin", "https://gemini.google.com".to_string()),
        ("Referer", "https://gemini.google.com/".to_string()),
        ("X-Same-Domain", "1".to_string()),
    ];
    let reqid = (now_ms() % 900_000) + 100_000;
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
        60,
        None,
        true,
    )?;

    let mut out_conv = conv_id.to_string();
    let mut status_msg = String::new();
    for line in resp.lines() {
        let t = line.trim();
        if !t.starts_with("[[") || !t.contains("wrb.fr") {
            continue;
        }
        let val = match parse_json(t) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(rows) = val.as_array() {
            for row in rows {
                let arr = match row.as_array() {
                    Some(a) => a,
                    None => continue,
                };
                if arr.first().and_then(|v| v.as_str()) != Some("wrb.fr") {
                    continue;
                }
                let payload_str = match arr.get(2).and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => continue,
                };
                let payload = match parse_json(payload_str) {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                if let Some(c) = payload
                    .as_array()
                    .and_then(|a| a.get(1))
                    .and_then(|v| v.as_array())
                    .and_then(|m| m.first())
                    .and_then(|v| v.as_str())
                {
                    if !c.is_empty() {
                        out_conv = c.to_string();
                    }
                }
                if let Some(s) = payload
                    .as_array()
                    .and_then(|a| a.get(2))
                    .and_then(|v| v.get("7"))
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|v| v.as_str())
                {
                    if !s.trim().is_empty() {
                        status_msg = s.trim().to_string();
                    }
                } else if let Some(s) = payload
                    .as_array()
                    .and_then(|a| a.get(4))
                    .and_then(|v| v.as_array())
                    .and_then(|cands| cands.first())
                    .and_then(|c0| c0.as_array())
                    .and_then(|c0| c0.get(1))
                    .and_then(|p| p.as_array())
                    .and_then(|p| p.first())
                    .and_then(|v| v.as_str())
                {
                    if !s.trim().is_empty() {
                        status_msg = clean_reply_text(s);
                    }
                }
            }
        }
    }

    if out_conv.is_empty() {
        return Err(ClientError::Parse(if status_msg.is_empty() {
            "Veo did not return a conversation_id".to_string()
        } else {
            status_msg
        }));
    }
    Ok(VideoGenerationResult {
        conversation_id: out_conv,
        status: "pending".to_string(),
        message: if status_msg.is_empty() {
            "Video sedang dibuat oleh Google Veo di Gemini Web.".to_string()
        } else {
            status_msg
        },
        saved_path: None,
    })
}

pub fn poll_and_download_video(
    cookie: &str,
    conv_id: &str,
    max_wait_secs: u64,
) -> Result<VideoGenerationResult, ClientError> {
    let cid = conv_id.trim();
    if !cid.starts_with("c_") {
        return Err(ClientError::Parse(
            "conversation_id must start with c_".to_string(),
        ));
    }
    let start = std::time::Instant::now();
    let deadline = std::time::Duration::from_secs(max_wait_secs);

    loop {
        let meta = fetch_session_meta(cookie)?;
        let bare = &cid[2..];
        let url = format!(
            "https://gemini.google.com/_/BardChatUi/data/batchexecute?rpcids=hNvQHb&source-path=%2Fapp%2F{}&bl={}&f.sid={}&rt=c",
            url_encode(bare),
            url_encode(&meta.build_label),
            url_encode(&meta.session_id)
        );
        let inner_arg = format!(
            "[{},10,null,1,[0],[4],null,1]",
            JsonValue::String(cid.to_string()).to_json_string()
        );
        let f_req = format!(
            "[[[\"hNvQHb\",{},null,\"generic\"]]]",
            JsonValue::String(inner_arg).to_json_string()
        );
        let body = format!(
            "f.req={}&at={}&",
            url_encode(&f_req),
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
            25,
            None,
            false,
        )?;

        let mut contrib_urls = Vec::new();
        let mut lh3_urls = Vec::new();
        let mut latest_text = String::new();

        for line in resp.lines() {
            let t = line.trim();
            if !t.starts_with("[[") || !t.contains("hNvQHb") {
                continue;
            }
            let val = match parse_json(t) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if let Some(rows) = val.as_array() {
                for row in rows {
                    if let Some(arr) = row.as_array() {
                        if arr.get(1).and_then(|v| v.as_str()) == Some("hNvQHb") {
                            if let Some(payload_str) = arr.get(2).and_then(|v| v.as_str()) {
                                if let Ok(payload) = parse_json(payload_str) {
                                    collect_veo_video_candidates(
                                        &payload,
                                        &mut contrib_urls,
                                        &mut lh3_urls,
                                    );
                                    if let Some(txt) = payload
                                        .as_array()
                                        .and_then(|a| a.first())
                                        .and_then(|v| v.as_array())
                                        .and_then(|t| t.first())
                                        .and_then(|v| v.as_array())
                                        .and_then(|t| t.get(3))
                                        .and_then(|v| v.as_array())
                                        .and_then(|a| a.first())
                                        .and_then(|v| v.as_array())
                                        .and_then(|a| a.first())
                                        .and_then(|v| v.as_array())
                                        .and_then(|a| a.get(1))
                                        .and_then(|v| v.as_array())
                                        .and_then(|a| a.first())
                                        .and_then(|v| v.as_str())
                                    {
                                        latest_text = txt.to_string();
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut candidates = contrib_urls;
        for u in lh3_urls {
            if !candidates.iter().any(|c| c == &u) {
                candidates.push(u);
            }
        }

        if !candidates.is_empty() {
            if let Ok(saved_path) = download_veo_mp4(cookie, &candidates, &video_output_dir()) {
                return Ok(VideoGenerationResult {
                    conversation_id: cid.to_string(),
                    status: "ready".to_string(),
                    message: "Video Veo berhasil dibuat dan diunduh.".to_string(),
                    saved_path: Some(saved_path.to_string_lossy().to_string()),
                });
            }
        }

        let lower = latest_text.to_ascii_lowercase();
        if !lower.is_empty()
            && !lower.contains("generating your video")
            && !lower.contains("video is ready")
            && !lower.contains("check back")
            && !lower.contains("generated_video_content")
        {
            return Ok(VideoGenerationResult {
                conversation_id: cid.to_string(),
                status: "failed".to_string(),
                message: clean_reply_text(&latest_text),
                saved_path: None,
            });
        }

        if start.elapsed() >= deadline {
            return Ok(VideoGenerationResult {
                conversation_id: cid.to_string(),
                status: "pending".to_string(),
                message: "Video masih dirender di Gemini Web. Panggil lagi `zragy_generate_video` dengan `conversation_id` ini untuk mengecek dan mengunduh.".to_string(),
                saved_path: None,
            });
        }
        std::thread::sleep(std::time::Duration::from_secs(8));
    }
}

fn collect_chat_turns(payload: &JsonValue, out: &mut Vec<String>) {
    let turns = match payload.as_array().and_then(|a| a.first()).and_then(|v| v.as_array()) {
        Some(t) => t,
        None => return,
    };
    for turn in turns.iter().rev() {
        let t_arr = match turn.as_array() {
            Some(a) => a,
            None => continue,
        };
        if let Some(u) = t_arr
            .get(2)
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
        {
            if !u.trim().is_empty() {
                out.push(format!("**User:** {}", u.trim()));
            }
        }
        if let Some(a_txt) = t_arr
            .get(3)
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_array())
            .and_then(|a| a.get(1))
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
        {
            let cleaned = clean_reply_text(a_txt);
            if !cleaned.is_empty() {
                out.push(format!("**Gemini:** {}", cleaned));
            }
        }
    }
}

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
    if code != 200 || tok.is_empty() || tok.starts_with('<') || tok.contains('\n') || tok.contains('\r') || tok.len() > 512 {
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

fn base64_encode_std(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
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
    base64_encode_std(&raw)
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
                .and_then(|v| v.as_str().map(|s| s.to_string()).or_else(|| v.as_u64().map(|n| n.to_string())))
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
        if frame_text.len() >= best_text.len() && !frame_text.trim().is_empty() {
            best_text = frame_text;
        }
    }

    let cleaned = clean_reply_text(&best_text);
    if !cleaned.is_empty() {
        return Ok(ChatReply {
            text: cleaned,
            conversation_id: conv_id,
            request_id: req_id,
            response_id: resp_id,
            images: Vec::new(),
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
    let mut xsrf = if !cached_xsrf.trim().is_empty() {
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
        req_pairs.push((
            "requestedModeId",
            JsonValue::String(model_id.to_string()),
        ));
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

    if is_xsrf_400(code, &resp) {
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
        return Err(ClientError::Parse(format!(
            "upstream /agent HTTP {}",
            code
        )));
    }

    let reply = parse_graphql_agent_reply(&resp, conv_id, req_id, resp_id)?;
    Ok(AgentChatOutcome {
        reply,
        xsrf_token: xsrf,
        agent_supported: true,
        locale: meta.locale,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn send_chat_auto(
    base: &Path,
    acc: &mut Account,
    message: &str,
    model_id: &str,
    mode_category_num: u32,
    effort: &str,
    conv_id: &str,
    req_id: &str,
    resp_id: &str,
    context_prefix: &str,
    files: &[String],
    feature_mode: Option<u32>,
    transport: &str,
) -> Result<(ChatReply, &'static str), ClientError> {
    let force_app = transport.eq_ignore_ascii_case("app")
        || feature_mode.is_some()
        || !files.is_empty();

    if !force_app {
        match send_agent_chat(
            &acc.cookie,
            &acc.graphql_xsrf,
            message,
            model_id,
            mode_category_num,
            effort,
            conv_id,
            req_id,
            resp_id,
            context_prefix,
        ) {
            Ok(outcome) => {
                let mut changed = false;
                if !acc.agent_supported {
                    acc.agent_supported = true;
                    changed = true;
                }
                if !outcome.xsrf_token.is_empty() && acc.graphql_xsrf != outcome.xsrf_token {
                    acc.graphql_xsrf = outcome.xsrf_token;
                    changed = true;
                }
                if !outcome.locale.is_empty() && acc.locale != outcome.locale {
                    acc.locale = outcome.locale;
                    changed = true;
                }
                if changed {
                    let _ = save_account(base, acc);
                }
                return Ok((outcome.reply, "agent"));
            }
            Err(e @ ClientError::AuthExpired(_)) | Err(e @ ClientError::RateLimited429(_)) => {
                return Err(e);
            }
            Err(ClientError::Parse(msg)) if msg == "agent_unsupported" => {
                if acc.agent_supported {
                    acc.agent_supported = false;
                    let _ = save_account(base, acc);
                }
            }
            Err(ClientError::Parse(_)) | Err(ClientError::Network(_)) => {
                // Transparent fallback to /app StreamGenerate.
            }
        }
    }

    let reply = send_chat(
        &acc.cookie,
        message,
        model_id,
        conv_id,
        req_id,
        resp_id,
        context_prefix,
        files,
        feature_mode,
    )?;
    Ok((reply, "app"))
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
