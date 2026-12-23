// Clean-room HTTPS transport via `curl --config -` so cookies never leak in process argv.

use crate::json::{parse_json, JsonValue};
use crate::storage::{media_output_dir, now_ms, save_account, video_output_dir, Account, ModelInfo};
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct SessionMeta {
    pub csrf_token: String,
    pub build_label: String,
    pub session_id: String,
    pub email: String,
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
