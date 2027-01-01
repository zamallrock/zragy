// Cross-platform ZRagy diagnostics (Pure Rust std-only, Apache-2.0).

use crate::gemini_client::{
    fetch_graphql_xsrf, fetch_session_meta, is_valid_mode_id, probe_fresh_cookie_readonly,
    probe_models_with_meta, ClientError,
};
use crate::json::{obj, parse_json, JsonValue};
use crate::storage::{
    count_corrupt_account_files, default_user_home, load_accounts, load_config, now_ms,
    pick_ready_account, preview_cache_dir, resolve_plugin_dir,
};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct DoctorCheck {
    pub id: String,
    pub status: &'static str, // "pass" | "warn" | "fail"
    pub summary: String,
}

#[derive(Debug, Clone, Default)]
pub struct ContextAudit {
    pub rules_bytes: usize,
    pub rules_est_tokens: usize,
    pub skills_count: usize,
    pub skills_frontmatter_bytes: usize,
    pub skills_est_tokens: usize,
    pub total_est_tokens: usize,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct DoctorReport {
    pub version: String,
    pub home_dir: String,
    pub plugin_dir: Option<String>,
    pub checks: Vec<DoctorCheck>,
    pub context: ContextAudit,
}

impl DoctorReport {
    pub fn has_failures(&self) -> bool {
        self.checks.iter().any(|c| c.status == "fail")
    }

    pub fn format_markdown(&self) -> String {
        let mut out = format!(
            "**ZRagy Doctor (`v{}`)**\n- Home: `{}`\n- Plugin dir: `{}`\n",
            self.version,
            self.home_dir,
            self.plugin_dir.as_deref().unwrap_or("(not found)")
        );
        for c in &self.checks {
            let tag = match c.status {
                "pass" => "PASS",
                "warn" => "WARN",
                _ => "FAIL",
            };
            out.push_str(&format!("- [{}] `{}`: {}\n", tag, c.id, c.summary));
        }
        out.push_str(&format!(
            "- Context estimate: `~{}` tokens (`rules`: {} B / ~{} tok, `skills`: {} files / {} B / ~{} tok)",
            self.context.total_est_tokens,
            self.context.rules_bytes,
            self.context.rules_est_tokens,
            self.context.skills_count,
            self.context.skills_frontmatter_bytes,
            self.context.skills_est_tokens
        ));
        for issue in &self.context.issues {
            out.push_str(&format!("\n  - {}", issue));
        }
        out
    }

    pub fn to_json_value(&self) -> JsonValue {
        let checks = self
            .checks
            .iter()
            .map(|c| {
                obj(vec![
                    ("id", JsonValue::String(c.id.clone())),
                    ("status", JsonValue::String(c.status.to_string())),
                    ("summary", JsonValue::String(c.summary.clone())),
                ])
            })
            .collect();
        let issues = self
            .context
            .issues
            .iter()
            .map(|s| JsonValue::String(s.clone()))
            .collect();
        obj(vec![
            ("version", JsonValue::String(self.version.clone())),
            ("ok", JsonValue::Bool(!self.has_failures())),
            ("home_dir", JsonValue::String(self.home_dir.clone())),
            (
                "plugin_dir",
                JsonValue::String(self.plugin_dir.clone().unwrap_or_default()),
            ),
            ("checks", JsonValue::Array(checks)),
            (
                "context",
                obj(vec![
                    (
                        "rules_bytes",
                        JsonValue::Number(self.context.rules_bytes as f64),
                    ),
                    (
                        "rules_est_tokens",
                        JsonValue::Number(self.context.rules_est_tokens as f64),
                    ),
                    (
                        "skills_count",
                        JsonValue::Number(self.context.skills_count as f64),
                    ),
                    (
                        "skills_frontmatter_bytes",
                        JsonValue::Number(self.context.skills_frontmatter_bytes as f64),
                    ),
                    (
                        "skills_est_tokens",
                        JsonValue::Number(self.context.skills_est_tokens as f64),
                    ),
                    (
                        "total_est_tokens",
                        JsonValue::Number(self.context.total_est_tokens as f64),
                    ),
                    ("issues", JsonValue::Array(issues)),
                ]),
            ),
        ])
    }
}

fn est_tokens(bytes: usize) -> usize {
    bytes.div_ceil(4)
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{}.exe", name)
    } else {
        name.to_string()
    }
}

#[cfg(unix)]
fn unix_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777)
}

fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        unix_mode(path).map(|m| m & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn parse_skill_frontmatter(raw: &str) -> Option<(String, String)> {
    let normalized = raw.replace("\r\n", "\n");
    let rest = normalized.strip_prefix("---\n")?;
    let end = rest.find("\n---\n").or_else(|| rest.find("\n---"))?;
    let header = &rest[..end];
    let mut name = String::new();
    let mut desc = String::new();
    for line in header.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("name:") {
            name = v.trim().trim_matches('"').trim_matches('\'').to_string();
        } else if let Some(v) = t.strip_prefix("description:") {
            desc = v.trim().trim_matches('"').trim_matches('\'').to_string();
        }
    }
    Some((name, desc))
}

fn extract_command_executable(cmd: &str) -> String {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(quote) = trimmed.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let rest = &trimmed[quote.len_utf8()..];
        if let Some(end) = rest.find(quote) {
            return rest[..end].to_string();
        }
        return rest.to_string();
    }
    let end = trimmed
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(trimmed.len());
    trimmed[..end].to_string()
}

fn is_android_zr_plugin_path(pdir: &Path) -> bool {
    let norm = pdir.to_string_lossy().replace('\\', "/");
    norm.contains("/com.agy.zr/files/.gemini/config/plugins/")
        || norm.contains("/com.agy.zr/files/.agents/plugins/")
}

fn is_win_drive_abs(path_norm: &str) -> bool {
    let b = path_norm.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/'
}

fn strip_outer_matching_quotes(raw: &str) -> &str {
    let t = raw.trim();
    if t.len() >= 2 {
        let bytes = t.as_bytes();
        if (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')
        {
            return &t[1..t.len() - 1];
        }
    }
    t
}

fn has_sh_on_path() -> bool {
    #[cfg(unix)]
    {
        if is_executable(Path::new("/bin/sh")) || is_executable(Path::new("/system/bin/sh")) {
            return true;
        }
    }
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let cand1 = dir.join(exe_name("sh"));
            let cand2 = dir.join("sh");
            if is_executable(&cand1) || is_executable(&cand2) {
                return true;
            }
        }
    }
    false
}

fn has_usable_posix_sh_on_path() -> bool {
    #[cfg(not(windows))]
    {
        has_sh_on_path()
    }
    #[cfg(windows)]
    {
        if let Some(path_var) = env::var_os("PATH") {
            for dir in env::split_paths(&path_var) {
                let d_lc = dir
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                // Reject System32 / WindowsApps stubs (WSL launchers download ELF binaries on Windows).
                if d_lc.contains("/windows/system32") || d_lc.contains("/windowsapps") {
                    continue;
                }
                if dir.join("sh.exe").is_file() || dir.join("sh").is_file() {
                    return true;
                }
            }
        }
        false
    }
}

fn strip_code_spans_and_fences(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_fence = false;
    for line in raw.lines() {
        let lead = line.trim_start();
        if lead.starts_with("```") || lead.starts_with("~~~") {
            in_fence = !in_fence;
            out.push('\n');
            continue;
        }
        if in_fence {
            out.push('\n');
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0usize;
        let mut tick_run = 0usize;
        while i < chars.len() {
            if chars[i] == '`' {
                let mut j = i;
                while j < chars.len() && chars[j] == '`' {
                    j += 1;
                }
                let run = j - i;
                if tick_run == 0 {
                    tick_run = run;
                } else if run == tick_run {
                    tick_run = 0;
                }
                i = j;
                continue;
            }
            if tick_run == 0 {
                out.push(chars[i]);
            }
            i += 1;
        }
        out.push('\n');
    }
    out
}

fn check_relative_md_links(skill_dir: &Path, body: &str, folder: &str, issues: &mut Vec<String>) {
    let scrubbed = strip_code_spans_and_fences(body);
    let mut rest = scrubbed.as_str();
    while let Some(open) = rest.find("](") {
        let after = &rest[open + 2..];
        let mut depth = 0usize;
        let mut close_idx = None;
        for (idx, ch) in after.char_indices() {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                if depth == 0 {
                    close_idx = Some(idx);
                    break;
                }
                depth -= 1;
            }
        }
        let Some(close) = close_idx else {
            break;
        };
        let target = after[..close].trim();
        rest = &after[close + 1..];
        if target.is_empty()
            || target.starts_with("http://")
            || target.starts_with("https://")
            || target.starts_with("file://")
            || target.starts_with('#')
            || target.starts_with("mailto:")
        {
            continue;
        }
        let clean = target.split('#').next().unwrap_or(target).trim();
        let path_only = clean.split_whitespace().next().unwrap_or("").trim();
        if path_only.is_empty() || path_only.contains('`') {
            continue;
        }
        let candidate = skill_dir.join(path_only);
        if !candidate.exists() {
            issues.push(format!("{}: broken relative link `{}`", folder, path_only));
        }
    }
}

fn audit_rules_and_skills(plugin_dir: &Path) -> (ContextAudit, DoctorCheck) {
    let mut audit = ContextAudit::default();

    let rules_path = plugin_dir.join("rules").join("AGENTS.md");
    if rules_path.is_file() {
        match fs::read_to_string(&rules_path) {
            Ok(txt) => {
                audit.rules_bytes = txt.len();
                audit.rules_est_tokens = est_tokens(txt.len());
                if txt.len() > 1600 {
                    audit
                        .issues
                        .push(format!("rules/AGENTS.md exceeds 1600 B ({} B)", txt.len()));
                }
                if txt.contains('\u{2014}') {
                    audit
                        .issues
                        .push("rules/AGENTS.md contains em dash character".to_string());
                }
            }
            Err(e) => audit
                .issues
                .push(format!("rules/AGENTS.md unreadable: {}", e)),
        }
    } else {
        audit.issues.push("rules/AGENTS.md missing".to_string());
    }

    let skills_dir = plugin_dir.join("skills");
    let forbidden = [
        "You are",
        "PROACTIVELY",
        "$ARGUMENTS",
        "Task tool",
        "[Extended thinking:]",
    ];
    if skills_dir.is_dir() {
        let mut entries: Vec<PathBuf> = fs::read_dir(&skills_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        entries.sort();
        for dir in entries {
            let folder = match dir.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };
            if folder.starts_with('.') {
                audit.issues.push(format!(
                    "{}: unexpected hidden directory in skills/",
                    folder
                ));
                continue;
            }
            let md_path = dir.join("SKILL.md");
            if !md_path.is_file() {
                audit.issues.push(format!("{}: missing SKILL.md", folder));
                continue;
            }
            let raw = match fs::read_to_string(&md_path) {
                Ok(s) => s,
                Err(e) => {
                    audit
                        .issues
                        .push(format!("{}: unreadable SKILL.md ({})", folder, e));
                    continue;
                }
            };
            audit.skills_count += 1;
            match parse_skill_frontmatter(&raw) {
                Some((name, desc)) => {
                    audit.skills_frontmatter_bytes += name.len() + desc.len();
                    if name != folder {
                        audit
                            .issues
                            .push(format!("{}: frontmatter name `{}` != folder", folder, name));
                    }
                    let desc_chars = desc.chars().count();
                    if desc.is_empty() {
                        audit.issues.push(format!("{}: empty description", folder));
                    } else if desc_chars > 115 {
                        audit.issues.push(format!(
                            "{}: description too long ({} > 115 chars)",
                            folder, desc_chars
                        ));
                    }
                }
                None => {
                    audit
                        .issues
                        .push(format!("{}: missing YAML frontmatter", folder));
                }
            }
            for bad in &forbidden {
                if raw.contains(bad) {
                    audit
                        .issues
                        .push(format!("{}: contains forbidden token `{}`", folder, bad));
                }
            }
            if raw.contains('\u{2014}') {
                audit
                    .issues
                    .push(format!("{}: contains em dash character", folder));
            }
            if !raw.contains("## Do not use this skill when") {
                audit.issues.push(format!(
                    "{}: missing `## Do not use this skill when`",
                    folder
                ));
            }
            check_relative_md_links(&dir, &raw, &folder, &mut audit.issues);
        }
    } else {
        audit.issues.push("skills/ directory missing".to_string());
    }

    if is_android_zr_plugin_path(plugin_dir) {
        if plugin_dir.join("scripts").exists() {
            audit.issues.push(
                "Android ZR plugin should not contain Desktop scripts/ directory".to_string(),
            );
        }
        for desk_skill in ["zragy-login", "zragy-logout", "zragy-setup"] {
            if plugin_dir.join("skills").join(desk_skill).exists() {
                audit.issues.push(format!(
                    "Android ZR plugin should not contain Desktop skill `{}`",
                    desk_skill
                ));
            }
        }
    }

    audit.skills_est_tokens = est_tokens(audit.skills_frontmatter_bytes);
    audit.total_est_tokens = audit.rules_est_tokens + audit.skills_est_tokens;

    let check = if audit.issues.is_empty() {
        DoctorCheck {
            id: "skills_and_context".to_string(),
            status: "pass",
            summary: format!(
                "{} skills, rules {} B, est ~{} tokens",
                audit.skills_count, audit.rules_bytes, audit.total_est_tokens
            ),
        }
    } else {
        DoctorCheck {
            id: "skills_and_context".to_string(),
            status: "warn",
            summary: format!(
                "{} issue(s): {}",
                audit.issues.len(),
                audit.issues.join("; ")
            ),
        }
    };
    (audit, check)
}

fn check_command_target(plugin_dir: &Path, _base: &Path, cmd: &str) -> Result<String, String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Err("empty command".to_string());
    }
    let exe = extract_command_executable(trimmed);
    if exe.is_empty() {
        return Err("empty executable in command".to_string());
    }
    let exe_norm = exe.replace('\\', "/");
    let norm = trimmed.replace('\\', "/");
    if norm.contains("zragy-run.sh") {
        if is_android_zr_plugin_path(plugin_dir) {
            return Err(
                "Android ZR plugin must use ./bin/zragy-hook (not zragy-run.sh)".to_string(),
            );
        }
        let script = plugin_dir.join("scripts").join("zragy-run.sh");
        if !script.is_file() {
            return Err(format!("missing wrapper script {:?}", script));
        }
        if !norm.contains("zragy-hook") {
            return Err("wrapper command missing `zragy-hook` argument".to_string());
        }
        if exe_norm == "sh" || exe_norm.ends_with("/sh") || exe_norm.ends_with("/sh.exe") {
            if Path::new(&exe).is_absolute() || is_win_drive_abs(&exe_norm) {
                if !is_executable(Path::new(&exe)) {
                    return Err(format!("shell interpreter not executable: `{}`", exe));
                }
            } else if cfg!(windows) {
                if !has_usable_posix_sh_on_path() {
                    return Err(
                        "Windows requires running /zragy-setup (scripts\\zragy-setup.cmd)"
                            .to_string(),
                    );
                }
            } else if !has_sh_on_path() {
                return Err("`sh` interpreter not found on PATH".to_string());
            }
        } else if cfg!(windows) {
            return Err(
                "Windows requires running /zragy-setup (scripts\\zragy-setup.cmd)".to_string(),
            );
        } else if !is_executable(&script) {
            return Err("wrapper script `scripts/zragy-run.sh` is not executable".to_string());
        }
        return Ok(format!("wrapper `{}` resolved", norm));
    }
    let rel = exe_norm.trim_start_matches("./");
    let candidate = if Path::new(&exe).is_absolute() || is_win_drive_abs(&exe_norm) {
        PathBuf::from(&exe)
    } else {
        plugin_dir.join(rel)
    };
    if candidate.is_file() {
        if is_executable(&candidate) {
            return Ok(format!("target `{}` executable", exe));
        }
        return Err(format!("target `{}` is not executable", exe));
    }
    Err(format!("command target missing: `{}`", exe))
}

pub fn run_doctor(
    base: &Path,
    plugin_dir_override: Option<&Path>,
    check_network: bool,
) -> DoctorReport {
    let home_buf = if plugin_dir_override.is_none() {
        default_user_home()
    } else {
        None
    };
    run_doctor_with_home(
        base,
        plugin_dir_override,
        home_buf.as_deref(),
        check_network,
    )
}

pub fn run_doctor_with_home(
    base: &Path,
    plugin_dir_override: Option<&Path>,
    home_override: Option<&Path>,
    check_network: bool,
) -> DoctorReport {
    let mut checks: Vec<DoctorCheck> = Vec::new();
    let plugin_dir = plugin_dir_override
        .map(PathBuf::from)
        .or_else(resolve_plugin_dir);

    // 1. Home dir & sensitive path permissions check
    match fs::symlink_metadata(base) {
        Ok(sm) if sm.file_type().is_symlink() => checks.push(DoctorCheck {
            id: "home_dir".to_string(),
            status: "fail",
            summary: "home_dir is a symlink (refused for security)".to_string(),
        }),
        Ok(sm) if sm.file_type().is_dir() => {
            #[cfg(unix)]
            {
                let mut warns = Vec::new();
                if let Some(m) = unix_mode(base) {
                    if m & 0o077 != 0 {
                        warns.push(format!("root mode {:o}", m));
                    }
                }
                for sub in ["accounts", "relays", "cache", "cache/previews", "profiles"] {
                    let p = base.join(sub);
                    if let Ok(mmeta) = fs::symlink_metadata(&p) {
                        if mmeta.file_type().is_symlink() {
                            warns.push(format!("{} is symlink", sub));
                        } else if mmeta.file_type().is_dir() {
                            if let Some(m) = unix_mode(&p) {
                                if m & 0o077 != 0 {
                                    warns.push(format!("{} mode {:o}", sub, m));
                                }
                            }
                        }
                    }
                }
                let cfg_p = base.join("config.json");
                if cfg_p.is_file() {
                    if let Some(m) = unix_mode(&cfg_p) {
                        if m & 0o077 != 0 {
                            warns.push(format!("config.json mode {:o}", m));
                        }
                    }
                }
                if let Ok(entries) = fs::read_dir(base.join("relays")) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.extension().and_then(|e| e.to_str()) == Some("json") {
                            if let Some(m) = unix_mode(&p) {
                                if m & 0o077 != 0 {
                                    warns.push(format!(
                                        "relays/{} mode {:o}",
                                        p.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                                        m
                                    ));
                                }
                            }
                        }
                    }
                }
                if warns.is_empty() {
                    checks.push(DoctorCheck {
                        id: "home_dir".to_string(),
                        status: "pass",
                        summary: format!(
                            "present (mode {:o}, subdirs/config locked)",
                            unix_mode(base).unwrap_or(0o700)
                        ),
                    });
                } else {
                    checks.push(DoctorCheck {
                        id: "home_dir".to_string(),
                        status: "warn",
                        summary: format!("permissions broader than 700/600: {}", warns.join(", ")),
                    });
                }
            }
            #[cfg(not(unix))]
            checks.push(DoctorCheck {
                id: "home_dir".to_string(),
                status: "pass",
                summary: "present".to_string(),
            });
        }
        _ => checks.push(DoctorCheck {
            id: "home_dir".to_string(),
            status: "warn",
            summary: "directory not initialized yet".to_string(),
        }),
    }

    // 2. Legacy / duplicate install conflict check
    if let Some(home) = home_override {
        let legacy = home
            .join(".gemini")
            .join("antigravity")
            .join("plugins")
            .join("zragy");
        let global_cfg = home
            .join(".gemini")
            .join("config")
            .join("plugins")
            .join("zragy");
        let agents_cfg = home.join(".agents").join("plugins").join("zragy");
        let mut conflicts = Vec::new();
        if legacy.exists() {
            conflicts.push(format!("legacy {}", legacy.display()));
        }
        if global_cfg.is_dir() && agents_cfg.is_dir() {
            let same_target = fs::canonicalize(&global_cfg)
                .ok()
                .zip(fs::canonicalize(&agents_cfg).ok())
                .map(|(a, b)| a == b)
                .unwrap_or(false);
            if !same_target {
                conflicts.push(format!(
                    "duplicate {} and {}",
                    global_cfg.display(),
                    agents_cfg.display()
                ));
            }
        }
        if conflicts.is_empty() {
            checks.push(DoctorCheck {
                id: "legacy_conflict".to_string(),
                status: "pass",
                summary: "no legacy or duplicate plugin directories".to_string(),
            });
        } else {
            checks.push(DoctorCheck {
                id: "legacy_conflict".to_string(),
                status: "warn",
                summary: conflicts.join("; "),
            });
        }
    }

    let mut context = ContextAudit::default();

    // 3-7. Plugin directory checks
    match plugin_dir.as_deref() {
        Some(pdir) if pdir.is_dir() => {
            let mut manifest_ver = env!("CARGO_PKG_VERSION").to_string();
            // 3. plugin.json
            let pj_path = pdir.join("plugin.json");
            match fs::read_to_string(&pj_path)
                .ok()
                .and_then(|s| parse_json(&s).ok())
            {
                Some(pj) => {
                    let pname = pj.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let ver = pj.get("version").and_then(|v| v.as_str()).unwrap_or("");
                    if !ver.is_empty() {
                        manifest_ver = ver.to_string();
                    }
                    if pname != "zragy" {
                        checks.push(DoctorCheck {
                            id: "plugin_manifest".to_string(),
                            status: "fail",
                            summary: format!("plugin.json name `{}` != `zragy`", pname),
                        });
                    } else if ver.is_empty() {
                        checks.push(DoctorCheck {
                            id: "plugin_manifest".to_string(),
                            status: "fail",
                            summary: "plugin.json version is empty".to_string(),
                        });
                    } else if ver == env!("CARGO_PKG_VERSION") {
                        checks.push(DoctorCheck {
                            id: "plugin_manifest".to_string(),
                            status: "pass",
                            summary: format!("version `{}` matches binary", ver),
                        });
                    } else {
                        checks.push(DoctorCheck {
                            id: "plugin_manifest".to_string(),
                            status: "warn",
                            summary: format!(
                                "version `{}` != binary `{}`",
                                ver,
                                env!("CARGO_PKG_VERSION")
                            ),
                        });
                    }
                }
                None => checks.push(DoctorCheck {
                    id: "plugin_manifest".to_string(),
                    status: "fail",
                    summary: "plugin.json missing or invalid JSON".to_string(),
                }),
            }

            // 4. hooks.json
            let hooks_path = pdir.join("hooks.json");
            match fs::read_to_string(&hooks_path)
                .ok()
                .and_then(|s| parse_json(&s).ok())
            {
                Some(hj) => {
                    let pre = hj
                        .get("zragy")
                        .and_then(|z| z.get("PreInvocation"))
                        .and_then(|a| a.as_array())
                        .and_then(|a| a.first());
                    match pre {
                        Some(entry) => {
                            let htype = entry
                                .get("type")
                                .and_then(|v| v.as_str())
                                .unwrap_or("command");
                            let timeout =
                                entry.get("timeout").and_then(|v| v.as_u64()).unwrap_or(0);
                            let cmd = entry.get("command").and_then(|v| v.as_str()).unwrap_or("");
                            if htype != "command" {
                                checks.push(DoctorCheck {
                                    id: "hooks_config".to_string(),
                                    status: "fail",
                                    summary: format!("PreInvocation type `{}` != `command`", htype),
                                });
                            } else if timeout < 180 {
                                checks.push(DoctorCheck {
                                    id: "hooks_config".to_string(),
                                    status: "fail",
                                    summary: format!("PreInvocation timeout {} < 180", timeout),
                                });
                            } else {
                                match check_command_target(pdir, base, cmd) {
                                    Ok(msg) => checks.push(DoctorCheck {
                                        id: "hooks_config".to_string(),
                                        status: "pass",
                                        summary: format!("timeout={}s, {}", timeout, msg),
                                    }),
                                    Err(msg) => checks.push(DoctorCheck {
                                        id: "hooks_config".to_string(),
                                        status: "fail",
                                        summary: msg,
                                    }),
                                }
                            }
                        }
                        None => checks.push(DoctorCheck {
                            id: "hooks_config".to_string(),
                            status: "fail",
                            summary: "zragy.PreInvocation[0] missing".to_string(),
                        }),
                    }
                }
                None => checks.push(DoctorCheck {
                    id: "hooks_config".to_string(),
                    status: "fail",
                    summary: "hooks.json missing or invalid JSON".to_string(),
                }),
            }

            // 5. mcp_config.json (never split `command` on spaces; JSON field is a single executable path)
            let mcp_path = pdir.join("mcp_config.json");
            match fs::read_to_string(&mcp_path)
                .ok()
                .and_then(|s| parse_json(&s).ok())
            {
                Some(mj) => {
                    let srv = mj.get("mcpServers").and_then(|s| s.get("zragy"));
                    let cmd = srv
                        .and_then(|z| z.get("command"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let args_joined = srv
                        .and_then(|z| z.get("args"))
                        .and_then(|a| a.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();
                    let cmd_trimmed = strip_outer_matching_quotes(cmd);
                    if cmd_trimmed.is_empty() {
                        checks.push(DoctorCheck {
                            id: "mcp_config".to_string(),
                            status: "fail",
                            summary: "mcpServers.zragy.command missing".to_string(),
                        });
                    } else {
                        let cmd_norm = cmd_trimmed.replace('\\', "/");
                        let args_norm = args_joined.replace('\\', "/");
                        let is_sh = cmd_norm == "sh"
                            || cmd_norm.ends_with("/sh")
                            || cmd_norm.ends_with("/sh.exe");
                        if is_sh {
                            let shell_ok = if Path::new(cmd_trimmed).is_absolute()
                                || is_win_drive_abs(&cmd_norm)
                            {
                                is_executable(Path::new(cmd_trimmed))
                            } else if cfg!(windows) {
                                has_usable_posix_sh_on_path()
                            } else {
                                has_sh_on_path()
                            };
                            if !shell_ok {
                                let msg = if cfg!(windows) {
                                    "Windows requires running /zragy-setup (scripts\\zragy-setup.cmd)".to_string()
                                } else {
                                    format!(
                                        "MCP shell interpreter missing or not executable: `{}`",
                                        cmd_trimmed
                                    )
                                };
                                checks.push(DoctorCheck {
                                    id: "mcp_config".to_string(),
                                    status: "fail",
                                    summary: msg,
                                });
                            } else if is_android_zr_plugin_path(pdir)
                                && args_norm.contains("zragy-run.sh")
                            {
                                checks.push(DoctorCheck {
                                    id: "mcp_config".to_string(),
                                    status: "fail",
                                    summary: "Android ZR plugin MCP must not invoke zragy-run.sh"
                                        .to_string(),
                                });
                            } else {
                                let refs_zragy = args_norm.contains("zragy-run.sh")
                                    || args_norm.contains("zragy-mcp");
                                let has_wrapper = args_norm.contains("zragy-run.sh")
                                    && pdir.join("scripts").join("zragy-run.sh").is_file();
                                let has_bundled =
                                    is_executable(&pdir.join("bin").join(exe_name("zragy-mcp")));
                                let has_cached =
                                    is_executable(&base.join("bin").join(exe_name("zragy-mcp")));
                                if refs_zragy && (has_wrapper || has_bundled || has_cached) {
                                    checks.push(DoctorCheck {
                                        id: "mcp_config".to_string(),
                                        status: "pass",
                                        summary: format!("command `{}` resolved", cmd_trimmed),
                                    });
                                } else {
                                    checks.push(DoctorCheck {
                                        id: "mcp_config".to_string(),
                                        status: "fail",
                                        summary: format!(
                                            "MCP shell args target missing or invalid for `{}`",
                                            cmd_trimmed
                                        ),
                                    });
                                }
                            }
                        } else {
                            let candidate = if Path::new(cmd_trimmed).is_absolute()
                                || is_win_drive_abs(&cmd_norm)
                            {
                                PathBuf::from(cmd_trimmed)
                            } else {
                                pdir.join(cmd_norm.trim_start_matches("./"))
                            };
                            if candidate.is_file() && is_executable(&candidate) {
                                checks.push(DoctorCheck {
                                    id: "mcp_config".to_string(),
                                    status: "pass",
                                    summary: format!("command `{}` executable", cmd_trimmed),
                                });
                            } else if candidate.is_file() {
                                checks.push(DoctorCheck {
                                    id: "mcp_config".to_string(),
                                    status: "fail",
                                    summary: format!("command `{}` is not executable", cmd_trimmed),
                                });
                            } else {
                                checks.push(DoctorCheck {
                                    id: "mcp_config".to_string(),
                                    status: "fail",
                                    summary: format!("command target missing: `{}`", cmd_trimmed),
                                });
                            }
                        }
                    }
                }
                None => checks.push(DoctorCheck {
                    id: "mcp_config".to_string(),
                    status: "fail",
                    summary: "mcp_config.json missing or invalid JSON".to_string(),
                }),
            }

            // 6. Binaries check (skip empty plugin bin/ dir so Desktop cache bin/ is checked accurately)
            let bundled_bin = pdir.join("bin");
            let bundled_non_empty = bundled_bin.is_dir()
                && fs::read_dir(&bundled_bin)
                    .map(|mut it| it.next().is_some())
                    .unwrap_or(false);
            let cached_bin = base.join("bin");
            let cached_non_empty = cached_bin.is_dir()
                && fs::read_dir(&cached_bin)
                    .map(|mut it| it.next().is_some())
                    .unwrap_or(false);
            let (bin_root, is_cached_root) = if bundled_non_empty {
                (Some(bundled_bin), false)
            } else if cached_non_empty {
                (Some(cached_bin), true)
            } else {
                (None, false)
            };
            if let Some(bdir) = bin_root {
                let mut bad = Vec::new();
                for name in ["zragy", "zragy-hook", "zragy-mcp"] {
                    let target = bdir.join(exe_name(name));
                    if !target.is_file() {
                        bad.push(format!("missing {}", name));
                    } else if !is_executable(&target) {
                        bad.push(format!("not executable {}", name));
                    }
                }
                if !bad.is_empty() {
                    checks.push(DoctorCheck {
                        id: "binaries".to_string(),
                        status: "fail",
                        summary: bad.join(", "),
                    });
                } else if is_cached_root {
                    let ver_file = bdir.join(".version");
                    let cached_ver = fs::read_to_string(&ver_file)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if !cached_ver.is_empty() && cached_ver != manifest_ver {
                        checks.push(DoctorCheck {
                            id: "binaries".to_string(),
                            status: "warn",
                            summary: format!(
                                "cached binaries version `{}` != plugin `{}`",
                                cached_ver, manifest_ver
                            ),
                        });
                    } else {
                        checks.push(DoctorCheck {
                            id: "binaries".to_string(),
                            status: "pass",
                            summary: format!("3/3 binaries ready in `{}`", bdir.display()),
                        });
                    }
                } else {
                    checks.push(DoctorCheck {
                        id: "binaries".to_string(),
                        status: "pass",
                        summary: format!("3/3 binaries ready in `{}`", bdir.display()),
                    });
                }
            } else if pdir.join("scripts").join("zragy-run.sh").is_file() {
                if is_android_zr_plugin_path(pdir) {
                    checks.push(DoctorCheck {
                        id: "binaries".to_string(),
                        status: "fail",
                        summary: "Android ZR plugin missing bundled bin/ binaries".to_string(),
                    });
                } else {
                    checks.push(DoctorCheck {
                        id: "binaries".to_string(),
                        status: "pass",
                        summary: "bootstrap wrapper `scripts/zragy-run.sh` present (run /zragy-setup to pre-install)".to_string(),
                    });
                }
            } else {
                checks.push(DoctorCheck {
                    id: "binaries".to_string(),
                    status: "fail",
                    summary: "no bin/ directory or bootstrap wrapper found".to_string(),
                });
            }

            // 7. Skills & context budget audit
            let (audit, ctx_check) = audit_rules_and_skills(pdir);
            context = audit;
            checks.push(ctx_check);
        }
        _ => checks.push(DoctorCheck {
            id: "plugin_dir".to_string(),
            status: "fail",
            summary: "ZRagy plugin directory not found".to_string(),
        }),
    }

    // 8. Accounts & preview cache (never prints cookies)
    let cfg = load_config(base);
    let accounts = load_accounts(base);
    let corrupt_accounts = count_corrupt_account_files(base);
    let now = now_ms();
    let ready_count = accounts
        .iter()
        .filter(|a| a.cooldown_until_ms <= now && !a.cookie.is_empty())
        .count();
    let cooldown_count = accounts
        .iter()
        .filter(|a| a.cooldown_until_ms > now)
        .count();
    let dangling_active = !cfg.active_account_id.is_empty()
        && !accounts.iter().any(|a| a.id == cfg.active_account_id);
    let perm_warns: Vec<String> = {
        #[cfg(unix)]
        {
            let mut warns = Vec::new();
            let acc_dir = base.join("accounts");
            if let Ok(dm) = fs::symlink_metadata(&acc_dir) {
                if dm.file_type().is_symlink() {
                    warns.push("accounts dir is symlink".to_string());
                } else if dm.file_type().is_dir() {
                    if let Some(m) = unix_mode(&acc_dir) {
                        if m & 0o077 != 0 {
                            warns.push(format!("accounts/ mode {:o}", m));
                        }
                    }
                }
            }
            if let Ok(entries) = fs::read_dir(&acc_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("json") {
                        if let Some(m) = unix_mode(&p) {
                            if m & 0o077 != 0 {
                                warns.push(format!(
                                    "{} mode {:o}",
                                    p.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                                    m
                                ));
                            }
                        }
                    }
                }
            }
            warns
        }
        #[cfg(not(unix))]
        {
            Vec::new()
        }
    };
    let cache_dir = preview_cache_dir(base);
    let cache_count = fs::read_dir(&cache_dir)
        .map(|it| it.flatten().filter(|e| e.path().is_file()).count())
        .unwrap_or(0);
    let acc_status = if accounts.is_empty()
        || ready_count == 0
        || corrupt_accounts > 0
        || dangling_active
        || !perm_warns.is_empty()
        || cache_count > 40
    {
        "warn"
    } else {
        "pass"
    };
    let mut acc_summary = format!(
        "{} total ({} ready, {} cooldown_429), cache {} / 40",
        accounts.len(),
        ready_count,
        cooldown_count,
        cache_count
    );
    if corrupt_accounts > 0 {
        acc_summary.push_str(&format!("; {} corrupt account file(s)", corrupt_accounts));
    }
    if dangling_active {
        acc_summary.push_str("; active_account_id missing from accounts/");
    }
    if !perm_warns.is_empty() {
        acc_summary.push_str(&format!("; perms: {}", perm_warns.join(", ")));
    }
    checks.push(DoctorCheck {
        id: "accounts".to_string(),
        status: acc_status,
        summary: acc_summary,
    });

    // 9. Optional live read-only network & schema probe (never mutates accounts/*.json on disk)
    if check_network {
        let active_idx = accounts
            .iter()
            .position(|a| {
                a.id == cfg.active_account_id && a.cooldown_until_ms <= now && !a.cookie.is_empty()
            })
            .or_else(|| {
                accounts
                    .iter()
                    .position(|a| a.cooldown_until_ms <= now && !a.cookie.is_empty())
            });
        if let Some(idx) = active_idx {
            let primary_skipped =
                !cfg.active_account_id.is_empty() && accounts[idx].id != cfg.active_account_id;
            let mut probe_cookie = accounts[idx].cookie.clone();
            let mut meta_res = fetch_session_meta(&probe_cookie);
            if matches!(meta_res, Err(ClientError::AuthExpired(_))) {
                if let Some(fresh) = probe_fresh_cookie_readonly(&probe_cookie) {
                    probe_cookie = fresh;
                    meta_res = fetch_session_meta(&probe_cookie);
                }
            }
            match meta_res {
                Ok(meta) => {
                    let lbl = if !meta.email.is_empty() {
                        meta.email.as_str()
                    } else if !accounts[idx].email.is_empty() {
                        accounts[idx].email.as_str()
                    } else {
                        accounts[idx].id.as_str()
                    };
                    let mut net_notes = Vec::new();
                    let mut net_warn = false;
                    if primary_skipped {
                        net_warn = true;
                        net_notes.push("active account unavailable, probed backup");
                    }
                    if meta.build_label.is_empty() || meta.session_id.is_empty() {
                        net_warn = true;
                        net_notes.push("missing cfb2h/FdrFJe session metadata");
                    }
                    let net_summary = if net_notes.is_empty() {
                        format!(
                            "authenticated as `{}` (agent_supported={}, read-only)",
                            lbl, meta.agent_supported
                        )
                    } else {
                        format!(
                            "authenticated as `{}` (agent_supported={}, read-only; {})",
                            lbl,
                            meta.agent_supported,
                            net_notes.join("; ")
                        )
                    };
                    checks.push(DoctorCheck {
                        id: "network".to_string(),
                        status: if net_warn { "warn" } else { "pass" },
                        summary: net_summary,
                    });

                    let xsrf_err = if meta.agent_supported {
                        fetch_graphql_xsrf(&probe_cookie).err()
                    } else {
                        None
                    };
                    match probe_models_with_meta(&probe_cookie, &meta) {
                        Ok(models) => {
                            let all_valid = !models.is_empty()
                                && models.iter().all(|m| {
                                    is_valid_mode_id(&m.mode_id)
                                        && !m.slug.is_empty()
                                        && !m.display_name.is_empty()
                                });
                            if all_valid {
                                let slugs_csv = models
                                    .iter()
                                    .map(|m| m.slug.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                let mut schema_warns = Vec::new();
                                if let Some(ref xe) = xsrf_err {
                                    schema_warns.push(format!("graphql/xsrfToken failed: {}", xe));
                                }
                                if models.iter().any(|m| m.slug == m.mode_id) {
                                    schema_warns.push(
                                        "non-ASCII display name fell back to hex slug".to_string(),
                                    );
                                }
                                if models.iter().all(|m| m.mode_category == 0) {
                                    schema_warns.push(
                                        "mode_category missing (0) on all models".to_string(),
                                    );
                                }
                                let probe_kind = if meta.agent_supported && xsrf_err.is_none() {
                                    "otAQ7b + xsrf"
                                } else {
                                    "otAQ7b"
                                };
                                let summary = if schema_warns.is_empty() {
                                    format!(
                                        "{} read-only schema OK ({} models: {}; 0 chat turns sent)",
                                        probe_kind,
                                        models.len(),
                                        slugs_csv
                                    )
                                } else {
                                    format!(
                                        "{} read-only schema WARN ({} models: {}; {}; 0 chat turns sent)",
                                        probe_kind,
                                        models.len(),
                                        slugs_csv,
                                        schema_warns.join("; ")
                                    )
                                };
                                checks.push(DoctorCheck {
                                    id: "network_schema".to_string(),
                                    status: if schema_warns.is_empty() {
                                        "pass"
                                    } else {
                                        "warn"
                                    },
                                    summary,
                                });
                            } else {
                                checks.push(DoctorCheck {
                                    id: "network_schema".to_string(),
                                    status: "fail",
                                    summary: "otAQ7b returned 0 valid models (possible upstream schema change)".to_string(),
                                });
                            }
                        }
                        Err(e) => checks.push(DoctorCheck {
                            id: "network_schema".to_string(),
                            status: "fail",
                            summary: format!("otAQ7b schema probe failed: {}", e),
                        }),
                    }
                }
                Err(e) => checks.push(DoctorCheck {
                    id: "network".to_string(),
                    status: "fail",
                    summary: format!("live check failed: {}", e),
                }),
            }
        } else if pick_ready_account(&accounts, &cfg.active_account_id, now).is_none() {
            checks.push(DoctorCheck {
                id: "network".to_string(),
                status: "warn",
                summary: "skipped (no ready account connected)".to_string(),
            });
        }
    }

    DoctorReport {
        version: env!("CARGO_PKG_VERSION").to_string(),
        home_dir: base.display().to_string(),
        plugin_dir: plugin_dir.map(|p| p.display().to_string()),
        checks,
        context,
    }
}
