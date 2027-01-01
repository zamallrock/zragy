// Local config, account slot (0600), relay binding, Netscape cookies.txt, and 429 failover.

use crate::json::{obj, parse_json, JsonValue};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct ModelInfo {
    pub mode_id: String,
    pub slug: String,
    pub display_name: String,
    pub tier: u32,
    pub mode_category: u32,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub default_model: String,
    pub default_relay: bool,
    pub active_account_id: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_model: "auto-best".to_string(),
            default_relay: false,
            active_account_id: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Account {
    pub id: String,
    pub email: String,
    pub cookie: String,
    pub available_models: Vec<ModelInfo>,
    pub active_mode_id: String,
    pub cooldown_until_ms: u64,
    pub requests_today: u64,
    pub chars_sent_today: u64,
    pub chars_recv_today: u64,
    pub day_key: String,
    pub last_cookie_refresh_ms: u64,
    pub agent_supported: bool,
    pub graphql_xsrf: String,
    pub locale: String,
}

#[derive(Debug, Clone)]
pub struct RelayState {
    pub session_key: String,
    pub relay_enabled: bool,
    pub model: String,
    pub effort: String,
    pub last_transport: String,
    pub account_id: String,
    pub account_email: String,
    pub gemini_conversation_id: String,
    pub parent_request_id: String,
    pub parent_response_id: String,
    pub subagent_id: String,
    pub dirty_since_off: bool,
    pub prior_synced: bool,
    pub explicit_off: bool,
    pub last_synced_step_index: u64,
    pub min_context_step_index: u64,
    pub last_preview_media: Vec<String>,
}

impl RelayState {
    pub fn new(session_key: &str, default_model: &str) -> Self {
        Self {
            session_key: session_key.to_string(),
            relay_enabled: false,
            model: default_model.to_string(),
            effort: "auto".to_string(),
            last_transport: String::new(),
            account_id: String::new(),
            account_email: String::new(),
            gemini_conversation_id: String::new(),
            parent_request_id: String::new(),
            parent_response_id: String::new(),
            subagent_id: String::new(),
            dirty_since_off: false,
            prior_synced: false,
            explicit_off: false,
            last_synced_step_index: 0,
            min_context_step_index: 0,
            last_preview_media: Vec::new(),
        }
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn current_day_key() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{}", secs / 86_400)
}

pub fn default_user_home() -> Option<PathBuf> {
    if let Ok(h) = env::var("HOME") {
        let t = h.trim();
        if !t.is_empty() {
            return Some(PathBuf::from(t));
        }
    }
    if let Ok(u) = env::var("USERPROFILE") {
        let t = u.trim();
        if !t.is_empty() {
            return Some(PathBuf::from(t));
        }
    }
    #[cfg(unix)]
    {
        let android_home = Path::new("/data/user/0/com.agy.zr/files");
        if android_home.is_dir() {
            return Some(android_home.to_path_buf());
        }
    }
    None
}

pub fn zragy_home() -> PathBuf {
    if let Ok(custom) = env::var("ZRAGY_HOME") {
        let t = custom.trim();
        if !t.is_empty() {
            return PathBuf::from(t);
        }
    }
    let home = default_user_home().unwrap_or_else(|| PathBuf::from("."));
    home.join(".config").join("zragy")
}

pub fn media_output_dir() -> PathBuf {
    if let Ok(custom) = env::var("ZRAGY_MEDIA_DIR") {
        let t = custom.trim();
        if !t.is_empty() {
            return PathBuf::from(t);
        }
    }
    let android_pics = Path::new("/storage/emulated/0/Pictures");
    if android_pics.exists() {
        return android_pics.join("ZRagy");
    }
    let home = default_user_home().unwrap_or_else(|| PathBuf::from("."));
    home.join("Pictures").join("ZRagy")
}

pub fn video_output_dir() -> PathBuf {
    if let Ok(custom) = env::var("ZRAGY_VIDEO_DIR") {
        let t = custom.trim();
        if !t.is_empty() {
            return PathBuf::from(t);
        }
    }
    let android_movies = Path::new("/storage/emulated/0/Movies");
    if android_movies.exists() {
        return android_movies.join("ZRagy");
    }
    let home = default_user_home().unwrap_or_else(|| PathBuf::from("."));
    home.join("Movies").join("ZRagy")
}

pub fn preview_cache_dir(base: &Path) -> PathBuf {
    base.join("cache").join("previews")
}

pub fn prune_preview_cache(dir: &Path, max_files: usize) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let meta = match fs::metadata(&path) {
            Ok(m) if m.is_file() => m,
            _ => continue,
        };
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        files.push((mtime, path));
    }
    if files.len() <= max_files {
        return;
    }
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, old_path) in files.into_iter().skip(max_files) {
        let _ = fs::remove_file(old_path);
    }
}

pub fn path_to_file_uri(path: &str) -> String {
    let norm = path.replace('\\', "/");
    let with_root = if norm.len() >= 2
        && norm.as_bytes()[0].is_ascii_alphabetic()
        && norm.as_bytes()[1] == b':'
    {
        format!("/{}", norm)
    } else if norm.starts_with('/') {
        norm
    } else {
        format!("/{}", norm)
    };
    let mut encoded = String::with_capacity(with_root.len() + 16);
    for ch in with_root.chars() {
        match ch {
            '%' => encoded.push_str("%25"),
            ' ' => encoded.push_str("%20"),
            '#' => encoded.push_str("%23"),
            '?' => encoded.push_str("%3F"),
            '(' => encoded.push_str("%28"),
            ')' => encoded.push_str("%29"),
            '[' => encoded.push_str("%5B"),
            ']' => encoded.push_str("%5D"),
            _ => encoded.push(ch),
        }
    }
    format!("file://{}", encoded)
}

pub fn copy_reader_to_new_file<R: Read>(reader: &mut R, dest_path: &Path) -> std::io::Result<u64> {
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest_path)?;
    let copy_res = (|| -> std::io::Result<u64> {
        let written = std::io::copy(reader, &mut writer)?;
        writer.flush()?;
        Ok(written)
    })();
    drop(writer);
    match copy_res {
        Ok(written) => Ok(written),
        Err(e) => {
            let _ = fs::remove_file(dest_path);
            Err(e)
        }
    }
}

pub fn copy_preview_media_guarded(
    cache_root: Option<&Path>,
    paths: &[String],
    selector: &str,
) -> Result<Vec<(String, String)>, String> {
    if paths.is_empty() {
        return Err("Belum ada preview gambar atau video di chat ini untuk disimpan.".to_string());
    }
    let trimmed = selector.trim();
    let selected: Vec<&String> = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
        paths.iter().collect()
    } else {
        let n = trimmed.parse::<usize>().map_err(|_| {
            format!(
                "Nomor tidak valid. Gunakan /zragy save atau /zragy save 1..{}.",
                paths.len()
            )
        })?;
        if n == 0 || n > paths.len() {
            return Err(format!(
                "Nomor tidak valid. Gunakan /zragy save atau /zragy save 1..{}.",
                paths.len()
            ));
        }
        vec![&paths[n - 1]]
    };

    let canon_cache = cache_root
        .ok_or_else(|| "Ditolak demi keamanan: direktori cache preview tidak tersedia.".to_string())
        .and_then(|r| {
            fs::canonicalize(r).map_err(|_| {
                "Ditolak demi keamanan: direktori cache preview tidak ditemukan.".to_string()
            })
        })?;
    let mut saved = Vec::new();
    for src_str in selected {
        let src = Path::new(src_str);
        let sm = fs::symlink_metadata(src).map_err(|_| {
            format!(
                "File preview sudah tidak ada di cache (kedaluwarsa): {}",
                src_str
            )
        })?;
        if sm.file_type().is_symlink() || !sm.file_type().is_file() {
            return Err(format!(
                "Ditolak demi keamanan: file preview bukan file reguler: {}",
                src_str
            ));
        }
        let canon_src = fs::canonicalize(src)
            .map_err(|e| format!("Gagal memverifikasi path preview {}: {}", src_str, e))?;
        let allowed = canon_src.starts_with(&canon_cache)
            || canon_src
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase()
                .starts_with(&format!(
                    "{}/",
                    canon_cache
                        .to_string_lossy()
                        .replace('\\', "/")
                        .trim_end_matches('/')
                        .to_ascii_lowercase()
                ));
        if !allowed {
            return Err(format!(
                "Ditolak demi keamanan: file di luar folder cache preview: {}",
                src_str
            ));
        }

        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let dest_dir = if matches!(ext.as_str(), "mp4" | "mov" | "webm" | "mkv") {
            video_output_dir()
        } else {
            media_output_dir()
        };
        if let Ok(dm) = fs::symlink_metadata(&dest_dir) {
            if dm.file_type().is_symlink() {
                return Err(format!(
                    "Gagal: folder tujuan adalah symlink: {:?}",
                    dest_dir
                ));
            }
        }
        fs::create_dir_all(&dest_dir)
            .map_err(|e| format!("Gagal membuat folder {:?}: {}", dest_dir, e))?;

        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("zragy-media");
        let base_name = if ext.is_empty() {
            stem.to_string()
        } else {
            format!("{}.{}", stem, ext)
        };
        let mut dest_path = dest_dir.join(&base_name);
        let mut final_name = base_name;
        let mut suffix = 2usize;
        while fs::symlink_metadata(&dest_path).is_ok() {
            final_name = if ext.is_empty() {
                format!("{}-{}", stem, suffix)
            } else {
                format!("{}-{}.{}", stem, suffix, ext)
            };
            dest_path = dest_dir.join(&final_name);
            suffix += 1;
        }
        let mut reader = fs::File::open(&canon_src)
            .map_err(|e| format!("Gagal membuka preview {:?}: {}", src, e))?;
        copy_reader_to_new_file(&mut reader, &dest_path)
            .map_err(|e| format!("Gagal menyalin {:?} ke {:?}: {}", src, dest_path, e))?;
        saved.push((final_name, dest_path.to_string_lossy().to_string()));
    }
    Ok(saved)
}

pub fn save_preview_media_to_gallery_in(
    base: &Path,
    paths: &[String],
    selector: &str,
) -> Result<Vec<(String, String)>, String> {
    let cache = preview_cache_dir(base);
    copy_preview_media_guarded(Some(&cache), paths, selector)
}

pub fn save_preview_media_to_gallery(
    paths: &[String],
    selector: &str,
) -> Result<Vec<(String, String)>, String> {
    let default_cache = preview_cache_dir(&zragy_home());
    copy_preview_media_guarded(Some(&default_cache), paths, selector)
}

fn chmod_0700_if_non_symlink(dir: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() {
            return Err(format!("refusing symlink dir {:?}", dir));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
    }
    Ok(())
}

pub fn ensure_dir_0700(dir: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() {
            return Err(format!("refusing symlink dir {:?}", dir));
        }
    }
    fs::create_dir_all(dir).map_err(|e| format!("create_dir_all {:?}: {}", dir, e))?;
    chmod_0700_if_non_symlink(dir)?;
    let leaf = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if matches!(leaf, "accounts" | "relays" | "profiles" | "bin" | "cache") {
        if let Some(parent) = dir.parent() {
            chmod_0700_if_non_symlink(parent)?;
        }
    } else if matches!(leaf, "previews" | "tmp") {
        if let Some(parent) = dir.parent() {
            if parent.file_name().and_then(|n| n.to_str()) == Some("cache") {
                chmod_0700_if_non_symlink(parent)?;
                if let Some(grand) = parent.parent() {
                    chmod_0700_if_non_symlink(grand)?;
                }
            }
        }
    }
    Ok(())
}

pub fn write_atomic_mode(path: &Path, content: &str, unix_mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if let Ok(meta) = fs::symlink_metadata(parent) {
            if meta.file_type().is_symlink() {
                return Err(format!("refusing to write inside symlink dir {:?}", parent));
            }
        }
        if unix_mode == 0o600 {
            ensure_dir_0700(parent)?;
        } else {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create_dir_all {:?}: {}", parent, e))?;
        }
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!("refusing to overwrite symlink {:?}", path));
        }
    }
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{}.{}", std::process::id(), now_ms(), seq));
    let write_res = (|| -> Result<(), std::io::Error> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(unix_mode);
        }
        let mut f = opts.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(fs::Permissions::from_mode(unix_mode));
        }
        #[cfg(not(unix))]
        let _ = unix_mode;
        f.write_all(content.as_bytes())?;
        let _ = f.sync_all();
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("write tmp {:?}: {}", tmp, e));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        #[cfg(windows)]
        {
            if path.exists() {
                let bak =
                    path.with_extension(format!("bak.{}.{}.{}", std::process::id(), now_ms(), seq));
                if fs::rename(path, &bak).is_ok() {
                    if fs::rename(&tmp, path).is_ok() {
                        let _ = fs::remove_file(&bak);
                        return Ok(());
                    }
                    let _ = fs::rename(&bak, path);
                }
            }
        }
        let _ = fs::remove_file(&tmp);
        return Err(format!("rename {:?} -> {:?}: {}", tmp, path, e));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(unix_mode));
    }
    Ok(())
}

pub fn write_atomic_0600(path: &Path, content: &str) -> Result<(), String> {
    write_atomic_mode(path, content, 0o600)
}

pub fn fnv1a_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

pub fn account_id_from_email(email: &str) -> String {
    fnv1a_hex(&email.trim().to_ascii_lowercase())
}

pub fn account_identity_key(acc: &Account) -> String {
    let id = acc.id.trim();
    if !id.is_empty() {
        return id.to_string();
    }
    let email = acc.email.trim();
    if !email.is_empty() {
        return account_id_from_email(email);
    }
    String::new()
}

pub fn count_corrupt_account_files(base: &Path) -> usize {
    let dir = accounts_dir(base);
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return 0,
    };
    let mut corrupt = 0usize;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let ok = fs::read_to_string(&p)
            .ok()
            .and_then(|s| parse_json(&s).ok())
            .and_then(|v| {
                v.get("id")
                    .and_then(|x| x.as_str())
                    .map(|s| !s.trim().is_empty())
            })
            .unwrap_or(false);
        if !ok {
            corrupt += 1;
        }
    }
    corrupt
}

pub fn sanitize_session_key(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

pub fn config_path(base: &Path) -> PathBuf {
    base.join("config.json")
}

pub fn accounts_dir(base: &Path) -> PathBuf {
    base.join("accounts")
}

pub fn relays_dir(base: &Path) -> PathBuf {
    base.join("relays")
}

pub fn relay_exists(base: &Path, session_key: &str) -> bool {
    relays_dir(base)
        .join(format!("{}.json", sanitize_session_key(session_key)))
        .exists()
}

pub fn load_config(base: &Path) -> Config {
    let path = config_path(base);
    let raw = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(_) => return Config::default(),
    };
    let val = match parse_json(&raw) {
        Ok(v) => v,
        Err(_) => return Config::default(),
    };
    Config {
        default_model: val
            .get("default_model")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("auto-best")
            .to_string(),
        default_relay: val
            .get("default_relay")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        active_account_id: val
            .get("active_account_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    }
}

pub fn save_config(base: &Path, cfg: &Config) -> Result<(), String> {
    let v = obj(vec![
        (
            "default_model",
            JsonValue::String(cfg.default_model.clone()),
        ),
        ("default_relay", JsonValue::Bool(cfg.default_relay)),
        (
            "active_account_id",
            JsonValue::String(cfg.active_account_id.clone()),
        ),
    ]);
    write_atomic_0600(&config_path(base), &v.to_json_pretty())
}

pub fn save_account(base: &Path, acc: &Account) -> Result<(), String> {
    let models = JsonValue::Array(
        acc.available_models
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
            .collect(),
    );
    let v = obj(vec![
        ("id", JsonValue::String(acc.id.clone())),
        ("email", JsonValue::String(acc.email.clone())),
        ("cookie", JsonValue::String(acc.cookie.clone())),
        ("available_models", models),
        (
            "active_mode_id",
            JsonValue::String(acc.active_mode_id.clone()),
        ),
        (
            "cooldown_until_ms",
            JsonValue::Number(acc.cooldown_until_ms as f64),
        ),
        (
            "requests_today",
            JsonValue::Number(acc.requests_today as f64),
        ),
        (
            "chars_sent_today",
            JsonValue::Number(acc.chars_sent_today as f64),
        ),
        (
            "chars_recv_today",
            JsonValue::Number(acc.chars_recv_today as f64),
        ),
        ("day_key", JsonValue::String(acc.day_key.clone())),
        (
            "last_cookie_refresh_ms",
            JsonValue::Number(acc.last_cookie_refresh_ms as f64),
        ),
        ("agent_supported", JsonValue::Bool(acc.agent_supported)),
        ("graphql_xsrf", JsonValue::String(acc.graphql_xsrf.clone())),
        ("locale", JsonValue::String(acc.locale.clone())),
    ]);
    let path = accounts_dir(base).join(format!("{}.json", sanitize_session_key(&acc.id)));
    write_atomic_0600(&path, &v.to_json_pretty())
}

pub fn load_accounts(base: &Path) -> Vec<Account> {
    let dir = accounts_dir(base);
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let raw = match fs::read_to_string(&p) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let v = match parse_json(&raw) {
            Ok(val) => val,
            Err(_) => continue,
        };
        let id = v
            .get("id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            continue;
        }
        let models = v
            .get("available_models")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| {
                        Some(ModelInfo {
                            mode_id: m.get("mode_id")?.as_str()?.to_string(),
                            slug: m.get("slug")?.as_str()?.to_string(),
                            display_name: m
                                .get("display_name")
                                .and_then(|d| d.as_str())
                                .unwrap_or("")
                                .to_string(),
                            tier: m.get("tier").and_then(|t| t.as_u64()).unwrap_or(0) as u32,
                            mode_category: m
                                .get("mode_category")
                                .and_then(|t| t.as_u64())
                                .unwrap_or(0) as u32,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(Account {
            id,
            email: v
                .get("email")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            cookie: v
                .get("cookie")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            available_models: models,
            active_mode_id: v
                .get("active_mode_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            cooldown_until_ms: v
                .get("cooldown_until_ms")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            requests_today: v
                .get("requests_today")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            chars_sent_today: v
                .get("chars_sent_today")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            chars_recv_today: v
                .get("chars_recv_today")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            day_key: v
                .get("day_key")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            last_cookie_refresh_ms: v
                .get("last_cookie_refresh_ms")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            agent_supported: v
                .get("agent_supported")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            graphql_xsrf: v
                .get("graphql_xsrf")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            locale: v
                .get("locale")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
        });
    }
    out.sort_by(|a, b| a.email.cmp(&b.email).then_with(|| a.id.cmp(&b.id)));
    out
}

pub fn account_matches_target(acc: &Account, target: &str) -> bool {
    let t = target.trim();
    if t.is_empty() {
        return false;
    }
    acc.id == t || (!acc.email.is_empty() && acc.email.eq_ignore_ascii_case(t))
}

pub fn remove_account(base: &Path, id_or_email: &str) -> Result<bool, String> {
    if id_or_email.trim().is_empty() {
        return Ok(false);
    }
    let accounts = load_accounts(base);
    let target = accounts
        .iter()
        .find(|a| account_matches_target(a, id_or_email));
    if let Some(acc) = target {
        let path = accounts_dir(base).join(format!("{}.json", sanitize_session_key(&acc.id)));
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("remove {:?}: {}", path, e))?;
        }
        let profile_key = if acc.email.is_empty() {
            &acc.id
        } else {
            &acc.email
        };
        let prof_dir = crate::desktop_login::profile_dir_for_email(base, profile_key);
        if prof_dir.exists() {
            let _ = fs::remove_dir_all(&prof_dir);
        }
        let mut cfg = load_config(base);
        if cfg.active_account_id == acc.id {
            let remaining = load_accounts(base);
            cfg.active_account_id = remaining.first().map(|a| a.id.clone()).unwrap_or_default();
            let _ = save_config(base, &cfg);
        }
        return Ok(true);
    }
    Ok(false)
}

pub fn remove_all_accounts(base: &Path) -> Result<Vec<String>, String> {
    let accounts = load_accounts(base);
    let mut removed = Vec::with_capacity(accounts.len());
    for acc in accounts {
        let path = accounts_dir(base).join(format!("{}.json", sanitize_session_key(&acc.id)));
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("remove {:?}: {}", path, e))?;
        }
        let label = if acc.email.is_empty() {
            acc.id.clone()
        } else {
            acc.email.clone()
        };
        removed.push(label);
    }
    let profiles_root = base.join("profiles");
    if profiles_root.exists() {
        let _ = fs::remove_dir_all(&profiles_root);
    }
    let mut cfg = load_config(base);
    if !cfg.active_account_id.is_empty() {
        cfg.active_account_id = String::new();
        let _ = save_config(base, &cfg);
    }
    Ok(removed)
}

pub fn pick_ready_account<'a>(
    accounts: &'a [Account],
    preferred_id: &str,
    now: u64,
) -> Option<&'a Account> {
    if !preferred_id.is_empty() {
        if let Some(acc) = accounts
            .iter()
            .find(|a| a.id == preferred_id && a.cooldown_until_ms <= now && !a.cookie.is_empty())
        {
            return Some(acc);
        }
    }
    accounts
        .iter()
        .find(|a| a.cooldown_until_ms <= now && !a.cookie.is_empty())
}

pub fn mark_rate_limited_429(
    base: &Path,
    acc: &mut Account,
    cooldown_ms: u64,
) -> Result<(), String> {
    acc.cooldown_until_ms = now_ms().saturating_add(cooldown_ms);
    save_account(base, acc)
}

pub fn record_usage(
    base: &Path,
    acc: &mut Account,
    sent: usize,
    recv: usize,
) -> Result<(), String> {
    let today = current_day_key();
    if acc.day_key != today {
        acc.day_key = today;
        acc.requests_today = 0;
        acc.chars_sent_today = 0;
        acc.chars_recv_today = 0;
    }
    acc.requests_today = acc.requests_today.saturating_add(1);
    acc.chars_sent_today = acc.chars_sent_today.saturating_add(sent as u64);
    acc.chars_recv_today = acc.chars_recv_today.saturating_add(recv as u64);
    save_account(base, acc)
}

pub fn load_relay(base: &Path, session_key: &str, default_model: &str) -> RelayState {
    let safe = sanitize_session_key(session_key);
    let path = relays_dir(base).join(format!("{}.json", safe));
    let raw = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(_) => return RelayState::new(&safe, default_model),
    };
    let v = match parse_json(&raw) {
        Ok(val) => val,
        Err(_) => return RelayState::new(&safe, default_model),
    };
    let account_email = v
        .get("account_email")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let raw_account_id = v
        .get("account_id")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let account_id = if !raw_account_id.is_empty() {
        raw_account_id
    } else if !account_email.trim().is_empty() {
        account_id_from_email(&account_email)
    } else {
        String::new()
    };
    RelayState {
        session_key: safe,
        relay_enabled: v
            .get("relay_enabled")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        model: v
            .get("model")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(default_model)
            .to_string(),
        effort: v
            .get("effort")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("auto")
            .to_string(),
        last_transport: v
            .get("last_transport")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        account_id,
        account_email,
        gemini_conversation_id: v
            .get("gemini_conversation_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        parent_request_id: v
            .get("parent_request_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        parent_response_id: v
            .get("parent_response_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        subagent_id: v
            .get("subagent_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        dirty_since_off: v
            .get("dirty_since_off")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        prior_synced: v
            .get("prior_synced")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        explicit_off: v
            .get("explicit_off")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        last_synced_step_index: v
            .get("last_synced_step_index")
            .and_then(|x| x.as_u64())
            .unwrap_or(0),
        min_context_step_index: v
            .get("min_context_step_index")
            .and_then(|x| x.as_u64())
            .unwrap_or(0),
        last_preview_media: v
            .get("last_preview_media")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.as_str().map(|s| s.to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
    }
}

pub fn save_relay(base: &Path, state: &RelayState) -> Result<(), String> {
    let v = obj(vec![
        ("session_key", JsonValue::String(state.session_key.clone())),
        ("relay_enabled", JsonValue::Bool(state.relay_enabled)),
        ("model", JsonValue::String(state.model.clone())),
        ("effort", JsonValue::String(state.effort.clone())),
        (
            "last_transport",
            JsonValue::String(state.last_transport.clone()),
        ),
        ("account_id", JsonValue::String(state.account_id.clone())),
        (
            "account_email",
            JsonValue::String(state.account_email.clone()),
        ),
        (
            "gemini_conversation_id",
            JsonValue::String(state.gemini_conversation_id.clone()),
        ),
        (
            "parent_request_id",
            JsonValue::String(state.parent_request_id.clone()),
        ),
        (
            "parent_response_id",
            JsonValue::String(state.parent_response_id.clone()),
        ),
        ("subagent_id", JsonValue::String(state.subagent_id.clone())),
        ("dirty_since_off", JsonValue::Bool(state.dirty_since_off)),
        ("prior_synced", JsonValue::Bool(state.prior_synced)),
        ("explicit_off", JsonValue::Bool(state.explicit_off)),
        (
            "last_synced_step_index",
            JsonValue::Number(state.last_synced_step_index as f64),
        ),
        (
            "min_context_step_index",
            JsonValue::Number(state.min_context_step_index as f64),
        ),
        (
            "last_preview_media",
            JsonValue::Array(
                state
                    .last_preview_media
                    .iter()
                    .map(|p| JsonValue::String(p.clone()))
                    .collect(),
            ),
        ),
    ]);
    let path = relays_dir(base).join(format!("{}.json", sanitize_session_key(&state.session_key)));
    write_atomic_0600(&path, &v.to_json_pretty())
}

pub fn parse_netscape_cookies_txt(raw: &str) -> Result<String, String> {
    let mut pairs = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Netscape format allows "#HttpOnly_" prefix for HttpOnly cookies.
        let clean = if let Some(rest) = trimmed.strip_prefix("#HttpOnly_") {
            rest
        } else if trimmed.starts_with('#') {
            continue;
        } else {
            trimmed
        };
        let cols: Vec<&str> = clean.split('\t').collect();
        if cols.len() < 7 {
            continue;
        }
        let domain = cols[0].trim().to_ascii_lowercase();
        if domain.ends_with(".google.com")
            || domain == "google.com"
            || domain == "gemini.google.com"
        {
            let name = cols[5].trim();
            let value = cols[6].trim();
            if !name.is_empty()
                && !value.is_empty()
                && !name.chars().any(|c| c.is_control() || c == ';')
                && !value.chars().any(|c| c.is_control() || c == ';')
            {
                pairs.push(format!("{}={}", name, value));
            }
        }
    }
    if pairs.is_empty() {
        return Err("no google.com cookies found in cookies.txt".to_string());
    }
    Ok(pairs.join("; "))
}

const CORE_STATIC_SKILLS: &[&str] = &[
    "zragy",
    "zragy-banana",
    "zragy-doctor",
    "zragy-login",
    "zragy-logout",
    "zragy-setup",
    "zragy-veo",
    "zragy-off",
    "zragy-reset",
    "zragy-status",
];
const LEGACY_STATIC_MODEL_SKILLS: &[&str] = &["zragy-auto", "zragy-helium", "zragy-neon"];
const RESERVED_MODEL_SLUGS: &[&str] = &[
    "",
    "off",
    "status",
    "doctor",
    "reset",
    "login",
    "logout",
    "save",
    "setup",
    "banana",
    "nano-banana",
    "nanobanana",
    "image",
    "imagen",
    "veo",
    "video",
];
const DYNAMIC_SKILL_MARKER: &str = "<!-- zragy-dynamic-model -->";

pub fn sanitize_skill_slug(raw: &str) -> String {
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

pub fn resolve_plugin_dir() -> Option<PathBuf> {
    if let Ok(custom) = env::var("ZRAGY_PLUGIN_DIR") {
        let t = custom.trim();
        if !t.is_empty() {
            return Some(PathBuf::from(t));
        }
    }
    if let Ok(root) = env::var("PLUGIN_ROOT") {
        let t = root.trim();
        if !t.is_empty() {
            let p = PathBuf::from(t);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    if let Ok(custom) = env::var("ZRAGY_SKILLS_DIR") {
        let t = custom.trim();
        if !t.is_empty() {
            if let Some(parent) = Path::new(t).parent() {
                if parent.exists() {
                    return Some(parent.to_path_buf());
                }
            }
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            if bin_dir.file_name().and_then(|n| n.to_str()) == Some("bin") {
                if let Some(plugin_root) = bin_dir.parent() {
                    if plugin_root.join("plugin.json").is_file()
                        || plugin_root.join("skills").is_dir()
                    {
                        return Some(plugin_root.to_path_buf());
                    }
                }
            }
        }
    }
    if let Some(h) = default_user_home() {
        let gemini_plugin = h
            .join(".gemini")
            .join("config")
            .join("plugins")
            .join("zragy");
        if gemini_plugin.is_dir() {
            return Some(gemini_plugin);
        }
        let agents_plugin = h.join(".agents").join("plugins").join("zragy");
        if agents_plugin.is_dir() {
            return Some(agents_plugin);
        }
    }
    None
}

pub fn resolve_skills_dir() -> Option<PathBuf> {
    if let Ok(custom) = env::var("ZRAGY_SKILLS_DIR") {
        let t = custom.trim();
        if !t.is_empty() {
            return Some(PathBuf::from(t));
        }
    }
    resolve_plugin_dir().map(|p| p.join("skills"))
}

fn collect_desired_model_skills(models: &[ModelInfo]) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    for m in models {
        let slug = sanitize_skill_slug(if m.slug.trim().is_empty() {
            &m.display_name
        } else {
            &m.slug
        });
        if RESERVED_MODEL_SLUGS.contains(&slug.as_str()) {
            continue;
        }
        if out.iter().any(|(s, _, _)| s == &slug) {
            continue;
        }
        let disp = if m.display_name.trim().is_empty() {
            slug.clone()
        } else {
            m.display_name.trim().to_string()
        };
        out.push((slug, disp, m.mode_id.clone()));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn sanitize_skill_display_name(raw: &str) -> String {
    let cleaned: String = raw
        .replace("---", "-")
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, ':' | '"' | '\'' | '`' | '\u{2014}'))
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let out: String = collapsed.chars().take(32).collect();
    if out.is_empty() {
        "Model".to_string()
    } else {
        out
    }
}

pub fn mask_account_label(raw: &str) -> String {
    let cleaned: String = raw
        .replace("---", "-")
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, ':' | '"' | '\'' | '`' | '\u{2014}'))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return "account".to_string();
    }
    if let Some((local, domain)) = trimmed.split_once('@') {
        let local_alnum: Vec<char> = local
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let prefix_len = if local_alnum.len() <= 3 { 1 } else { 2 };
        let prefix: String = if local_alnum.is_empty() {
            "u".to_string()
        } else {
            local_alnum.into_iter().take(prefix_len).collect()
        };
        let dom: String = domain
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
            .take(28)
            .collect();
        let dom = dom.trim_matches('.').to_ascii_lowercase();
        if dom.is_empty() {
            return format!("{}***", prefix);
        }
        return format!("{}***@{}", prefix, dom);
    }
    let short: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(6)
        .collect();
    if short.is_empty() {
        "account".to_string()
    } else {
        format!("{}...", short)
    }
}

fn compute_skills_signature(
    active_id: &str,
    email: &str,
    desired: &[(String, String, String)],
) -> String {
    let mut parts = vec![
        "v3".to_string(),
        active_id.to_string(),
        mask_account_label(email),
    ];
    for (slug, disp, mid) in desired {
        parts.push(format!(
            "{}:{}:{}",
            slug,
            sanitize_skill_display_name(disp),
            mid
        ));
    }
    parts.join("|")
}

fn skills_sig_path(base: &Path) -> PathBuf {
    base.join(".skills-sync-sig")
}

fn is_real_zragy_home(base: &Path) -> bool {
    let real_home = zragy_home();
    base == real_home.as_path()
        || fs::canonicalize(base)
            .ok()
            .zip(fs::canonicalize(&real_home).ok())
            .map(|(a, b)| a == b)
            .unwrap_or(false)
}

pub fn sync_dynamic_model_skills(
    base: &Path,
    skills_dir_override: Option<&Path>,
) -> Result<usize, String> {
    if skills_dir_override.is_none() && !is_real_zragy_home(base) {
        return Ok(0);
    }
    let skills_dir = match skills_dir_override
        .map(PathBuf::from)
        .or_else(resolve_skills_dir)
    {
        Some(d) => d,
        None => return Ok(0),
    };
    let cfg = load_config(base);
    let accounts = load_accounts(base);
    let active = accounts
        .iter()
        .find(|a| !cfg.active_account_id.is_empty() && a.id == cfg.active_account_id)
        .or_else(|| accounts.first());

    let (active_id, active_email, active_label, desired) = match active {
        Some(a) => {
            let lbl = if a.email.trim().is_empty() {
                a.id.clone()
            } else {
                a.email.trim().to_string()
            };
            (
                a.id.clone(),
                a.email.clone(),
                lbl,
                collect_desired_model_skills(&a.available_models),
            )
        }
        None => (String::new(), String::new(), String::new(), Vec::new()),
    };

    if let Ok(meta) = fs::symlink_metadata(&skills_dir) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to sync into symlink skills dir {:?}",
                skills_dir
            ));
        }
    }
    fs::create_dir_all(&skills_dir)
        .map_err(|e| format!("create_dir_all {:?}: {}", skills_dir, e))?;

    // Stage and atomically write all desired dynamic skills BEFORE removing stale ones.
    // Roll back any newly created directories if a later write fails.
    let mut newly_created_dirs: Vec<PathBuf> = Vec::new();
    let write_all_res = (|| -> Result<(), String> {
        for (slug, disp, _mid) in &desired {
            let dir = skills_dir.join(format!("zragy-{}", slug));
            if let Ok(meta) = fs::symlink_metadata(&dir) {
                if meta.file_type().is_symlink() {
                    return Err(format!("refusing to overwrite symlink skill dir {:?}", dir));
                }
            }
            let was_missing = !dir.exists();
            fs::create_dir_all(&dir).map_err(|e| format!("create_dir_all {:?}: {}", dir, e))?;
            if was_missing {
                newly_created_dirs.push(dir.clone());
            }
            let clean_disp = sanitize_skill_display_name(disp);
            let masked_lbl = mask_account_label(&active_label);
            let content = format!(
                "---\n\
                 name: zragy-{slug}\n\
                 description: ZRagy relay: {disp} (active account: {lbl}).\n\
                 ---\n\n\
                 {marker}\n\
                 # /zragy-{slug}\n\n\
                 Activate ZRagy Gemini Web relay with model `{slug}` (`{disp}`, active account `{lbl}`).\n\
                 When delegated to MCP, use a `flash_lite` subagent calling `zragy_relay_chat` with `model=\"{slug}\"` (or `zragy_generate_image` for images).\n\n\
                 ## Do not use this skill when\n\
                 - Running local repo edits, builds, tests, or git commands while ZRagy is OFF.\n",
                slug = slug,
                disp = clean_disp,
                lbl = masked_lbl,
                marker = DYNAMIC_SKILL_MARKER,
            );
            let file = dir.join("SKILL.md");
            write_atomic_mode(&file, &content, 0o600)?;
        }
        Ok(())
    })();
    if let Err(e) = write_all_res {
        for d in newly_created_dirs {
            let _ = fs::remove_dir_all(&d);
        }
        return Err(e);
    }

    // Only after every desired write succeeded, remove stale dynamic/legacy dirs (skip symlinks).
    if let Ok(entries) = fs::read_dir(&skills_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                continue;
            }
            let dir_name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) => n,
                None => continue,
            };
            if CORE_STATIC_SKILLS.contains(&dir_name) || !dir_name.starts_with("zragy-") {
                continue;
            }
            let slug = &dir_name["zragy-".len()..];
            if desired.iter().any(|(s, _, _)| s == slug) {
                continue;
            }
            let skill_md = path.join("SKILL.md");
            let is_dynamic = fs::symlink_metadata(&skill_md)
                .map(|m| !m.file_type().is_symlink() && m.file_type().is_file())
                .unwrap_or(false)
                && fs::read_to_string(&skill_md)
                    .map(|s| s.contains(DYNAMIC_SKILL_MARKER))
                    .unwrap_or(false);
            let is_legacy = LEGACY_STATIC_MODEL_SKILLS.contains(&dir_name);
            if is_dynamic || is_legacy {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }

    let sig = compute_skills_signature(&active_id, &active_email, &desired);
    let _ = write_atomic_0600(&skills_sig_path(base), &sig);
    Ok(desired.len())
}

pub fn sync_dynamic_model_skills_if_changed(base: &Path) -> Result<bool, String> {
    if !is_real_zragy_home(base) {
        return Ok(false);
    }
    let skills_dir = match resolve_skills_dir() {
        Some(d) => d,
        None => return Ok(false),
    };
    let cfg = load_config(base);
    let accounts = load_accounts(base);
    let active = accounts
        .iter()
        .find(|a| !cfg.active_account_id.is_empty() && a.id == cfg.active_account_id)
        .or_else(|| accounts.first());
    let (active_id, active_email, desired) = match active {
        Some(a) => (
            a.id.clone(),
            a.email.clone(),
            collect_desired_model_skills(&a.available_models),
        ),
        None => (String::new(), String::new(), Vec::new()),
    };
    let sig = compute_skills_signature(&active_id, &active_email, &desired);
    let stored = fs::read_to_string(skills_sig_path(base)).unwrap_or_default();
    if stored == sig
        && desired.iter().all(|(s, _, _)| {
            skills_dir
                .join(format!("zragy-{}", s))
                .join("SKILL.md")
                .is_file()
        })
    {
        return Ok(false);
    }
    let _ = sync_dynamic_model_skills(base, Some(&skills_dir))?;
    Ok(true)
}
