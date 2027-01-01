// Clean-room Pure Rust (std-only) Desktop browser login via loopback CDP & RFC 6455 WebSocket.
// Apache-2.0, Copyright 2026 zamallrock.

use crate::gemini_client::sync_models;
use crate::json::{obj, parse_json, JsonValue};
use crate::storage::{
    account_id_from_email, current_day_key, ensure_dir_0700, load_config, now_ms,
    parse_netscape_cookies_txt, save_account, save_config, sync_dynamic_model_skills, Account,
};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct LoginOutcome {
    pub email: String,
    pub account_id: String,
    pub models_count: usize,
    pub skills_synced: usize,
    pub method: String,
    pub agent_supported: bool,
}

impl LoginOutcome {
    pub fn to_json_value(&self) -> JsonValue {
        obj(vec![
            ("ok", JsonValue::Bool(true)),
            ("email", JsonValue::String(self.email.clone())),
            ("account_id", JsonValue::String(self.account_id.clone())),
            ("models_count", JsonValue::Number(self.models_count as f64)),
            (
                "skills_synced",
                JsonValue::Number(self.skills_synced as f64),
            ),
            ("method", JsonValue::String(self.method.clone())),
            ("agent_supported", JsonValue::Bool(self.agent_supported)),
            ("active", JsonValue::Bool(true)),
        ])
    }
}

fn is_android_without_display() -> bool {
    let has_display = env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
        || env::var("WAYLAND_DISPLAY")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
    if has_display {
        return false;
    }
    Path::new("/data/user/0/com.agy.zr").exists()
        || env::var("ANDROID_ROOT")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
}

fn which_in_path(name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn find_chromium_browser() -> Option<PathBuf> {
    if let Ok(override_path) = env::var("ZRAGY_BROWSER") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    if is_android_without_display() {
        return None;
    }

    #[cfg(target_os = "macos")]
    {
        let candidates = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ];
        for c in candidates {
            let p = PathBuf::from(c);
            if p.is_file() {
                return Some(p);
            }
        }
        for name in [
            "google-chrome",
            "chromium",
            "brave-browser",
            "microsoft-edge",
        ] {
            if let Some(p) = which_in_path(name) {
                return Some(p);
            }
        }
        None
    }

    #[cfg(target_os = "windows")]
    {
        let mut bases = Vec::new();
        for key in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
            if let Ok(v) = env::var(key) {
                if !v.trim().is_empty() {
                    bases.push(PathBuf::from(v));
                }
            }
        }
        let rels = [
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
            r"Chromium\Application\chrome.exe",
        ];
        for b in &bases {
            for r in rels {
                let p = b.join(r);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        for name in ["chrome.exe", "msedge.exe", "brave.exe"] {
            if let Some(p) = which_in_path(name) {
                return Some(p);
            }
        }
        None
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let names = [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "brave-browser",
            "brave",
            "microsoft-edge",
            "microsoft-edge-stable",
            "vivaldi",
        ];
        for name in names {
            if let Some(p) = which_in_path(name) {
                return Some(p);
            }
        }
        for dir in ["/usr/bin", "/usr/local/bin", "/snap/bin"] {
            for name in names {
                let p = Path::new(dir).join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        None
    }
}

pub fn validate_loopback_ws_url(ws_url: &str) -> Result<(u16, String), String> {
    if ws_url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("CDP WebSocket URL contains invalid control/whitespace characters".to_string());
    }
    let rest = ws_url
        .strip_prefix("ws://")
        .ok_or_else(|| "CDP WebSocket URL must use ws:// scheme".to_string())?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if !path.starts_with('/') {
        return Err("CDP WebSocket URL path must start with /".to_string());
    }
    let (host, port_str) = host_port
        .rsplit_once(':')
        .ok_or_else(|| "CDP WebSocket URL missing port".to_string())?;
    if host != "127.0.0.1" && host != "localhost" {
        return Err(format!("refusing non-loopback CDP host: {}", host));
    }
    let port: u16 = port_str
        .parse()
        .map_err(|_| format!("invalid CDP port: {}", port_str))?;
    if port == 0 {
        return Err("invalid CDP port: 0".to_string());
    }
    Ok((port, path.to_string()))
}

fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let rel_end = raw[pos..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| "malformed chunked HTTP body".to_string())?;
        let size_line = std::str::from_utf8(&raw[pos..pos + rel_end])
            .map_err(|_| "invalid chunk size utf-8".to_string())?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_line, 16)
            .map_err(|_| format!("invalid chunk size: {}", size_line))?;
        pos += rel_end + 2;
        if size == 0 {
            break;
        }
        if size > 4 * 1024 * 1024 || size > raw.len().saturating_sub(pos) {
            return Err("truncated or oversized chunked HTTP body".to_string());
        }
        out.extend_from_slice(&raw[pos..pos + size]);
        pos += size;
        if raw.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        }
    }
    Ok(out)
}

pub fn http_get_local(port: u16, path: &str) -> Result<String, String> {
    let addr = format!("127.0.0.1:{}", port);
    let mut stream =
        TcpStream::connect(&addr).map_err(|e| format!("CDP connect {}: {}", addr, e))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let req = format!(
        "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        path, port
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("CDP HTTP write: {}", e))?;

    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut header_end: Option<usize> = None;
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;

    loop {
        if header_end.is_none() {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let hdr_text = String::from_utf8_lossy(&buf[..pos]);
                for line in hdr_text.lines() {
                    let lower = line.to_ascii_lowercase();
                    if let Some(val) = lower.strip_prefix("content-length:") {
                        content_length = val.trim().parse::<usize>().ok();
                    } else if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
                        is_chunked = true;
                    }
                }
                header_end = Some(pos);
            }
        }
        if let Some(pos) = header_end {
            let body = &buf[pos + 4..];
            if let Some(cl) = content_length {
                if body.len() >= cl {
                    break;
                }
            } else if is_chunked && body.windows(5).any(|w| w == b"0\r\n\r\n") {
                break;
            }
        }
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) => return Err(format!("CDP HTTP read: {}", e)),
        }
        if buf.len() > 4 * 1024 * 1024 {
            return Err("CDP HTTP response too large".to_string());
        }
    }

    let header_end = header_end.ok_or_else(|| "CDP HTTP response missing headers".to_string())?;
    let headers = String::from_utf8_lossy(&buf[..header_end]);
    let status_line = headers.lines().next().unwrap_or("");
    if !status_line.contains(" 200") {
        return Err(format!("CDP HTTP {}: {}", path, status_line.trim()));
    }
    let body = &buf[header_end + 4..];
    let decoded = if is_chunked {
        decode_chunked_body(body)?
    } else if let Some(cl) = content_length {
        body[..body.len().min(cl)].to_vec()
    } else {
        body.to_vec()
    };
    String::from_utf8(decoded).map_err(|e| format!("CDP HTTP utf-8: {}", e))
}

pub(crate) fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn pseudo_random_bytes(seed_extra: u64) -> [u8; 16] {
    let mut s =
        now_ms() ^ seed_extra ^ (std::process::id() as u64).wrapping_mul(0x9e3779b97f4a7c15);
    let mut out = [0u8; 16];
    for chunk in out.chunks_mut(8) {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        chunk.copy_from_slice(&s.to_le_bytes());
    }
    out
}

pub fn encode_ws_client_frame(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len < 126 {
        frame.push(0x80 | (len as u8));
    } else if len <= u16::MAX as usize {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i % 4]);
    }
    frame
}

pub fn encode_ws_client_text_frame(payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    encode_ws_client_frame(0x1, payload, mask)
}

pub fn read_ws_frame<R: Read>(reader: &mut R) -> Result<(u8, bool, Vec<u8>), String> {
    let mut hdr = [0u8; 2];
    reader
        .read_exact(&mut hdr)
        .map_err(|e| format!("WS header read: {}", e))?;
    let fin = (hdr[0] & 0x80) != 0;
    let opcode = hdr[0] & 0x0f;
    let masked = (hdr[1] & 0x80) != 0;
    let len_code = hdr[1] & 0x7f;

    let payload_len: usize = match len_code {
        0..=125 => len_code as usize,
        126 => {
            let mut ext = [0u8; 2];
            reader
                .read_exact(&mut ext)
                .map_err(|e| format!("WS len16 read: {}", e))?;
            u16::from_be_bytes(ext) as usize
        }
        _ => {
            let mut ext = [0u8; 8];
            reader
                .read_exact(&mut ext)
                .map_err(|e| format!("WS len64 read: {}", e))?;
            let n = u64::from_be_bytes(ext);
            if n > 16 * 1024 * 1024 {
                return Err(format!("WS frame too large: {} bytes", n));
            }
            n as usize
        }
    };

    let mask_key = if masked {
        let mut m = [0u8; 4];
        reader
            .read_exact(&mut m)
            .map_err(|e| format!("WS mask read: {}", e))?;
        Some(m)
    } else {
        None
    };

    let mut payload = vec![0u8; payload_len];
    reader
        .read_exact(&mut payload)
        .map_err(|e| format!("WS payload read: {}", e))?;
    if let Some(m) = mask_key {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    Ok((opcode, fin, payload))
}

fn read_http_upgrade_headers(stream: &mut TcpStream) -> Result<(String, Vec<u8>), String> {
    let mut raw = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let header = String::from_utf8_lossy(&raw[..pos]).to_string();
            let leftover = raw[pos + 4..].to_vec();
            return Ok((header, leftover));
        }
        if raw.len() > 32 * 1024 {
            return Err("WS upgrade headers too large".to_string());
        }
        let n = stream
            .read(&mut tmp)
            .map_err(|e| format!("WS upgrade read: {}", e))?;
        if n == 0 {
            return Err("WS upgrade closed unexpectedly".to_string());
        }
        raw.extend_from_slice(&tmp[..n]);
    }
}

struct ChainReader<'a> {
    prefix: Vec<u8>,
    pos: usize,
    stream: &'a mut TcpStream,
}

impl<'a> Read for ChainReader<'a> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos < self.prefix.len() {
            let avail = &self.prefix[self.pos..];
            let n = avail.len().min(buf.len());
            buf[..n].copy_from_slice(&avail[..n]);
            self.pos += n;
            return Ok(n);
        }
        self.stream.read(buf)
    }
}

pub fn cdp_call(ws_url: &str, method: &str, params: JsonValue) -> Result<JsonValue, String> {
    let (port, path) = validate_loopback_ws_url(ws_url)?;
    let addr = format!("127.0.0.1:{}", port);
    let mut stream = TcpStream::connect(&addr).map_err(|e| format!("CDP WS connect: {}", e))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let key = base64_encode(&pseudo_random_bytes(port as u64));
    let handshake = format!(
        "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\r\n",
        path, port, key
    );
    stream
        .write_all(handshake.as_bytes())
        .map_err(|e| format!("CDP WS handshake write: {}", e))?;

    let (headers, leftover) = read_http_upgrade_headers(&mut stream)?;
    let status = headers.lines().next().unwrap_or("");
    if !status.contains(" 101") {
        return Err(format!("CDP WS upgrade failed: {}", status.trim()));
    }

    let req = obj(vec![
        ("id", JsonValue::Number(1.0)),
        ("method", JsonValue::String(method.to_string())),
        ("params", params),
    ])
    .to_json_string();
    let rnd = pseudo_random_bytes(1);
    let frame = encode_ws_client_text_frame(req.as_bytes(), [rnd[0], rnd[1], rnd[2], rnd[3]]);
    stream
        .write_all(&frame)
        .map_err(|e| format!("CDP WS send: {}", e))?;

    let mut pong_queue: Vec<Vec<u8>> = Vec::new();
    let mut reader = ChainReader {
        prefix: leftover,
        pos: 0,
        stream: &mut stream,
    };
    let mut frag = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);

    while Instant::now() < deadline {
        let (opcode, fin, payload) = read_ws_frame(&mut reader)?;
        match opcode {
            0x8 => return Err("CDP WS closed by browser".to_string()),
            0x9 => {
                pong_queue.push(payload);
                // Flush pong safely after releasing borrow isn't possible inside ChainReader scope;
                // ignore unless needed. Most local CDP servers don't send ping during short calls.
            }
            0x1 => {
                frag.clear();
                frag.extend_from_slice(&payload);
            }
            0x0 => {
                if frag.len().saturating_add(payload.len()) > 16 * 1024 * 1024 {
                    return Err("CDP WS fragmented message too large".to_string());
                }
                frag.extend_from_slice(&payload);
            }
            _ => continue,
        }
        if (opcode == 0x1 || opcode == 0x0) && fin {
            let text = String::from_utf8_lossy(&frag).to_string();
            frag.clear();
            if let Ok(val) = parse_json(&text) {
                let id = val.get("id").and_then(|v| v.as_u64());
                if id == Some(1) {
                    if let Some(err) = val.get("error") {
                        return Err(format!("CDP {} error: {}", method, err.to_json_string()));
                    }
                    return Ok(val.get("result").cloned().unwrap_or_else(|| obj(vec![])));
                }
            }
        }
    }
    let _ = pong_queue;
    Err(format!("CDP {} timed out waiting for response", method))
}

fn is_google_cookie_domain(domain: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    d == "google.com" || d.ends_with(".google.com")
}

pub fn extract_google_cookies_from_cdp_result(result: &JsonValue) -> (String, bool) {
    let mut chosen: HashMap<String, (u8, String)> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    if let Some(arr) = result.get("cookies").and_then(|v| v.as_array()) {
        for item in arr {
            let domain = item.get("domain").and_then(|v| v.as_str()).unwrap_or("");
            if !is_google_cookie_domain(domain) {
                continue;
            }
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let value = item
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if name.is_empty() || value.is_empty() {
                continue;
            }
            let d = domain.trim().to_ascii_lowercase();
            let prio = if d == "gemini.google.com" || d == ".gemini.google.com" {
                3
            } else if d == ".google.com" || d == "google.com" {
                2
            } else {
                1
            };
            match chosen.get(name) {
                Some((existing_prio, _)) if *existing_prio > prio => {}
                Some(_) => {
                    chosen.insert(name.to_string(), (prio, value.to_string()));
                }
                None => {
                    order.push(name.to_string());
                    chosen.insert(name.to_string(), (prio, value.to_string()));
                }
            }
        }
    }
    let has_session = chosen
        .get("__Secure-1PSID")
        .map(|(_, v)| v.len() > 20)
        .unwrap_or(false);
    let pairs: Vec<String> = order
        .into_iter()
        .filter_map(|k| chosen.get(&k).map(|(_, v)| format!("{}={}", k, v)))
        .collect();
    (pairs.join("; "), has_session)
}

pub fn fetch_google_cookies_via_cdp(port: u16) -> Result<(String, bool), String> {
    if let Ok(ver_json) = http_get_local(port, "/json/version") {
        if let Ok(val) = parse_json(&ver_json) {
            if let Some(ws_url) = val.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                if validate_loopback_ws_url(ws_url)
                    .map(|(p, _)| p == port)
                    .unwrap_or(false)
                {
                    if let Ok(res) = cdp_call(ws_url, "Storage.getCookies", obj(vec![])) {
                        return Ok(extract_google_cookies_from_cdp_result(&res));
                    }
                }
            }
        }
    }

    let list_json = http_get_local(port, "/json")?;
    let val = parse_json(&list_json)?;
    if let Some(arr) = val.as_array() {
        for target in arr {
            let ttype = target.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if ttype != "page" {
                continue;
            }
            if let Some(ws_url) = target.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                let (ws_port, _) = validate_loopback_ws_url(ws_url)?;
                if ws_port != port {
                    return Err(format!(
                        "refusing CDP WS port mismatch: {} != {}",
                        ws_port, port
                    ));
                }
                let res = cdp_call(ws_url, "Network.getAllCookies", obj(vec![]))?;
                return Ok(extract_google_cookies_from_cdp_result(&res));
            }
        }
    }
    Err("no CDP target with WebSocket URL found".to_string())
}

fn remove_stale_devtools_port_file(profile_dir: &Path) {
    let p = profile_dir.join("DevToolsActivePort");
    if fs::symlink_metadata(&p).is_ok() {
        let _ = fs::remove_file(&p);
    }
}

pub fn read_devtools_active_port(profile_dir: &Path) -> Option<(u16, String)> {
    const MAX_DEVTOOLS_FILE: u64 = 4096;
    let p = profile_dir.join("DevToolsActivePort");
    let meta = fs::symlink_metadata(&p).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    if meta.len() == 0 || meta.len() > MAX_DEVTOOLS_FILE {
        return None;
    }
    let f = fs::File::open(&p).ok()?;
    let mut raw = String::new();
    std::io::Read::take(f, MAX_DEVTOOLS_FILE + 1)
        .read_to_string(&mut raw)
        .ok()?;
    if raw.len() as u64 > MAX_DEVTOOLS_FILE {
        return None;
    }
    let mut lines = raw.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    if port == 0 {
        return None;
    }
    let ws_path = lines.next()?.trim();
    if !ws_path.starts_with("/devtools/browser/") {
        return None;
    }
    let ws_url = format!("ws://127.0.0.1:{}{}", port, ws_path);
    let (validated_port, _) = validate_loopback_ws_url(&ws_url).ok()?;
    if validated_port != port {
        return None;
    }
    Some((port, ws_url))
}

pub fn is_gemini_app_loaded_via_ws(ws_url: &str) -> Result<bool, String> {
    let res = cdp_call(ws_url, "Target.getTargets", obj(vec![]))?;
    if let Some(arr) = res.get("targetInfos").and_then(|v| v.as_array()) {
        for target in arr {
            let ttype = target.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let url = target.get("url").and_then(|v| v.as_str()).unwrap_or("");
            if ttype == "page"
                && url.starts_with("https://gemini.google.com/")
                && !url.contains("ServiceLogin")
                && !url.contains("accounts.google.com")
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub fn fetch_google_cookies_via_ws(ws_url: &str) -> Result<(String, bool), String> {
    let res = cdp_call(ws_url, "Storage.getCookies", obj(vec![]))?;
    Ok(extract_google_cookies_from_cdp_result(&res))
}

pub fn is_gemini_app_loaded(port: u16) -> bool {
    let list_json = match http_get_local(port, "/json") {
        Ok(s) => s,
        Err(_) => return false,
    };
    let val = match parse_json(&list_json) {
        Ok(v) => v,
        Err(_) => return false,
    };
    if let Some(arr) = val.as_array() {
        for target in arr {
            let ttype = target.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let url = target.get("url").and_then(|v| v.as_str()).unwrap_or("");
            if ttype == "page"
                && url.starts_with("https://gemini.google.com/")
                && !url.contains("ServiceLogin")
                && !url.contains("accounts.google.com")
            {
                return true;
            }
        }
    }
    false
}

fn is_windows_reserved_name(slug: &str) -> bool {
    let stem = slug.split('.').next().unwrap_or(slug);
    matches!(
        stem,
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

pub fn profile_dir_for_email(base: &Path, email_or_id: &str) -> PathBuf {
    let raw = email_or_id.trim().to_ascii_lowercase();
    let is_clean_simple = !raw.is_empty()
        && raw.len() <= 64
        && !raw.starts_with('.')
        && !raw.ends_with('.')
        && !raw.contains("..")
        && raw.chars().all(|ch| {
            ch.is_ascii_alphanumeric() || ch == '@' || ch == '.' || ch == '_' || ch == '-'
        });
    if is_clean_simple && !is_windows_reserved_name(&raw) {
        return base.join("profiles").join(raw);
    }

    let mut slug = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '@' || ch == '.' || ch == '_' || ch == '-' {
            slug.push(ch);
        } else {
            slug.push('_');
        }
    }
    let slug = slug.trim_matches('.');
    let mut sanitized = slug.to_string();
    while sanitized.contains("..") {
        sanitized = sanitized.replace("..", "_");
    }
    let final_slug = if sanitized.is_empty() {
        "default".to_string()
    } else {
        let prefix: String = sanitized.chars().take(48).collect();
        let prefix = prefix.trim_matches('.');
        let hash = crate::storage::fnv1a_hex(&raw);
        let base_part = if prefix.is_empty() || is_windows_reserved_name(prefix) {
            "acc"
        } else {
            prefix
        };
        format!("{}-{}", base_part, &hash[..8])
    };
    base.join("profiles").join(final_slug)
}

fn persist_profile_dir(base: &Path, staging_dir: &Path, email_or_id: &str) {
    let target = profile_dir_for_email(base, email_or_id);
    if target == staging_dir || !staging_dir.exists() {
        return;
    }
    if let Some(parent) = target.parent() {
        if ensure_dir_0700(parent).is_err() {
            return;
        }
    }
    if target.exists() {
        let _ = fs::remove_dir_all(&target);
    }
    let _ = fs::rename(staging_dir, &target);
}

struct BrowserGuard {
    child: Option<Child>,
    profile_dir: PathBuf,
    cdp_ws_url: Option<String>,
    remove_profile: bool,
}

impl Drop for BrowserGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            if child.try_wait().ok().flatten().is_none() {
                if let Some(ws_url) = self.cdp_ws_url.as_deref() {
                    let _ = cdp_call(ws_url, "Browser.close", obj(vec![]));
                }
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(2) {
                    if child.try_wait().ok().flatten().is_some() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                if child.try_wait().ok().flatten().is_none() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        if self.remove_profile {
            let _ = fs::remove_dir_all(&self.profile_dir);
        }
    }
}

fn finalize_login(
    base: &Path,
    cookie: String,
    email_override: Option<&str>,
    method: &str,
) -> Result<LoginOutcome, String> {
    let (meta, models) = sync_models(&cookie).map_err(|e| e.to_string())?;
    let email = email_override
        .map(|s| {
            s.replace("---", "-")
                .chars()
                .filter(|c| !c.is_control() && !matches!(c, ':' | '"' | '\'' | '`'))
                .take(128)
                .collect::<String>()
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| meta.email.trim().to_ascii_lowercase());
    let id = if !email.is_empty() {
        account_id_from_email(&email)
    } else {
        account_id_from_email(&cookie)
    };
    let models_count = models.len();
    let agent_supported = meta.agent_supported;
    let acc = Account {
        id: id.clone(),
        email: email.clone(),
        cookie,
        available_models: models,
        active_mode_id: String::new(),
        cooldown_until_ms: 0,
        requests_today: 0,
        chars_sent_today: 0,
        chars_recv_today: 0,
        day_key: current_day_key(),
        last_cookie_refresh_ms: now_ms(),
        agent_supported,
        graphql_xsrf: String::new(),
        locale: meta.locale,
    };
    save_account(base, &acc)?;
    let mut cfg = load_config(base);
    cfg.active_account_id = id.clone();
    save_config(base, &cfg)?;
    let skills_synced = sync_dynamic_model_skills(base, None).unwrap_or(0);
    Ok(LoginOutcome {
        email: if email.is_empty() { id.clone() } else { email },
        account_id: id,
        models_count,
        skills_synced,
        method: method.to_string(),
        agent_supported,
    })
}

pub fn import_cookies_and_sync(
    base: &Path,
    cookies_path: &str,
    email_override: Option<&str>,
) -> Result<LoginOutcome, String> {
    const MAX_COOKIES_BYTES: u64 = 2 * 1024 * 1024;
    let meta = fs::symlink_metadata(cookies_path)
        .map_err(|e| format!("failed to read {}: {}", cookies_path, e))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!(
            "refusing non-regular cookies file: {}",
            cookies_path
        ));
    }
    if meta.len() > MAX_COOKIES_BYTES {
        return Err(format!(
            "cookies file exceeds {} bytes limit",
            MAX_COOKIES_BYTES
        ));
    }
    let mut raw = String::new();
    let f = fs::File::open(cookies_path)
        .map_err(|e| format!("failed to open {}: {}", cookies_path, e))?;
    std::io::Read::take(f, MAX_COOKIES_BYTES + 1)
        .read_to_string(&mut raw)
        .map_err(|e| format!("failed to read {}: {}", cookies_path, e))?;
    if raw.len() as u64 > MAX_COOKIES_BYTES {
        return Err(format!(
            "cookies file exceeds {} bytes limit",
            MAX_COOKIES_BYTES
        ));
    }
    let cookie = parse_netscape_cookies_txt(&raw)?;
    finalize_login(base, cookie, email_override, "cookies_txt")
}

pub fn desktop_browser_login(base: &Path, timeout_secs: u64) -> Result<LoginOutcome, String> {
    if is_android_without_display() {
        return Err(
            "Desktop browser login is not available on headless Android. Sign in via Settings > Application ZR > Gemini Web (ZRagy), or pass cookies_path.".to_string(),
        );
    }
    let browser = find_chromium_browser().ok_or_else(|| {
        "No Chromium-based browser (Chrome, Chromium, Edge, Brave) found. Install one or set ZRAGY_BROWSER, or use cookies.txt fallback.".to_string()
    })?;

    let profiles_root = base.join("profiles");
    ensure_dir_0700(&profiles_root)?;
    let profile_dir = profiles_root.join(format!(".login-{}-{}", now_ms(), std::process::id()));
    ensure_dir_0700(&profile_dir)?;
    remove_stale_devtools_port_file(&profile_dir);

    let child = Command::new(&browser)
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--remote-debugging-address=127.0.0.1")
        .arg("--remote-debugging-port=0")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-default-apps")
        .arg("--new-window")
        .arg("https://gemini.google.com/app")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to launch {}: {}", browser.display(), e))?;

    let mut guard = BrowserGuard {
        child: Some(child),
        profile_dir: profile_dir.clone(),
        cdp_ws_url: None,
        remove_profile: true,
    };

    let wait_secs = timeout_secs.clamp(15, 600);
    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    let mut active_cdp: Option<(u16, String)> = None;

    while Instant::now() < deadline {
        if let Some(c) = guard.child.as_mut() {
            if let Ok(Some(status)) = c.try_wait() {
                return Err(format!(
                    "browser window closed before Gemini Web login completed ({})",
                    status
                ));
            }
        }
        if active_cdp.is_none() {
            if let Some((p, ws)) = read_devtools_active_port(&guard.profile_dir) {
                guard.cdp_ws_url = Some(ws.clone());
                active_cdp = Some((p, ws));
            } else {
                thread::sleep(Duration::from_millis(250));
                continue;
            }
        }
        let (port, ref ws_url) = active_cdp.as_ref().expect("active_cdp checked above");
        let loaded =
            is_gemini_app_loaded_via_ws(ws_url).unwrap_or_else(|_| is_gemini_app_loaded(*port));
        if loaded {
            let first = fetch_google_cookies_via_ws(ws_url)
                .or_else(|_| fetch_google_cookies_via_cdp(*port));
            if let Ok((_cookie, true)) = first {
                thread::sleep(Duration::from_secs(1));
                let second = fetch_google_cookies_via_ws(ws_url)
                    .or_else(|_| fetch_google_cookies_via_cdp(*port));
                if let Ok((cookie, true)) = second {
                    guard.remove_profile = false;
                    drop(guard);
                    match finalize_login(base, cookie, None, "desktop_cdp") {
                        Ok(outcome) => {
                            persist_profile_dir(base, &profile_dir, &outcome.email);
                            return Ok(outcome);
                        }
                        Err(e) => {
                            let _ = fs::remove_dir_all(&profile_dir);
                            return Err(e);
                        }
                    }
                }
            }
        }
        thread::sleep(Duration::from_secs(1));
    }

    Err(format!(
        "timed out after {}s waiting for Gemini Web login",
        wait_secs
    ))
}

pub fn refresh_cookies_headless(
    base: &Path,
    email_or_id: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    if is_android_without_display() {
        return Err("headless desktop cookie refresh is not available on Android".to_string());
    }
    let profile_dir = profile_dir_for_email(base, email_or_id);
    if !profile_dir.is_dir() {
        return Err(format!(
            "no persistent browser profile found for {}",
            email_or_id
        ));
    }
    let browser = find_chromium_browser()
        .ok_or_else(|| "No Chromium-based browser found for headless cookie refresh".to_string())?;

    remove_stale_devtools_port_file(&profile_dir);

    let child = Command::new(&browser)
        .arg("--headless=new")
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--remote-debugging-address=127.0.0.1")
        .arg("--remote-debugging-port=0")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-default-apps")
        .arg("--disable-gpu")
        .arg("https://gemini.google.com/app")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to launch headless {}: {}", browser.display(), e))?;

    let mut guard = BrowserGuard {
        child: Some(child),
        profile_dir,
        cdp_ws_url: None,
        remove_profile: false,
    };

    let wait_secs = timeout_secs.clamp(10, 60);
    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    let mut active_cdp: Option<(u16, String)> = None;

    while Instant::now() < deadline {
        if let Some(c) = guard.child.as_mut() {
            if let Ok(Some(status)) = c.try_wait() {
                return Err(format!(
                    "headless browser exited before cookies could be refreshed ({})",
                    status
                ));
            }
        }
        if active_cdp.is_none() {
            if let Some((p, ws)) = read_devtools_active_port(&guard.profile_dir) {
                guard.cdp_ws_url = Some(ws.clone());
                active_cdp = Some((p, ws));
            } else {
                thread::sleep(Duration::from_millis(250));
                continue;
            }
        }
        let (port, ref ws_url) = active_cdp.as_ref().expect("active_cdp checked above");
        let loaded =
            is_gemini_app_loaded_via_ws(ws_url).unwrap_or_else(|_| is_gemini_app_loaded(*port));
        if loaded {
            let fetched = fetch_google_cookies_via_ws(ws_url)
                .or_else(|_| fetch_google_cookies_via_cdp(*port));
            if let Ok((cookie, true)) = fetched {
                drop(guard);
                return Ok(cookie);
            }
        }
        thread::sleep(Duration::from_millis(500));
    }

    Err(format!(
        "timed out after {}s refreshing cookies headlessly",
        wait_secs
    ))
}
