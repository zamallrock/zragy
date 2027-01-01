// Clean-room HTTPS transport via `curl --config -` so cookies never leak in process argv.

use crate::json::{parse_json, JsonValue};
use crate::storage::{
    now_ms, preview_cache_dir, prune_preview_cache, save_account, Account, ModelInfo,
};
use std::env;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

mod agent;
mod media;
pub use agent::*;
pub use media::*;

pub const DEFAULT_GQL_SUB_SIGNATURE: &str = "2//jkyLeqbh5nmFyM/1TSaWdaQv9jYNtCq858xN60Xi+M=";
pub(super) const CLIENT_CAPABILITIES_IDS: &[u32] = &[4, 33, 22, 6, 16, 19, 20, 38];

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
    pub thumbnail_path: Option<String>,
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

pub(super) fn curl_escape_cfg(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\0', '\r', '\n'], "")
}

pub(super) fn is_valid_rfc1123_host(host_lc: &str) -> bool {
    if host_lc.is_empty()
        || host_lc.len() > 253
        || host_lc.starts_with('.')
        || host_lc.ends_with('.')
    {
        return false;
    }
    host_lc.split('.').all(|label| {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let bytes = label.as_bytes();
        bytes[0].is_ascii_alphanumeric()
            && bytes[bytes.len() - 1].is_ascii_alphanumeric()
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
    })
}

pub(super) fn resolve_https_redirect(current: &str, location: &str) -> Option<String> {
    let loc = location.trim();
    if loc.is_empty()
        || loc.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '@' | '\\' | '{' | '}' | '[' | ']')
        })
    {
        return None;
    }
    if loc.starts_with("https://") {
        return Some(loc.to_string());
    }
    if loc.starts_with("//") {
        return Some(format!("https:{}", loc));
    }
    if loc.starts_with('/') {
        let rest = current.strip_prefix("https://")?;
        let origin_end = rest.find(&['/', '?', '#'][..]).unwrap_or(rest.len());
        let origin = &rest[..origin_end];
        return Some(format!("https://{}{}", origin, loc));
    }
    None
}

pub fn classify_gemini_redirect(current_url: &str, location: &str) -> Result<String, ClientError> {
    let next_url = resolve_https_redirect(current_url, location).ok_or_else(|| {
        ClientError::Network("redirect blocked for security: invalid redirect URL".to_string())
    })?;
    let rest = &next_url["https://".len()..];
    let authority = rest.split(&['/', '?', '#'][..]).next().unwrap_or("");
    if authority.is_empty() || authority.starts_with('[') {
        return Err(ClientError::Network(
            "redirect blocked for security: invalid redirect URL".to_string(),
        ));
    }
    let host = match authority.split_once(':') {
        Some((h, port)) => {
            if port != "443" {
                return Err(ClientError::Network(
                    "redirect blocked for security: disallowed port".to_string(),
                ));
            }
            h
        }
        None => authority,
    };
    let host_lc = host.to_ascii_lowercase();
    if !is_valid_rfc1123_host(&host_lc) {
        return Err(ClientError::Network(
            "redirect blocked for security: invalid host".to_string(),
        ));
    }
    if host_lc == "accounts.google.com" {
        return Err(ClientError::AuthExpired(
            "redirected to Google login".to_string(),
        ));
    }
    if host_lc != "gemini.google.com" {
        return Err(ClientError::Network(
            "redirect blocked for security: disallowed host".to_string(),
        ));
    }
    Ok(next_url)
}

pub(super) fn run_curl_with_stdin_config(cfg: &str) -> Result<std::process::Output, String> {
    let mut cmd = Command::new("curl");
    cmd.arg("-q").arg("--config").arg("-");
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
        .map_err(|e| format!("spawn curl failed: {}", e))?;

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(we) = stdin.write_all(cfg.as_bytes()) {
            drop(stdin);
            let _ = child.kill();
            let stderr_msg = match child.wait_with_output() {
                Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
                Err(_) => String::new(),
            };
            return Err(if stderr_msg.is_empty() {
                format!("write curl config failed: {}", we)
            } else {
                format!("write curl config failed: {} ({})", we, stderr_msg)
            });
        }
    }

    child
        .wait_with_output()
        .map_err(|e| format!("wait curl failed: {}", e))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn curl_request_meta(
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
    let marker = "\n__ZRAGY_META__:";
    let max_hops = if follow_redirects { 5 } else { 0 };
    let mut current_url = url.to_string();
    let mut current_post_body = post_body;
    let mut current_content_type = content_type;

    for hop in 0..=max_hops {
        let mut cfg = String::new();
        cfg.push_str(&format!("url = \"{}\"\n", curl_escape_cfg(&current_url)));
        cfg.push_str("globoff\n");
        cfg.push_str("silent\n");
        cfg.push_str("show-error\n");
        cfg.push_str("compressed\n");
        cfg.push_str("proto = \"=https\"\n");
        cfg.push_str(&format!("max-time = {}\n", timeout_secs));
        if let Some(st) = stall_timeout_secs {
            cfg.push_str("speed-limit = 100\n");
            cfg.push_str(&format!("speed-time = {}\n", st));
        }
        cfg.push_str("write-out = \"\\n__ZRAGY_META__:%{http_code}|%{redirect_url}\"\n");
        cfg.push_str("user-agent = \"Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36\"\n");
        if !cookie.trim().is_empty() {
            cfg.push_str(&format!(
                "header = \"Cookie: {}\"\n",
                curl_escape_cfg(cookie)
            ));
        }
        if let Some(ct) = current_content_type {
            cfg.push_str(&format!(
                "header = \"Content-Type: {}\"\n",
                curl_escape_cfg(ct)
            ));
        }
        for (k, v) in extra_headers {
            cfg.push_str(&format!(
                "header = \"{}: {}\"\n",
                curl_escape_cfg(k),
                curl_escape_cfg(v)
            ));
        }
        if let Some(body) = current_post_body {
            cfg.push_str(&format!("data-raw = \"{}\"\n", curl_escape_cfg(body)));
        }

        let out = run_curl_with_stdin_config(&cfg).map_err(ClientError::Network)?;

        if !out.status.success() {
            if allow_partial_timeout && out.status.code() == Some(28) {
                let partial = String::from_utf8_lossy(&out.stdout).to_string();
                if partial.contains("wrb.fr") || partial.contains("\"generate\"") {
                    let cleaned = if let Some(idx) = partial.rfind(marker) {
                        partial[..idx].to_string()
                    } else {
                        partial
                    };
                    return Ok((200, current_url, cleaned));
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
        let (body, code, redir_str) = if let Some(idx) = full.rfind(marker) {
            let meta_str = full[idx + marker.len()..].trim();
            let (code_str, redir) = meta_str.split_once('|').unwrap_or((meta_str, ""));
            let code = code_str.trim().parse::<u16>().unwrap_or(0);
            (full[..idx].to_string(), code, redir.trim().to_string())
        } else {
            (full, 0, String::new())
        };

        if follow_redirects && matches!(code, 301 | 302 | 303 | 307 | 308) && !redir_str.is_empty()
        {
            let next_url = classify_gemini_redirect(&current_url, &redir_str)?;
            if hop == max_hops {
                return Err(ClientError::Network("too many redirects".to_string()));
            }
            if matches!(code, 301..=303) {
                current_post_body = None;
                current_content_type = None;
            }
            current_url = next_url;
            continue;
        }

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
        return Ok((code, current_url, body));
    }

    Err(ClientError::Network("too many redirects".to_string()))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn curl_request(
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

pub(super) fn extract_between(haystack: &str, prefix: &str, terminator: char) -> Option<String> {
    let idx = haystack.find(prefix)?;
    let rest = &haystack[idx + prefix.len()..];
    let end = rest.find(terminator)?;
    Some(rest[..end].to_string())
}

pub fn extract_email_from_html(html: &str) -> Option<String> {
    for marker in [
        "\"email\":\"",
        "\"oPEP7c\":\"",
        "aria-label=\"Google Account: ",
    ] {
        if let Some(idx) = html.find(marker) {
            let slice = &html[idx + marker.len()..];
            let mut end = slice
                .find(['"', ')', ' ', '<'])
                .unwrap_or_else(|| slice.len().min(96));
            while end > 0 && !slice.is_char_boundary(end) {
                end -= 1;
            }
            let cand = slice[..end].trim();
            if cand.contains('@') && cand.contains('.') && !cand.contains(' ') {
                return Some(cand.to_ascii_lowercase());
            }
        }
    }
    None
}

pub(super) fn extract_locale_from_html(html: &str) -> String {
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

pub(super) fn extract_gql_signature_from_html(html: &str) -> String {
    let key = "graphqlSubscriptionChatTransportSubscription";
    let mut rest = html;
    while let Some(idx) = rest.find(key) {
        let after = &rest[idx + key.len()..];
        let trimmed = after.trim_start_matches(['"', '\'', ' ', ',', ':']);
        if let Some(end) = trimmed.find(['"', '\'']) {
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

pub(super) fn is_agent_effective_url(eff_url: &str) -> bool {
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

pub fn parse_session_meta_from_html(
    code: u16,
    html: &str,
    require_csrf: bool,
) -> Result<SessionMeta, ClientError> {
    if code == 302 || code == 303 {
        return Err(ClientError::AuthExpired(
            "redirected to Google login".to_string(),
        ));
    }
    let csrf_token = extract_between(html, "\"SNlM0e\":\"", '"').unwrap_or_default();
    let build_label = extract_between(html, "\"cfb2h\":\"", '"').unwrap_or_default();
    let session_id = extract_between(html, "\"FdrFJe\":\"", '"').unwrap_or_default();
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
        if lower.contains("max-age=0")
            || lower.contains("01 jan 1970")
            || lower.contains("01-jan-1970")
        {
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

fn parse_http_status_line(line: &str) -> Option<(u16, &str)> {
    let bytes = line.as_bytes();
    if bytes.len() < 10 || !bytes[..5].eq_ignore_ascii_case(b"http/") {
        return None;
    }
    let sp = line.find(' ')?;
    let rest = line[sp + 1..].trim_start();
    if rest.len() < 3 || !rest.as_bytes()[..3].iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if rest.len() > 3 && rest.as_bytes()[3] != b' ' && rest.as_bytes()[3] != b'\t' {
        return None;
    }
    let code = rest[..3].parse::<u16>().ok()?;
    let reason = rest[3..].trim();
    Some((code, reason))
}

pub fn parse_rotate_cookies_response(raw: &str) -> Result<Vec<String>, String> {
    let mut in_block = false;
    let mut block_status: Option<u16> = None;
    let mut block_skip_preamble = false;
    let mut block_cookies: Vec<String> = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            if !in_block {
                continue;
            }
            if block_skip_preamble {
                in_block = false;
                block_status = None;
                block_skip_preamble = false;
                block_cookies.clear();
                continue;
            }
            break;
        }
        if !in_block {
            if let Some((code, reason)) = parse_http_status_line(trimmed) {
                let reason_lc = reason.to_ascii_lowercase();
                let is_preamble = (100..200).contains(&code)
                    || (code == 200
                        && (reason_lc.contains("connection established")
                            || reason_lc.contains("tunnel established")));
                in_block = true;
                block_status = Some(code);
                block_skip_preamble = is_preamble;
                block_cookies.clear();
            }
            continue;
        }
        if !block_skip_preamble {
            if let Some((name, val)) = trimmed.split_once(':') {
                if name.trim().eq_ignore_ascii_case("set-cookie") {
                    block_cookies.push(val.trim().to_string());
                }
            }
        }
    }

    if !block_skip_preamble && block_status == Some(200) {
        Ok(block_cookies)
    } else {
        Err("RotateCookies returned non-200 status".to_string())
    }
}

/// Call Google's live `RotateCookies` endpoint using curl stdin config (cookie never in argv).
pub fn rotate_google_cookies(cookie: &str) -> Result<(String, bool), String> {
    if cookie.trim().is_empty() {
        return Err("empty cookie".to_string());
    }
    let mut cfg = String::new();
    cfg.push_str("url = \"https://accounts.google.com/RotateCookies\"\n");
    cfg.push_str("globoff\n");
    cfg.push_str("request = \"POST\"\n");
    cfg.push_str("silent\n");
    cfg.push_str("show-error\n");
    cfg.push_str("include\n");
    cfg.push_str("proto = \"=https\"\n");
    cfg.push_str("max-time = 20\n");
    cfg.push_str("header = \"Content-Type: application/json\"\n");
    cfg.push_str("header = \"Origin: https://accounts.google.com\"\n");
    cfg.push_str("header = \"Referer: https://accounts.google.com/RotateCookiesPage\"\n");
    cfg.push_str("user-agent = \"Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36\"\n");
    cfg.push_str(&format!(
        "header = \"Cookie: {}\"\n",
        curl_escape_cfg(cookie)
    ));
    cfg.push_str("data-raw = \"[000,\\\"-0000000000000000000\\\"]\"\n");

    let out = run_curl_with_stdin_config(&cfg)?;
    if !out.status.success() {
        return Err(format!(
            "curl rotate failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let set_cookies = parse_rotate_cookies_response(&raw)?;
    Ok(merge_set_cookies(cookie, &set_cookies))
}

/// Read-only cookie rotation probe (never writes accounts/*.json on disk).
pub fn probe_fresh_cookie_readonly(cookie: &str) -> Option<String> {
    match rotate_google_cookies(cookie) {
        Ok((merged, _)) if !merged.trim().is_empty() => Some(merged),
        _ => None,
    }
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
    let rotate_res = rotate_google_cookies(&acc.cookie);
    if let Ok((merged, changed)) = rotate_res {
        if !force || changed {
            acc.last_cookie_refresh_ms = now;
            if changed && !merged.is_empty() {
                acc.cookie = merged;
            }
            let _ = save_account(base, acc);
            return changed;
        }
    }
    if force {
        let profile_key = if acc.email.trim().is_empty() {
            &acc.id
        } else {
            &acc.email
        };
        if let Ok(fresh_cookie) =
            crate::desktop_login::refresh_cookies_headless(base, profile_key, 25)
        {
            if !fresh_cookie.is_empty() {
                acc.cookie = fresh_cookie;
                acc.last_cookie_refresh_ms = now;
                let _ = save_account(base, acc);
                return true;
            }
        }
    }
    false
}

pub fn fetch_app_session_meta(cookie: &str) -> Result<SessionMeta, ClientError> {
    let require_csrf = !cookie.is_empty();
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

pub fn fetch_session_meta(cookie: &str) -> Result<SessionMeta, ClientError> {
    let require_csrf = !cookie.is_empty();
    // Probe /agent first so accounts with Agent access automatically use GraphQL.
    match curl_request_meta(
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
        Ok((code, eff_url, html)) => {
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
        Err(ClientError::AuthExpired(m)) => return Err(ClientError::AuthExpired(m)),
        Err(_) => {}
    }

    fetch_app_session_meta(cookie)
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

pub fn probe_models_with_meta(
    cookie: &str,
    meta: &SessionMeta,
) -> Result<Vec<ModelInfo>, ClientError> {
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
    if !resp.contains("wrb.fr") || !resp.contains("otAQ7b") {
        return Err(ClientError::Parse(
            "otAQ7b frame missing from batchexecute response".to_string(),
        ));
    }
    Ok(parse_models_from_batchexecute(&resp))
}

pub fn sync_models(cookie: &str) -> Result<(SessionMeta, Vec<ModelInfo>), ClientError> {
    let meta = fetch_session_meta(cookie)?;
    let models = probe_models_with_meta(cookie, &meta)?;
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
                            slug: if slug.is_empty() {
                                id.to_string()
                            } else {
                                slug
                            },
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
        format!(
            "[{}]",
            JsonValue::String(full_prompt.to_string()).to_json_string()
        )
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
            let nulls = std::iter::repeat_n("null", 46)
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "[{},[\"en\"],{},{},{}]",
                prompt_field, conv_field, nulls, fm
            )
        }
        _ => format!("[{},null,{}]", prompt_field, conv_field),
    }
}

pub fn should_retry_app_generic_error(
    effective_model_id: &str,
    conv_id: &str,
    has_uploaded_files: bool,
    reply: &ChatReply,
) -> bool {
    reply.images.is_empty()
        && is_gemini_generic_error_reply(&reply.text)
        && (!effective_model_id.is_empty() || (conv_id.is_empty() && !has_uploaded_files))
}

#[allow(clippy::too_many_arguments)]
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
    // Omit model header when locking Nano Banana / Veo or sending media attachments on /app,
    // because /agent-only model IDs (e.g. neon) stall on /app StreamGenerate with uploaded files.
    let effective_model_id = if feature_mode == Some(FEATURE_MODE_NANO_BANANA)
        || feature_mode == Some(FEATURE_MODE_VEO)
        || !uploaded.is_empty()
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
    let reply = match first {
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
        Err(ClientError::Parse(_)) if !effective_model_id.is_empty() => send_chat_once(
            cookie,
            message,
            "",
            conv_id,
            req_id,
            resp_id,
            context_prefix,
            &uploaded,
            feature_mode,
        )?,
        Ok(r)
            if should_retry_app_generic_error(
                effective_model_id,
                conv_id,
                !uploaded.is_empty(),
                &r,
            ) =>
        {
            match send_chat_once(
                cookie,
                message,
                "",
                conv_id,
                req_id,
                resp_id,
                context_prefix,
                &uploaded,
                feature_mode,
            ) {
                Ok(retry_r)
                    if !retry_r.images.is_empty()
                        || !is_gemini_generic_error_reply(&retry_r.text) =>
                {
                    retry_r
                }
                Err(e @ ClientError::RateLimited429(_)) | Err(e @ ClientError::AuthExpired(_)) => {
                    return Err(e);
                }
                _ => r,
            }
        }
        other => other?,
    };

    Ok(reply)
}

pub fn cache_reply_images(cookie: &str, reply: &mut ChatReply, cache_dir: &Path, prune_max: usize) {
    if reply.images.is_empty() {
        return;
    }
    let mut cached_any = false;
    for (i, img) in reply.images.iter_mut().take(4).enumerate() {
        if let Ok(saved) = download_generated_image(cookie, &img.url, cache_dir, i + 1) {
            img.saved_path = Some(saved.to_string_lossy().to_string());
            cached_any = true;
        }
    }
    if cached_any {
        prune_preview_cache(cache_dir, prune_max);
    }
}

#[allow(clippy::too_many_arguments)]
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
    let meta = fetch_app_session_meta(cookie)?;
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
    let has_video = uploaded.iter().any(|u| is_video_ext(&u.filename));
    let (timeout_secs, stall_secs) = if has_video {
        (160, Some(120))
    } else if !uploaded.is_empty() || feature_mode.is_some() {
        (120, Some(75))
    } else {
        (120, Some(45))
    };
    let (_code, resp) = curl_request(
        &url,
        cookie,
        Some(&body),
        Some("application/x-www-form-urlencoded;charset=UTF-8"),
        &extra_headers,
        timeout_secs,
        stall_secs,
        true,
    )?;
    parse_stream_reply(&resp, conv_id, req_id, resp_id)
}

fn strip_internal_agent_tags(line: &str) -> String {
    const TAG_PREFIX: &str = "<styleelicitation";
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(idx) = lower.find(TAG_PREFIX) else {
            out.push_str(rest);
            break;
        };
        let after_prefix = &rest[idx + TAG_PREFIX.len()..];
        let trimmed_after = after_prefix.trim_start();
        if let Some(after_tag) = trimmed_after.strip_prefix("/>") {
            out.push_str(&rest[..idx]);
            rest = after_tag;
        } else {
            let step = idx + TAG_PREFIX.len();
            out.push_str(&rest[..step]);
            rest = &rest[step..];
        }
    }
    out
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

    let mut out: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut blank_run: usize = 0;
    for raw_line in cleaned.lines() {
        let lead = raw_line.trim_start();
        if lead.starts_with("```") || lead.starts_with("~~~") {
            let line = if !in_fence && lead.starts_with("```") {
                if let Some(qidx) = raw_line.find("?code_reference") {
                    raw_line[..qidx].trim_end()
                } else {
                    raw_line.trim_end()
                }
            } else {
                raw_line.trim_end()
            };
            in_fence = !in_fence;
            blank_run = 0;
            out.push(line.to_string());
            continue;
        }
        if in_fence {
            let line = raw_line.trim_end();
            if !line.is_empty() {
                blank_run = 0;
            }
            out.push(line.to_string());
            continue;
        }
        let stripped = strip_internal_agent_tags(raw_line);
        let line = stripped.trim_end();
        if line.is_empty() {
            blank_run += 1;
            if blank_run == 1 {
                out.push(String::new());
            }
        } else {
            blank_run = 0;
            out.push(line.to_string());
        }
    }
    out.join("\n").trim().to_string()
}

pub(super) fn collect_generated_images(val: &JsonValue, urls: &mut Vec<String>) {
    match val {
        JsonValue::String(s) => {
            if (s.starts_with("https://lh3.googleusercontent.com/gg-dl/")
                || s.starts_with("https://lh3.googleusercontent.com/gg/"))
                && !urls.iter().any(|u| u == s)
            {
                urls.push(s.clone());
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

pub fn parse_stream_reply(
    raw: &str,
    fallback_conv: &str,
    fallback_req: &str,
    fallback_resp: &str,
) -> Result<ChatReply, ClientError> {
    let mut primary_text = String::new();
    let mut primary_resp_id = String::new();
    let mut alt_text = String::new();
    let mut alt_resp_id = String::new();
    let mut conv_id = fallback_conv.to_string();
    let mut req_id = fallback_req.to_string();
    let mut resp_id = fallback_resp.to_string();
    let mut fallback_cand_resp = String::new();
    let mut image_urls: Vec<String> = Vec::new();
    let mut wrb_error_code: Option<u64> = None;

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
            if wrb_error_code.is_none() {
                wrb_error_code = row
                    .get(5)
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|v| v.as_u64());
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
            if let Some(meta) = payload
                .as_array()
                .and_then(|a| a.get(1))
                .and_then(|v| v.as_array())
            {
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
            if let Some(cands) = payload
                .as_array()
                .and_then(|a| a.get(4))
                .and_then(|v| v.as_array())
            {
                for (cidx, cand_val) in cands.iter().enumerate() {
                    let cand = match cand_val.as_array() {
                        Some(c) => c,
                        None => continue,
                    };
                    let cand_rc = cand.first().and_then(|v| v.as_str()).unwrap_or("");
                    if cidx == 0 && fallback_cand_resp.is_empty() && !cand_rc.is_empty() {
                        fallback_cand_resp = cand_rc.to_string();
                    }
                    let mut cand_text = String::new();
                    if let Some(parts) = cand.get(1).and_then(|v| v.as_array()) {
                        let non_empty: Vec<&str> = parts
                            .iter()
                            .filter_map(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .collect();
                        if !non_empty.is_empty() {
                            cand_text = non_empty.join("\n");
                        }
                    }
                    if cand_text.is_empty() {
                        continue;
                    }
                    // Always prefer primary candidate (cands[0]) over draft alternatives (cands[1..]).
                    if cidx == 0 {
                        if cand_text.len() >= primary_text.len() {
                            primary_text = cand_text;
                            if !cand_rc.is_empty() {
                                primary_resp_id = cand_rc.to_string();
                            }
                        }
                    } else if cand_text.len() >= alt_text.len() {
                        alt_text = cand_text;
                        if !cand_rc.is_empty() {
                            alt_resp_id = cand_rc.to_string();
                        }
                    }
                }
            }
        }
    }

    let primary_cleaned = clean_reply_text(&primary_text);
    let mut cleaned = if !primary_cleaned.is_empty() {
        if !primary_resp_id.is_empty() {
            resp_id = primary_resp_id;
        }
        primary_cleaned
    } else {
        if !alt_resp_id.is_empty() {
            resp_id = alt_resp_id;
        }
        clean_reply_text(&alt_text)
    };

    if resp_id.is_empty() && !fallback_cand_resp.is_empty() {
        resp_id = fallback_cand_resp;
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
    if cleaned.is_empty() {
        if !images.is_empty() {
            cleaned = "Gambar berhasil dibuat oleh Gemini Web.".to_string();
        } else if raw.trim().is_empty() {
            return Err(ClientError::Parse(
                "could not extract reply text from Gemini response (empty body)".to_string(),
            ));
        } else if let Some(code) = wrb_error_code {
            return Err(ClientError::Parse(format!(
                "could not extract reply text from Gemini response (wrb.fr error code {})",
                code
            )));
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
    if let JsonValue::Array(arr) = val {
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
        return Ok(format!(
            "Percakapan {} ditemukan tetapi tidak ada teks yang bisa diekstrak.",
            cid
        ));
    }
    Ok(snippets.join("\n\n---\n\n"))
}

fn collect_chat_turns(payload: &JsonValue, out: &mut Vec<String>) {
    let turns = match payload
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.as_array())
    {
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
    let force_app =
        transport.eq_ignore_ascii_case("app") || feature_mode.is_some() || !files.is_empty();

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
            Ok(mut outcome) => {
                if !outcome.reply.images.is_empty() {
                    cache_reply_images(
                        &acc.cookie,
                        &mut outcome.reply,
                        &preview_cache_dir(base),
                        40,
                    );
                }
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

    let mut reply = send_chat(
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
    if !reply.images.is_empty() {
        cache_reply_images(&acc.cookie, &mut reply, &preview_cache_dir(base), 40);
    }
    Ok((reply, "app"))
}

pub fn is_gemini_generic_error_reply(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 280 || trimmed.contains("```") {
        return false;
    }
    let normalized = trimmed.replace(['\u{2019}', '\u{2018}'], "'");
    let lower = normalized.to_ascii_lowercase();
    let len = lower.chars().count();
    let is_quoted_en_error = lower.contains("\"i encountered an error\"")
        || lower.contains("'i encountered an error'")
        || lower.contains("\"i seem to be encountering an error\"");
    let is_quoted_id_error = lower.contains("\"saya mengalami kesalahan\"")
        || lower.contains("'saya mengalami kesalahan'");

    lower.contains("i seem to be encountering an error") && !is_quoted_en_error
        || (!is_quoted_en_error
            && len <= 180
            && lower.contains("i encountered an error")
            && (lower.starts_with("i encountered an error")
                || lower.starts_with("sorry, i encountered an error")
                || lower.contains("try again")
                || lower.contains("doing what you asked")
                || lower.contains("something else")
                || lower.contains("processing")
                || lower.contains("request")
                || lower.contains("right now")))
        || (!is_quoted_en_error
            && len <= 180
            && lower.contains("encountered an error")
            && (lower.contains("try again")
                || lower.contains("doing what you asked")
                || lower.contains("something else")))
        || (len <= 180 && lower.contains("error doing what you asked"))
        || lower.contains("can i try something else for you")
        || lower.contains("sepertinya saya mengalami kesalahan")
        || (!is_quoted_id_error
            && len <= 180
            && lower.contains("saya mengalami kesalahan")
            && (lower.starts_with("saya mengalami kesalahan")
                || lower.starts_with("maaf, saya mengalami kesalahan")
                || lower.contains("coba lagi")
                || lower.contains("hal lain")
                || lower.contains("memproses")
                || lower.contains("permintaan")))
        || lower.contains("unable to process your request")
        || lower.contains("couldn't process your request")
        || lower.contains("could not process your request")
        || (len <= 180
            && (lower.contains("tidak dapat memproses permintaan")
                || lower.contains("tak dapat memproses permintaan")))
        || (len <= 160
            && lower.contains("something went wrong")
            && (lower.contains("try again")
                || lower.contains("something else")
                || lower.starts_with("something went wrong")
                || lower.starts_with("sorry, something went wrong")
                || lower.starts_with("oops, something went wrong")))
        || (len <= 160
            && lower.contains("terjadi kesalahan")
            && (lower.contains("coba lagi")
                || lower.contains("sesuatu yang lain")
                || lower.contains("tidak dapat memproses")))
        || (len <= 160 && lower.contains("ada yang tidak beres") && lower.contains("coba lagi"))
        || (len <= 180
            && lower.contains("having trouble")
            && (lower.contains("try again") || lower.contains("right now")))
}

pub fn looks_like_image_request(prompt: &str) -> bool {
    if prompt.contains("```") {
        return false;
    }
    let lower = prompt.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return false;
    }

    const STRONG_TOKENS: &[&str] = &[
        "gambar",
        "gambarnya",
        "gambarkan",
        "lukisan",
        "ilustrasi",
        "mockup",
        "wallpaper",
    ];
    if tokens.iter().any(|t| STRONG_TOKENS.contains(t)) {
        return true;
    }

    const STRONG_PHRASES: &[&str] = &[
        "mock-up",
        "generate image",
        "generate an image",
        "create image",
        "create an image",
        "make an image",
        "render image",
        "edit image",
        "draw a ",
        "draw an ",
        "draw me ",
        "draw the ",
    ];
    if STRONG_PHRASES.iter().any(|p| lower.contains(p)) {
        return true;
    }

    const ASSET_TOKENS: &[&str] = &[
        "foto",
        "fotonya",
        "logo",
        "logonya",
        "poster",
        "banner",
        "thumbnail",
        "ikon",
        "icon",
        "illustration",
        "sketch",
        "image",
        "visualisasi",
    ];
    const VERB_TOKENS: &[&str] = &[
        "buat",
        "buatkan",
        "bikin",
        "bikinkan",
        "coba",
        "lihat",
        "liat",
        "tampilkan",
        "kasih",
        "desain",
        "desainkan",
        "ubah",
        "edit",
        "ganti",
        "generate",
        "create",
        "make",
        "draw",
        "design",
        "render",
        "show",
        "redraw",
    ];
    let has_picture = {
        let count = tokens.iter().filter(|t| **t == "picture").count();
        count > 1 || (count == 1 && !lower.contains("big picture"))
    };
    let has_asset = has_picture || tokens.iter().any(|t| ASSET_TOKENS.contains(t));
    let has_verb = tokens.iter().any(|t| VERB_TOKENS.contains(t));
    has_asset && has_verb
}

pub fn looks_like_image_request_with_media(prompt: &str, has_media: bool) -> bool {
    if !has_media {
        return looks_like_image_request(prompt);
    }
    if prompt.contains("```") {
        return false;
    }
    let lower = prompt.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return false;
    }

    const CREATE_PHRASES: &[&str] = &[
        "edit image",
        "edit photo",
        "edit gambar",
        "edit foto",
        "ubah gambar",
        "ubah foto",
        "ganti background",
        "remove background",
        "hapus background",
        "generate image",
        "generate an image",
        "create image",
        "create an image",
        "make an image",
        "render image",
        "mock-up",
    ];
    if CREATE_PHRASES.iter().any(|p| lower.contains(p)) {
        return true;
    }

    const UNAMBIGUOUS_VISUAL_TOKENS: &[&str] = &[
        "restyle",
        "upscale",
        "redraw",
        "gambarkan",
        "lukisan",
        "ilustrasi",
        "mockup",
        "wallpaper",
    ];
    if tokens.iter().any(|t| UNAMBIGUOUS_VISUAL_TOKENS.contains(t)) {
        return true;
    }

    const EDIT_VERBS: &[&str] = &[
        "edit",
        "ubah",
        "ganti",
        "buat",
        "buatkan",
        "bikin",
        "bikinkan",
        "generate",
        "create",
        "desain",
        "desainkan",
        "render",
        "variation",
        "variasi",
        "hilangkan",
        "hapus",
        "remove",
        "jadikan",
        "warnai",
        "perjelas",
        "enhance",
        "blur",
        "crop",
        "resize",
    ];
    // Intentionally excludes non-visual/Q&A nouns like "screenshot", "komentar", "balasan", "post".
    const VISUAL_TARGETS: &[&str] = &[
        "gambar",
        "gambarnya",
        "foto",
        "fotonya",
        "image",
        "photo",
        "picture",
        "background",
        "latar",
        "warna",
        "color",
        "style",
        "gaya",
        "logo",
        "logonya",
        "ikon",
        "icon",
        "poster",
        "banner",
        "thumbnail",
        "avatar",
        "objek",
        "object",
        "watermark",
        "lighting",
        "pencahayaan",
        "kartun",
        "anime",
        "3d",
        "sketsa",
        "sketch",
    ];
    let has_verb = tokens.iter().any(|t| EDIT_VERBS.contains(t));
    let has_target = tokens.iter().any(|t| VISUAL_TARGETS.contains(t));
    has_verb && has_target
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
