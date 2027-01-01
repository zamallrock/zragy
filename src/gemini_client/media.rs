// Media upload, image download, and Google Veo video generation helpers.

use super::{
    build_stream_inner_payload, clean_reply_text, curl_escape_cfg, curl_request,
    fetch_session_meta, url_encode, ClientError, UploadedFile, VideoGenerationResult,
    FEATURE_MODE_VEO,
};
use crate::json::{parse_json, JsonValue};
use crate::storage::{ensure_dir_0700, now_ms, preview_cache_dir, prune_preview_cache, zragy_home};
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "xls" => "application/vnd.ms-excel",
        "ppt" => "application/vnd.ms-powerpoint",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "docm" => "application/vnd.ms-word.document.macroEnabled.12",
        "xlsm" => "application/vnd.ms-excel.sheet.macroEnabled.12",
        "xlsb" => "application/vnd.ms-excel.sheet.binary.macroEnabled.12",
        "pptm" => "application/vnd.ms-powerpoint.presentation.macroEnabled.12",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "rtf" => "application/rtf",
        "txt" | "log" | "toml" | "kt" | "tsv" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "yaml" | "yml" => "text/yaml",
        "sh" => "text/x-shellscript",
        "py" => "text/x-python",
        "rs" => "text/rust",
        "go" => "text/x-go",
        "java" => "text/x-java",
        "c" | "h" => "text/x-c",
        "cpp" | "cc" | "hpp" => "text/x-c++",
        "sql" => "text/x-sql",
        "css" => "text/css",
        "js" | "mjs" | "cjs" => "text/javascript",
        "ts" | "tsx" => "text/typescript",
        "html" | "htm" => "text/html",
        "xml" => "application/xml",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "opus" => "audio/opus",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        _ => "application/octet-stream",
    }
}

pub fn is_video_ext(path: &str) -> bool {
    matches!(
        Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v")
    )
}

struct TempFileGuard(Option<PathBuf>);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

fn compress_video_for_upload(src: &Path, orig_len: u64) -> Option<PathBuf> {
    let tmp_dir = zragy_home().join("cache").join("tmp");
    ensure_dir_0700(&tmp_dir).ok()?;
    let out = tmp_dir.join(format!("zragy-vid-{}-{}.mp4", std::process::id(), now_ms()));
    let safe_src = if src.is_relative() {
        PathBuf::from(".").join(src)
    } else {
        src.to_path_buf()
    };
    let run_with_timeout = |cmd: &mut Command, timeout: std::time::Duration| -> bool {
        let Ok(mut child) = cmd.spawn() else {
            return false;
        };
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return false;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    };
    let run_pass = |fps_args: &[&str], vf: &str| -> bool {
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-nostdin")
            .arg("-y")
            .arg("-v")
            .arg("error")
            .arg("-skip_frame")
            .arg("nokey")
            .arg("-i")
            .arg(&safe_src)
            .arg("-vf")
            .arg(vf);
        for a in fps_args {
            cmd.arg(a);
        }
        cmd.arg("-c:v")
            .arg("libx264")
            .arg("-crf")
            .arg("32")
            .arg("-preset")
            .arg("ultrafast")
            .arg("-c:a")
            .arg("aac")
            .arg("-ac")
            .arg("1")
            .arg("-b:a")
            .arg("48k")
            .arg("-movflags")
            .arg("+faststart")
            .arg(&out)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        run_with_timeout(&mut cmd, std::time::Duration::from_secs(60))
    };

    let ok = run_pass(&["-fps_mode", "vfr"], "scale='min(360,iw)':-2")
        || run_pass(&[], "scale='min(360,iw)':-2,fps=1");
    if ok {
        if let Ok(m) = fs::metadata(&out) {
            if m.len() > 0 && m.len() < orig_len {
                set_file_mode_0600(&out);
                return Some(out);
            }
        }
    }
    let _ = fs::remove_file(&out);
    None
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

fn has_forbidden_path_chars(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s.contains('\0') || s.contains('\r') || s.contains('\n') {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if path
            .as_os_str()
            .as_bytes()
            .iter()
            .any(|&b| matches!(b, 0 | b'\r' | b'\n'))
        {
            return true;
        }
    }
    false
}

fn check_sensitive_path_str(raw: &str) -> Option<&'static str> {
    if raw.contains('\0') || raw.contains('\r') || raw.contains('\n') {
        return Some("control character in path");
    }
    let norm = raw.replace('\\', "/").to_ascii_lowercase();
    let padded = if norm.starts_with('/') {
        norm.clone()
    } else {
        format!("/{}", norm)
    };
    const BLOCKED_DIRS: &[&str] = &[
        "/.config/zragy/",
        "/.config/gh/",
        "/.config/gcloud/",
        "/.gemini/",
        "/.keys/",
        "/.ssh/",
        "/.gnupg/",
        "/.aws/",
        "/.azure/",
        "/gcloud/",
        "/.kube/",
        "/.password-store/",
        "/.terraform.d/",
    ];
    let is_antigravity_user_upload = padded.contains("/.gemini/")
        && padded.contains("/.user_uploaded/")
        && !padded.contains("/../")
        && !padded.ends_with("/..")
        && !padded.contains("/.system_generated/");
    for d in BLOCKED_DIRS {
        if *d == "/.gemini/" && is_antigravity_user_upload {
            continue;
        }
        if padded.contains(d) {
            return Some("credential directory");
        }
    }
    if padded.ends_with("/local state")
        || padded.ends_with("/.docker/config.json")
        || padded.ends_with("/.cargo/credentials")
        || padded.ends_with("/.cargo/credentials.toml")
        || padded.ends_with("/etc/shadow")
        || padded.ends_with("/etc/gshadow")
        || padded.ends_with("/etc/master.passwd")
    {
        return Some("config secret file");
    }
    let base = padded.rsplit('/').next().unwrap_or("");
    if base.is_empty() {
        return None;
    }
    const BLOCKED_NAMES: &[&str] = &[
        ".netrc",
        "_netrc",
        ".curlrc",
        "_curlrc",
        ".pgpass",
        ".htpasswd",
        ".vault-token",
        ".git-credentials",
        ".npmrc",
        ".pypirc",
        ".bash_history",
        ".zsh_history",
        ".sh_history",
        ".python_history",
        ".node_repl_history",
        "consolehost_history.txt",
        "hosts.yml",
        "cookies",
        "cookies-journal",
        "cookies.txt",
        "cookies.json",
        "cookies.sqlite",
        "cookies.sqlite-wal",
        "cookies.sqlite-shm",
        "cookies.binarycookies",
        "key3.db",
        "key4.db",
        "cert9.db",
        "logins.json",
        "login data",
        "web data",
        "login.keychain",
        "login.keychain-db",
        "keychain.db",
        "ntuser.dat",
        ".local-secrets",
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ecdsa_sk",
        "id_ed25519",
        "id_ed25519_sk",
        "credentials",
        "credentials.json",
        "secrets.json",
        "secrets.yml",
        "secrets.yaml",
        "service-account.json",
        "token.json",
        "terraform.tfstate",
        "terraform.tfstate.backup",
    ];
    if BLOCKED_NAMES.contains(&base) {
        return Some("credential file");
    }
    if base.contains("cookies")
        && (base.ends_with(".txt") || base.ends_with(".json") || base.ends_with(".sqlite"))
    {
        return Some("browser cookie store");
    }
    if base.ends_with(".tfstate") || base.ends_with(".tfstate.backup") {
        return Some("infrastructure state file");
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
        ".p8",
        ".pem",
        ".key",
        ".ppk",
        ".keychain",
        ".keychain-db",
        ".kdb",
        ".1pif",
        ".age",
        ".ovpn",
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

fn normalize_path_for_prefix(p: &Path) -> String {
    let mut s = p.to_string_lossy().replace('\\', "/");
    if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_string();
    } else if let Some(rest) = s.strip_prefix("//./") {
        s = rest.to_string();
    }
    while s.ends_with('/') && s.len() > 1 {
        s.pop();
    }
    s.to_ascii_lowercase()
}

fn is_within_dir(candidate: &Path, root: &Path) -> bool {
    let c_norm = normalize_path_for_prefix(candidate);
    let r_norm = normalize_path_for_prefix(root);
    if !r_norm.is_empty() && (c_norm == r_norm || c_norm.starts_with(&format!("{}/", r_norm))) {
        return true;
    }
    if let (Ok(c), Ok(r)) = (fs::canonicalize(candidate), fs::canonicalize(root)) {
        let cc = normalize_path_for_prefix(&c);
        let rr = normalize_path_for_prefix(&r);
        if !rr.is_empty() && (cc == rr || cc.starts_with(&format!("{}/", rr))) {
            return true;
        }
    }
    false
}

pub fn is_sensitive_upload_path(path: &Path) -> Option<&'static str> {
    if has_forbidden_path_chars(path) {
        return Some("control character in path");
    }
    if let Some(reason) = check_sensitive_path_str(&path.to_string_lossy()) {
        return Some(reason);
    }
    let home_dir = zragy_home();
    if is_within_dir(path, &home_dir) {
        return Some("credential directory");
    }
    if let Ok(canon) = fs::canonicalize(path) {
        if has_forbidden_path_chars(&canon) {
            return Some("control character in path");
        }
        if let Some(reason) = check_sensitive_path_str(&canon.to_string_lossy()) {
            return Some(reason);
        }
        if is_within_dir(&canon, &home_dir) {
            return Some("credential directory");
        }
    }
    None
}

pub fn is_allowed_google_media_url(url: &str) -> bool {
    if url.is_empty() || !url.starts_with("https://") {
        return false;
    }
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '@' || c == '\\')
    {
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
    if has_forbidden_path_chars(p) {
        return Err(ClientError::Network(
            "upload blocked for security: invalid control character in path".to_string(),
        ));
    }
    if let Some(reason) = is_sensitive_upload_path(p) {
        return Err(ClientError::Network(format!(
            "upload blocked for security: sensitive file ({})",
            reason
        )));
    }
    let canon_p = fs::canonicalize(p)
        .map_err(|e| ClientError::Network(format!("cannot read file {:?}: {}", p, e)))?;
    if let Some(reason) = is_sensitive_upload_path(&canon_p) {
        return Err(ClientError::Network(format!(
            "upload blocked for security: sensitive file ({})",
            reason
        )));
    }
    let meta = fs::symlink_metadata(&canon_p)
        .map_err(|e| ClientError::Network(format!("cannot read file {:?}: {}", p, e)))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(ClientError::Network(format!("not a regular file: {:?}", p)));
    }
    let len = meta.len();
    if len == 0 {
        return Err(ClientError::Network(format!("file is empty: {:?}", p)));
    }
    let is_video = is_video_ext(file_path);
    let _temp_guard = if is_video && len > 2 * 1024 * 1024 && len <= 200 * 1024 * 1024 {
        TempFileGuard(compress_video_for_upload(&canon_p, len))
    } else {
        TempFileGuard(None)
    };
    let (upload_path_buf, upload_len, mime, filename) = if let Some(ref comp) = _temp_guard.0 {
        let comp_len = fs::metadata(comp).map(|m| m.len()).unwrap_or(len);
        let stem = p.file_stem().and_then(|n| n.to_str()).unwrap_or("video");
        (comp.clone(), comp_len, "video/mp4", format!("{}.mp4", stem))
    } else {
        let fname = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_string();
        (canon_p, len, guess_mime_type(file_path), fname)
    };
    if upload_len > 25 * 1024 * 1024 {
        let hint = if is_video {
            " (install ffmpeg to auto-compress large videos)"
        } else {
            ""
        };
        return Err(ClientError::Network(format!(
            "file exceeds 25 MB limit{}: {:?}",
            hint, p
        )));
    }
    let upload_path_str = upload_path_buf.to_string_lossy().to_string();
    if has_forbidden_path_chars(Path::new(&upload_path_str)) {
        return Err(ClientError::Network(
            "upload blocked for security: invalid control character in path".to_string(),
        ));
    }

    let mut cfg = String::new();
    cfg.push_str("url = \"https://push.clients6.google.com/upload/\"\n");
    cfg.push_str("request = \"POST\"\n");
    cfg.push_str("silent\n");
    cfg.push_str("show-error\n");
    cfg.push_str("compressed\n");
    cfg.push_str("proto = \"=https\"\n");
    cfg.push_str("proto-redir = \"=https\"\n");
    cfg.push_str("max-time = 90\n");
    cfg.push_str("header = \"Expect:\"\n");
    cfg.push_str("write-out = \"\\n__ZRAGY_HTTP__:%{http_code}\"\n");
    cfg.push_str("user-agent = \"Mozilla/5.0 (Linux; Android 14; Mobile) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36\"\n");
    if !cookie.trim().is_empty() {
        cfg.push_str(&format!(
            "header = \"Cookie: {}\"\n",
            curl_escape_cfg(cookie)
        ));
    }
    cfg.push_str("header = \"Push-ID: feeds/mcudyrk2a4khkz\"\n");
    cfg.push_str("header = \"X-Goog-Upload-Command: upload, finalize\"\n");
    cfg.push_str("header = \"X-Goog-Upload-Protocol: raw\"\n");
    cfg.push_str(&format!(
        "header = \"X-Goog-Upload-Header-Content-Length: {}\"\n",
        upload_len
    ));
    cfg.push_str(&format!(
        "header = \"X-Goog-Upload-Header-Content-Type: {}\"\n",
        mime
    ));
    cfg.push_str("header = \"Origin: https://gemini.google.com\"\n");
    cfg.push_str("header = \"Referer: https://gemini.google.com/\"\n");
    cfg.push_str(&format!(
        "data-binary = \"@{}\"\n",
        curl_escape_cfg(&upload_path_str)
    ));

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
        (
            full[..idx].trim().to_string(),
            code_str.parse::<u16>().unwrap_or(0),
        )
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
            "upload unexpected HTTP {}",
            code
        )));
    }
    Ok(UploadedFile {
        upload_path: body,
        filename,
    })
}

fn set_file_mode_0600(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn resolve_redirect_url(current: &str, location: &str) -> Option<String> {
    let loc = location.trim();
    if loc.is_empty() {
        return None;
    }
    if loc.starts_with("https://") {
        return Some(loc.to_string());
    }
    if loc.starts_with('/') {
        let rest = current.strip_prefix("https://")?;
        let origin_end = rest.find(&['/', '?', '#'][..]).unwrap_or(rest.len());
        let origin = &rest[..origin_end];
        return Some(format!("https://{}{}", origin, loc));
    }
    None
}

fn download_google_media_to_tmp(
    min_cookie: &str,
    initial_url: &str,
    tmp_path: &Path,
    max_time_secs: u64,
    max_filesize_bytes: u64,
    label: &str,
) -> Result<u16, ClientError> {
    let mut current_url = initial_url.to_string();
    let tmp_str = tmp_path.to_string_lossy().to_string();
    for hop in 0..=5 {
        if !is_allowed_google_media_url(&current_url) {
            let _ = fs::remove_file(tmp_path);
            let msg = if hop == 0 {
                format!(
                    "{} download blocked for security: disallowed URL host",
                    label
                )
            } else {
                format!(
                    "{} redirect blocked for security: disallowed URL host",
                    label
                )
            };
            return Err(ClientError::Network(msg));
        }

        // Pre-create tmp file with 0600 before curl writes so bytes are never world-readable.
        let _ = fs::remove_file(tmp_path);
        {
            let mut oo = fs::OpenOptions::new();
            oo.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                oo.mode(0o600);
            }
            if let Err(e) = oo.open(tmp_path) {
                return Err(ClientError::Network(format!(
                    "create tmp {} file failed: {}",
                    label, e
                )));
            }
        }

        let mut cfg = String::new();
        cfg.push_str(&format!("url = \"{}\"\n", curl_escape_cfg(&current_url)));
        cfg.push_str("silent\n");
        cfg.push_str("show-error\n");
        cfg.push_str("proto = \"=https\"\n");
        cfg.push_str(&format!("max-time = {}\n", max_time_secs));
        cfg.push_str(&format!("max-filesize = {}\n", max_filesize_bytes));
        cfg.push_str(&format!("output = \"{}\"\n", curl_escape_cfg(&tmp_str)));
        cfg.push_str("write-out = \"%{http_code}|%{redirect_url}\"\n");
        cfg.push_str("user-agent = \"Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36\"\n");
        cfg.push_str(&format!(
            "header = \"Cookie: {}\"\n",
            curl_escape_cfg(min_cookie)
        ));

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
        let mut child = cmd.spawn().map_err(|e| {
            ClientError::Network(format!("spawn curl {} download failed: {}", label, e))
        })?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(cfg.as_bytes());
        }
        let out = child.wait_with_output().map_err(|e| {
            let _ = fs::remove_file(tmp_path);
            ClientError::Network(format!("wait curl {} download failed: {}", label, e))
        })?;
        set_file_mode_0600(tmp_path);
        if !out.status.success() {
            let _ = fs::remove_file(tmp_path);
            return Err(ClientError::Network(format!(
                "{} HTTP download failed",
                label
            )));
        }
        let meta = String::from_utf8_lossy(&out.stdout).to_string();
        let (code_str, redir_str) = meta.trim().split_once('|').unwrap_or((meta.trim(), ""));
        let code = code_str.trim().parse::<u16>().unwrap_or(0);
        if matches!(code, 301 | 302 | 303 | 307 | 308) {
            let _ = fs::remove_file(tmp_path);
            let next_url = resolve_redirect_url(&current_url, redir_str).ok_or_else(|| {
                ClientError::Network(format!(
                    "{} redirect blocked for security: invalid redirect URL",
                    label
                ))
            })?;
            current_url = next_url;
            continue;
        }
        return Ok(code);
    }
    let _ = fs::remove_file(tmp_path);
    Err(ClientError::Network(format!(
        "{} download too many redirects",
        label
    )))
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
    ensure_dir_0700(out_dir).map_err(ClientError::Network)?;

    let candidates = [format!("{}=s2048", image_url), image_url.to_string()];
    let mut last_err = String::from("image download failed");
    let ts = now_ms();

    for (attempt, target_url) in candidates.iter().enumerate() {
        let tmp_path = out_dir.join(format!(".zragy-tmp-{}-{}-{}.bin", ts, index, attempt));
        let code = match download_google_media_to_tmp(
            &min_cookie,
            target_url,
            &tmp_path,
            30,
            25 * 1024 * 1024,
            "image",
        ) {
            Ok(c) => c,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        if code == 200 {
            let mut hdr = [0u8; 16];
            let read_len = fs::File::open(&tmp_path)
                .and_then(|mut f| std::io::Read::read(&mut f, &mut hdr))
                .unwrap_or(0);
            let file_len = fs::metadata(&tmp_path).map(|m| m.len()).unwrap_or(0);
            if read_len > 0 {
                if let Some(ext) = detect_image_ext(&hdr[..read_len]) {
                    let final_path = out_dir.join(format!("zragy-img-{}-{}.{}", ts, index, ext));
                    if fs::rename(&tmp_path, &final_path).is_ok() {
                        set_file_mode_0600(&final_path);
                        return Ok(final_path);
                    }
                    // Fallback copy if cross-device rename fails (avoid full RAM read).
                    if fs::copy(&tmp_path, &final_path).is_ok() {
                        set_file_mode_0600(&final_path);
                        let _ = fs::remove_file(&tmp_path);
                        return Ok(final_path);
                    }
                } else {
                    last_err = format!(
                        "downloaded content is not a valid image ({} bytes)",
                        file_len
                    );
                }
            }
        } else {
            last_err = format!("image HTTP {}", code);
        }
        let _ = fs::remove_file(&tmp_path);
    }

    Err(ClientError::Network(last_err))
}

fn collect_veo_video_candidates(val: &JsonValue, contrib: &mut Vec<String>, lh3: &mut Vec<String>) {
    match val {
        JsonValue::String(s) => {
            if s.starts_with("https://contribution.usercontent.google.com/download")
                && !contrib.iter().any(|u| u == s)
            {
                contrib.push(s.clone());
            } else if (s.starts_with("https://lh3.googleusercontent.com/gg/")
                || s.starts_with("https://lh3.googleusercontent.com/gg-dl/"))
                && !lh3.iter().any(|u| u == s)
            {
                lh3.push(s.clone());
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
    ensure_dir_0700(out_dir).map_err(ClientError::Network)?;

    let mut last_err = String::from("no valid MP4 video found");
    let ts = now_ms();

    for (idx, target_url) in candidates.iter().enumerate() {
        if !is_allowed_google_media_url(target_url) {
            last_err = "video download blocked for security: disallowed URL host".to_string();
            continue;
        }
        let tmp_path = out_dir.join(format!(".zragy-veo-tmp-{}-{}.bin", ts, idx));
        let code = match download_google_media_to_tmp(
            &min_cookie,
            target_url,
            &tmp_path,
            90,
            100 * 1024 * 1024,
            "video",
        ) {
            Ok(c) => c,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        if code == 200 {
            let mut hdr = [0u8; 16];
            let read_len = fs::File::open(&tmp_path)
                .and_then(|mut f| std::io::Read::read(&mut f, &mut hdr))
                .unwrap_or(0);
            let file_len = fs::metadata(&tmp_path).map(|m| m.len()).unwrap_or(0);
            if read_len > 0 {
                if is_valid_mp4(&hdr[..read_len]) {
                    let final_path = out_dir.join(format!("zragy-veo-{}.mp4", ts));
                    if fs::rename(&tmp_path, &final_path).is_ok() {
                        set_file_mode_0600(&final_path);
                        return Ok(final_path);
                    }
                    if fs::copy(&tmp_path, &final_path).is_ok() {
                        set_file_mode_0600(&final_path);
                        let _ = fs::remove_file(&tmp_path);
                        return Ok(final_path);
                    }
                } else {
                    last_err = format!("candidate {} is not a valid MP4 ({} bytes)", idx, file_len);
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
        thumbnail_path: None,
    })
}

pub fn extract_video_thumbnail(mp4_path: &Path, out_dir: &Path) -> Option<PathBuf> {
    let stem = mp4_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("zragy-veo");
    let thumb_path = out_dir.join(format!("{}-thumb.jpg", stem));
    let mp4_str = mp4_path.to_string_lossy().to_string();
    let thumb_str = thumb_path.to_string_lossy().to_string();

    for seek in [Some("0.5"), None] {
        let _ = fs::remove_file(&thumb_path);
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-nostdin").arg("-y").arg("-loglevel").arg("error");
        if let Some(ss) = seek {
            cmd.arg("-ss").arg(ss);
        }
        cmd.arg("-i")
            .arg(&mp4_str)
            .arg("-frames:v")
            .arg("1")
            .arg("-vf")
            .arg("scale='min(720,iw)':-2")
            .arg("-q:v")
            .arg("4")
            .arg(&thumb_str)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let ok = if let Ok(mut child) = cmd.spawn() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status.success(),
                    Ok(None) => {
                        if std::time::Instant::now() >= deadline {
                            let _ = child.kill();
                            let _ = child.wait();
                            break false;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(80));
                    }
                    Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break false;
                    }
                }
            }
        } else {
            false
        };
        if ok {
            let mut hdr = [0u8; 16];
            if let Ok(read_len) =
                fs::File::open(&thumb_path).and_then(|mut f| std::io::Read::read(&mut f, &mut hdr))
            {
                if read_len > 0 && detect_image_ext(&hdr[..read_len]).is_some() {
                    set_file_mode_0600(&thumb_path);
                    return Some(thumb_path);
                }
            }
        }
    }
    let _ = fs::remove_file(&thumb_path);
    None
}

pub fn poll_and_download_video(
    cookie: &str,
    conv_id: &str,
    max_wait_secs: u64,
) -> Result<VideoGenerationResult, ClientError> {
    let cache_dir = preview_cache_dir(&zragy_home());
    poll_and_download_video_to(cookie, conv_id, max_wait_secs, &cache_dir, Some(40))
}

pub fn poll_and_download_video_to(
    cookie: &str,
    conv_id: &str,
    max_wait_secs: u64,
    out_dir: &Path,
    prune_max: Option<usize>,
) -> Result<VideoGenerationResult, ClientError> {
    let cid = conv_id.trim();
    if !cid.starts_with("c_") {
        return Err(ClientError::Parse(
            "conversation_id must start with c_".to_string(),
        ));
    }
    let start = std::time::Instant::now();
    let deadline = std::time::Duration::from_secs(max_wait_secs.min(600));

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
        let mut wrb_error_code: Option<u64> = None;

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
                            if wrb_error_code.is_none() {
                                wrb_error_code = arr
                                    .get(5)
                                    .and_then(|v| v.as_array())
                                    .and_then(|a| a.first())
                                    .and_then(|v| v.as_u64());
                            }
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
            if let Ok(saved_path) = download_veo_mp4(cookie, &candidates, out_dir) {
                let thumbnail_path = extract_video_thumbnail(&saved_path, out_dir)
                    .map(|p| p.to_string_lossy().to_string());
                if let Some(max) = prune_max {
                    prune_preview_cache(out_dir, max);
                }
                return Ok(VideoGenerationResult {
                    conversation_id: cid.to_string(),
                    status: "ready".to_string(),
                    message: "Video Veo siap (preview).".to_string(),
                    saved_path: Some(saved_path.to_string_lossy().to_string()),
                    thumbnail_path,
                });
            }
        }

        let lower = latest_text.to_ascii_lowercase();
        let explicit_refusal = [
            "can't generate",
            "cannot generate",
            "unable to generate",
            "violates",
            "against our policies",
            "tidak dapat membuat video",
            "tidak bisa membuat video",
            "melanggar kebijakan",
        ]
        .iter()
        .any(|p| lower.contains(p));
        if wrb_error_code.is_some()
            || (!latest_text.trim().is_empty()
                && (crate::gemini_client::is_gemini_generic_error_reply(&latest_text)
                    || explicit_refusal))
        {
            let msg = if latest_text.trim().is_empty() {
                format!(
                    "Veo poll failed (wrb.fr error code {})",
                    wrb_error_code.unwrap_or(0)
                )
            } else {
                clean_reply_text(&latest_text)
            };
            return Ok(VideoGenerationResult {
                conversation_id: cid.to_string(),
                status: "failed".to_string(),
                message: msg,
                saved_path: None,
                thumbnail_path: None,
            });
        }

        if start.elapsed() >= deadline {
            return Ok(VideoGenerationResult {
                conversation_id: cid.to_string(),
                status: "pending".to_string(),
                message: "Video masih dirender di Gemini Web. Panggil lagi `zragy_generate_video` dengan `conversation_id` ini untuk mengecek dan mengunduh.".to_string(),
                saved_path: None,
                thumbnail_path: None,
            });
        }
        std::thread::sleep(std::time::Duration::from_secs(8));
    }
}
