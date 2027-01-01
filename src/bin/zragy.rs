// ZRagy CLI (Pure Rust std-only, Apache-2.0).

use std::env;
use std::fs;
use std::process;
use zragy::desktop_login::{desktop_browser_login, import_cookies_and_sync};
use zragy::doctor::run_doctor;
use zragy::gemini_client::{
    ensure_fresh_account_cookie, is_gemini_generic_error_reply, list_remote_chats,
    looks_like_image_request_with_media, pick_model, poll_and_download_video_to, read_remote_chat,
    send_chat_auto, start_video_generation, sync_models, ClientError, FEATURE_MODE_NANO_BANANA,
};
use zragy::storage::{
    account_id_from_email, account_matches_target, current_day_key, load_accounts, load_config,
    load_relay, now_ms, parse_netscape_cookies_txt, pick_ready_account, preview_cache_dir,
    record_usage, remove_account, remove_all_accounts, save_account, save_config,
    save_preview_media_to_gallery_in, sync_dynamic_model_skills, zragy_home, Account,
};

fn usage() {
    eprintln!(
        "zragy {} (Pure Rust)\n\
         Usage:\n\
           zragy version\n\
           zragy status\n\
           zragy doctor [--network] [--json]\n\
           zragy login [--timeout <secs>] [--cookies <path>] [--email <email>]\n\
           zragy logout [<email_or_id>|all]\n\
           zragy sync\n\
           zragy refresh-cookies\n\
           zragy sync-skills\n\
           zragy chat [--file <path>]... [--effort <level>] [--app] <prompt>\n\
           zragy banana [--file <path>]... <prompt>\n\
           zragy veo [--file <path>]... [--wait <secs>] <prompt>\n\
           zragy veo-fetch <c_xxx> [--wait <secs>]\n\
           zragy save <session_key|latest> [1..N|all]\n\
           zragy history [list|read <c_xxx>]\n\
           zragy config set default-relay <true|false>\n\
           zragy config set default-model <model>\n\
           zragy account list\n\
           zragy account use <id_or_email>\n\
           zragy account remove <id_or_email>\n\
           zragy account import-cookies <path> [--email <email>]",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        process::exit(2);
    }
    let base = zragy_home();

    match args[0].as_str() {
        "logout" => {
            let target = args.get(1).map(|s| s.trim()).unwrap_or("");
            if target.eq_ignore_ascii_case("all") {
                match remove_all_accounts(&base) {
                    Ok(removed) => {
                        let _ = sync_dynamic_model_skills(&base, None);
                        if removed.is_empty() {
                            println!("No accounts signed in.");
                        } else {
                            println!("logged out all ({}): {}", removed.len(), removed.join(", "));
                        }
                    }
                    Err(e) => {
                        eprintln!("logout failed: {}", e);
                        process::exit(1);
                    }
                }
            } else {
                let accounts = load_accounts(&base);
                let cfg = load_config(&base);
                let now = now_ms();
                let picked = if target.is_empty() {
                    pick_ready_account(&accounts, &cfg.active_account_id, now)
                        .or_else(|| accounts.iter().find(|a| a.id == cfg.active_account_id))
                        .or_else(|| accounts.first())
                } else {
                    accounts.iter().find(|a| account_matches_target(a, target))
                };
                let acc = match picked {
                    Some(a) => a.clone(),
                    None => {
                        if target.is_empty() {
                            println!("No accounts signed in.");
                            return;
                        } else {
                            eprintln!("Account not found: {}", target);
                            process::exit(1);
                        }
                    }
                };
                match remove_account(&base, &acc.id) {
                    Ok(_) => {
                        let _ = sync_dynamic_model_skills(&base, None);
                        let label = if acc.email.is_empty() {
                            &acc.id
                        } else {
                            &acc.email
                        };
                        let remaining = load_accounts(&base);
                        if let Some(next) = remaining.first() {
                            let next_label = if next.email.is_empty() {
                                &next.id
                            } else {
                                &next.email
                            };
                            println!("logged out: {} (active now: {})", label, next_label);
                        } else {
                            println!("logged out: {} (no remaining accounts)", label);
                        }
                    }
                    Err(e) => {
                        eprintln!("logout failed: {}", e);
                        process::exit(1);
                    }
                }
            }
        }
        "version" | "--version" | "-V" => {
            println!("zragy {}", env!("CARGO_PKG_VERSION"));
        }
        "status" => {
            let cfg = load_config(&base);
            let accounts = load_accounts(&base);
            let now = now_ms();
            let active = pick_ready_account(&accounts, &cfg.active_account_id, now);
            println!("home: {}", base.display());
            println!("default_model: {}", cfg.default_model);
            println!("default_relay: {}", cfg.default_relay);
            println!("accounts: {}", accounts.len());
            if let Some(a) = active {
                println!(
                    "active: {} (models={}, agent_supported={}, requests_today={})",
                    if a.email.is_empty() { &a.id } else { &a.email },
                    a.available_models.len(),
                    a.agent_supported,
                    a.requests_today
                );
            } else {
                println!("active: (none)");
            }
        }
        "doctor" => {
            let check_network = args.iter().skip(1).any(|a| a == "--network");
            let as_json = args.iter().skip(1).any(|a| a == "--json");
            let report = run_doctor(&base, None, check_network);
            if as_json {
                println!("{}", report.to_json_value().to_json_pretty());
            } else {
                println!("{}", report.format_markdown());
            }
            if report.has_failures() {
                process::exit(1);
            }
        }
        "login" => {
            let mut timeout_secs: u64 = 240;
            let mut cookies_path = String::new();
            let mut email = String::new();
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--timeout" if i + 1 < args.len() => {
                        timeout_secs = args[i + 1].parse().unwrap_or(240);
                        i += 2;
                    }
                    "--cookies" if i + 1 < args.len() => {
                        cookies_path = args[i + 1].clone();
                        i += 2;
                    }
                    "--email" if i + 1 < args.len() => {
                        email = args[i + 1].trim().to_ascii_lowercase();
                        i += 2;
                    }
                    other => {
                        if cookies_path.is_empty() && !other.starts_with('-') {
                            cookies_path = other.to_string();
                        }
                        i += 1;
                    }
                }
            }
            let res = if !cookies_path.is_empty() {
                let email_opt = if email.is_empty() {
                    None
                } else {
                    Some(email.as_str())
                };
                import_cookies_and_sync(&base, &cookies_path, email_opt)
            } else {
                desktop_browser_login(&base, timeout_secs)
            };
            match res {
                Ok(outcome) => {
                    println!(
                        "logged_in: {} (id={}, models={}, skills={}, method={})",
                        outcome.email,
                        outcome.account_id,
                        outcome.models_count,
                        outcome.skills_synced,
                        outcome.method
                    );
                }
                Err(e) => {
                    eprintln!("login failed: {}", e);
                    process::exit(1);
                }
            }
        }
        "sync" => {
            let mut accounts = load_accounts(&base);
            if accounts.is_empty() {
                eprintln!("No accounts connected.");
                process::exit(1);
            }
            let mut ok = 0usize;
            for acc in accounts.iter_mut() {
                let _ = ensure_fresh_account_cookie(&base, acc, false);
                let mut sync_res = sync_models(&acc.cookie);
                if matches!(sync_res, Err(ClientError::AuthExpired(_)))
                    && ensure_fresh_account_cookie(&base, acc, true)
                {
                    sync_res = sync_models(&acc.cookie);
                }
                match sync_res {
                    Ok((meta, models)) => {
                        if acc.email.is_empty() && !meta.email.is_empty() {
                            acc.email = meta.email;
                        }
                        acc.agent_supported = meta.agent_supported;
                        if !meta.locale.is_empty() {
                            acc.locale = meta.locale;
                        }
                        if !models.is_empty() {
                            acc.available_models = models;
                        }
                        if let Err(e) = save_account(&base, acc) {
                            eprintln!("save error {}: {}", acc.id, e);
                            continue;
                        }
                        println!(
                            "synced {} (models={}, agent_supported={})",
                            if acc.email.is_empty() {
                                &acc.id
                            } else {
                                &acc.email
                            },
                            acc.available_models.len(),
                            acc.agent_supported
                        );
                        ok += 1;
                    }
                    Err(e) => {
                        eprintln!("sync failed {}: {}", acc.id, e);
                    }
                }
            }
            if ok == 0 {
                process::exit(1);
            }
            match sync_dynamic_model_skills(&base, None) {
                Ok(n) => println!("synced_skills: {}", n),
                Err(e) => eprintln!("sync_skills warning: {}", e),
            }
        }
        "refresh-cookies" => {
            let mut accounts = load_accounts(&base);
            if accounts.is_empty() {
                eprintln!("No accounts connected.");
                process::exit(1);
            }
            let mut ok = 0usize;
            for acc in accounts.iter_mut() {
                let changed = ensure_fresh_account_cookie(&base, acc, true);
                let label = if acc.email.is_empty() {
                    &acc.id
                } else {
                    &acc.email
                };
                if acc.last_cookie_refresh_ms > 0 {
                    println!("refreshed {} (updated={})", label, changed);
                    ok += 1;
                } else {
                    eprintln!("refresh failed {}", label);
                }
            }
            if ok == 0 {
                process::exit(1);
            }
        }
        "sync-skills" => match sync_dynamic_model_skills(&base, None) {
            Ok(n) => println!("synced_skills: {}", n),
            Err(e) => {
                eprintln!("sync_skills failed: {}", e);
                process::exit(1);
            }
        },
        "config" => {
            if args.len() < 4 || args[1] != "set" {
                usage();
                process::exit(2);
            }
            let mut cfg = load_config(&base);
            match args[2].as_str() {
                "default-relay" => {
                    cfg.default_relay = matches!(args[3].as_str(), "true" | "1" | "on" | "yes");
                }
                "default-model" => {
                    cfg.default_model = args[3].clone();
                }
                other => {
                    eprintln!("Unknown config key: {}", other);
                    process::exit(2);
                }
            }
            if let Err(e) = save_config(&base, &cfg) {
                eprintln!("Failed to save config: {}", e);
                process::exit(1);
            }
            println!("ok");
        }
        "account" => {
            let sub = args.get(1).map(|s| s.as_str()).unwrap_or("list");
            match sub {
                "list" => {
                    let cfg = load_config(&base);
                    let accounts = load_accounts(&base);
                    let now = now_ms();
                    if accounts.is_empty() {
                        println!("(no accounts)");
                        return;
                    }
                    for a in accounts {
                        let status = if a.cooldown_until_ms > now {
                            "cooldown_429"
                        } else if a.id == cfg.active_account_id {
                            "active"
                        } else {
                            "ready"
                        };
                        let label = if a.email.is_empty() { &a.id } else { &a.email };
                        println!(
                            "{} | id={} | status={} | models={} | agent={} | req_today={}",
                            label,
                            a.id,
                            status,
                            a.available_models.len(),
                            a.agent_supported,
                            a.requests_today
                        );
                    }
                }
                "use" => {
                    let target = match args.get(2) {
                        Some(t) if !t.trim().is_empty() => t.trim(),
                        _ => {
                            usage();
                            process::exit(2);
                        }
                    };
                    let accounts = load_accounts(&base);
                    let found = accounts.iter().find(|a| account_matches_target(a, target));
                    match found {
                        Some(acc) => {
                            let mut cfg = load_config(&base);
                            cfg.active_account_id = acc.id.clone();
                            if let Err(e) = save_config(&base, &cfg) {
                                eprintln!("save config failed: {}", e);
                                process::exit(1);
                            }
                            let _ = sync_dynamic_model_skills(&base, None);
                            let label = if acc.email.is_empty() {
                                &acc.id
                            } else {
                                &acc.email
                            };
                            println!("active: {}", label);
                        }
                        None => {
                            eprintln!("Account not found: {}", target);
                            process::exit(1);
                        }
                    }
                }
                "remove" => {
                    let target = match args.get(2) {
                        Some(t) => t,
                        None => {
                            usage();
                            process::exit(2);
                        }
                    };
                    match remove_account(&base, target) {
                        Ok(true) => {
                            let _ = sync_dynamic_model_skills(&base, None);
                            println!("removed: {}", target);
                        }
                        Ok(false) => {
                            eprintln!("Account not found: {}", target);
                            process::exit(1);
                        }
                        Err(e) => {
                            eprintln!("remove failed: {}", e);
                            process::exit(1);
                        }
                    }
                }
                "import-cookies" => {
                    let path = match args.get(2) {
                        Some(p) => p,
                        None => {
                            usage();
                            process::exit(2);
                        }
                    };
                    let mut email = String::new();
                    let mut i = 3;
                    while i < args.len() {
                        if args[i] == "--email" && i + 1 < args.len() {
                            email = args[i + 1].trim().to_ascii_lowercase();
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                    const MAX_COOKIES_BYTES: u64 = 2 * 1024 * 1024;
                    let raw = match fs::symlink_metadata(path).and_then(|m| {
                        if m.file_type().is_symlink() || !m.file_type().is_file() {
                            return Err(std::io::Error::other("non-regular cookies file"));
                        }
                        if m.len() > MAX_COOKIES_BYTES {
                            return Err(std::io::Error::other("cookies file exceeds 2 MiB limit"));
                        }
                        let mut s = String::new();
                        let f = fs::File::open(path)?;
                        std::io::Read::read_to_string(
                            &mut std::io::Read::take(f, MAX_COOKIES_BYTES + 1),
                            &mut s,
                        )?;
                        if s.len() as u64 > MAX_COOKIES_BYTES {
                            return Err(std::io::Error::other("cookies file exceeds 2 MiB limit"));
                        }
                        Ok(s)
                    }) {
                        Ok(s) => s,
                        Err(e) => {
                            eprintln!("Failed to read {}: {}", path, e);
                            process::exit(1);
                        }
                    };
                    let cookie = match parse_netscape_cookies_txt(&raw) {
                        Ok(c) => c,
                        Err(e) => {
                            eprintln!("Invalid cookies.txt: {}", e);
                            process::exit(1);
                        }
                    };
                    let id = if !email.is_empty() {
                        account_id_from_email(&email)
                    } else {
                        account_id_from_email(&cookie)
                    };
                    let acc = Account {
                        id: id.clone(),
                        email: email.clone(),
                        cookie,
                        available_models: Vec::new(),
                        active_mode_id: String::new(),
                        cooldown_until_ms: 0,
                        requests_today: 0,
                        chars_sent_today: 0,
                        chars_recv_today: 0,
                        day_key: current_day_key(),
                        last_cookie_refresh_ms: 0,
                        agent_supported: false,
                        graphql_xsrf: String::new(),
                        locale: String::new(),
                    };
                    if let Err(e) = save_account(&base, &acc) {
                        eprintln!("Failed to save account: {}", e);
                        process::exit(1);
                    }
                    let mut cfg = load_config(&base);
                    if cfg.active_account_id.is_empty() {
                        cfg.active_account_id = id.clone();
                        let _ = save_config(&base, &cfg);
                    }
                    println!(
                        "imported: {} (id={})",
                        if email.is_empty() { &id } else { &email },
                        id
                    );
                }
                _ => {
                    usage();
                    process::exit(2);
                }
            }
        }
        "chat" | "banana" | "image" => {
            let is_banana = args[0] == "banana" || args[0] == "image";
            if args.len() < 2 {
                usage();
                process::exit(2);
            }
            let mut files = Vec::new();
            let mut prompt_parts = Vec::new();
            let mut effort = String::from("auto");
            let mut transport = String::from("auto");
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--file" && i + 1 < args.len() {
                    files.push(args[i + 1].clone());
                    i += 2;
                } else if args[i] == "--effort" && i + 1 < args.len() {
                    effort = args[i + 1].clone();
                    i += 2;
                } else if args[i] == "--app" {
                    transport = String::from("app");
                    i += 1;
                } else if args[i] == "--agent" {
                    transport = String::from("agent");
                    i += 1;
                } else {
                    prompt_parts.push(args[i].clone());
                    i += 1;
                }
            }
            let prompt = prompt_parts.join(" ");
            if prompt.trim().is_empty() {
                usage();
                process::exit(2);
            }
            let cfg = load_config(&base);
            let mut accounts = load_accounts(&base);
            let now = now_ms();
            let pos = accounts
                .iter()
                .position(|a| {
                    a.id == cfg.active_account_id
                        && a.cooldown_until_ms <= now
                        && !a.cookie.is_empty()
                })
                .or_else(|| {
                    accounts
                        .iter()
                        .position(|a| a.cooldown_until_ms <= now && !a.cookie.is_empty())
                });
            let idx = match pos {
                Some(i) => i,
                None => {
                    eprintln!("No ready Gemini Web account available.");
                    process::exit(1);
                }
            };
            let picked = if is_banana {
                None
            } else {
                pick_model(&accounts[idx].available_models, &cfg.default_model)
            };
            let model_id = picked.map(|m| m.mode_id.clone()).unwrap_or_default();
            let mode_cat = picked.map(|m| m.mode_category).unwrap_or(0);
            let fm = if is_banana {
                Some(FEATURE_MODE_NANO_BANANA)
            } else {
                None
            };
            match send_chat_auto(
                &base,
                &mut accounts[idx],
                &prompt,
                &model_id,
                mode_cat,
                &effort,
                "",
                "",
                "",
                "",
                &files,
                fm,
                &transport,
            ) {
                Ok((mut reply, used)) => {
                    if fm.is_none()
                        && reply.images.is_empty()
                        && is_gemini_generic_error_reply(&reply.text)
                    {
                        if looks_like_image_request_with_media(&prompt, !files.is_empty()) {
                            if let Ok((r2, _)) = send_chat_auto(
                                &base,
                                &mut accounts[idx],
                                &prompt,
                                &model_id,
                                mode_cat,
                                &effort,
                                "",
                                "",
                                "",
                                "",
                                &files,
                                Some(FEATURE_MODE_NANO_BANANA),
                                "app",
                            ) {
                                if !r2.images.is_empty() || !is_gemini_generic_error_reply(&r2.text)
                                {
                                    reply = r2;
                                }
                            }
                        } else if used == "agent" || !files.is_empty() {
                            if let Ok((r2, _)) = send_chat_auto(
                                &base,
                                &mut accounts[idx],
                                &prompt,
                                "",
                                0,
                                &effort,
                                "",
                                "",
                                "",
                                "",
                                &files,
                                None,
                                "app",
                            ) {
                                if !is_gemini_generic_error_reply(&r2.text) {
                                    reply = r2;
                                }
                            }
                        }
                    }
                    let _ = record_usage(&base, &mut accounts[idx], prompt.len(), reply.text.len());
                    println!("{}", reply.text);
                    for img in &reply.images {
                        if let Some(ref sp) = img.saved_path {
                            println!("preview_image: {}", sp);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("{}", e);
                    process::exit(1);
                }
            }
        }
        "veo" | "video" => {
            let mut files = Vec::new();
            let mut wait_secs: u64 = 180;
            let mut prompt_parts = Vec::new();
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--file" && i + 1 < args.len() {
                    files.push(args[i + 1].clone());
                    i += 2;
                } else if args[i] == "--wait" && i + 1 < args.len() {
                    wait_secs = args[i + 1].parse::<u64>().unwrap_or(180).min(600);
                    i += 2;
                } else {
                    prompt_parts.push(args[i].clone());
                    i += 1;
                }
            }
            let prompt = prompt_parts.join(" ");
            if prompt.trim().is_empty() {
                usage();
                process::exit(2);
            }
            let cfg = load_config(&base);
            let mut accounts = load_accounts(&base);
            let now = now_ms();
            let idx = match accounts
                .iter()
                .position(|a| {
                    a.id == cfg.active_account_id
                        && a.cooldown_until_ms <= now
                        && !a.cookie.is_empty()
                })
                .or_else(|| {
                    accounts
                        .iter()
                        .position(|a| a.cooldown_until_ms <= now && !a.cookie.is_empty())
                }) {
                Some(i) => i,
                None => {
                    eprintln!("No ready Gemini Web account available.");
                    process::exit(1);
                }
            };
            match start_video_generation(&accounts[idx].cookie, &prompt, "", "", "", &files) {
                Ok(started) => {
                    let _ = record_usage(
                        &base,
                        &mut accounts[idx],
                        prompt.len(),
                        started.message.len(),
                    );
                    println!("conversation_id: {}", started.conversation_id);
                    println!("{}", started.message);
                    if wait_secs > 0 {
                        match poll_and_download_video_to(
                            &accounts[idx].cookie,
                            &started.conversation_id,
                            wait_secs,
                            &preview_cache_dir(&base),
                            Some(40),
                        ) {
                            Ok(res) => {
                                println!("status: {}", res.status);
                                if let Some(tp) = res.thumbnail_path {
                                    println!("preview_thumbnail: {}", tp);
                                }
                                if let Some(sp) = res.saved_path {
                                    println!("preview_video: {}", sp);
                                } else {
                                    println!("{}", res.message);
                                }
                            }
                            Err(e) => {
                                eprintln!("{}", e);
                                process::exit(1);
                            }
                        }
                    }
                }
                Err(e) => {
                    eprintln!("{}", e);
                    process::exit(1);
                }
            }
        }
        "veo-fetch" => {
            let cid = match args.get(1) {
                Some(c) => c,
                None => {
                    usage();
                    process::exit(2);
                }
            };
            let mut wait_secs: u64 = 180;
            if args.get(2).map(|s| s.as_str()) == Some("--wait") {
                if let Some(v) = args.get(3) {
                    wait_secs = v.parse::<u64>().unwrap_or(180).min(600);
                }
            }
            let cfg = load_config(&base);
            let accounts = load_accounts(&base);
            let active = match pick_ready_account(&accounts, &cfg.active_account_id, now_ms()) {
                Some(a) => a,
                None => {
                    eprintln!("No ready Gemini Web account available.");
                    process::exit(1);
                }
            };
            match poll_and_download_video_to(
                &active.cookie,
                cid,
                wait_secs,
                &preview_cache_dir(&base),
                Some(40),
            ) {
                Ok(res) => {
                    println!("status: {}", res.status);
                    println!("{}", res.message);
                    if let Some(tp) = res.thumbnail_path {
                        println!("preview_thumbnail: {}", tp);
                    }
                    if let Some(sp) = res.saved_path {
                        println!("preview_video: {}", sp);
                    }
                }
                Err(e) => {
                    eprintln!("{}", e);
                    process::exit(1);
                }
            }
        }
        "save" => {
            let session_arg = args.get(1).map(|s| s.trim()).unwrap_or("latest");
            let selector = args.get(2).map(|s| s.trim()).unwrap_or("");
            let session_key = if session_arg.is_empty()
                || session_arg.eq_ignore_ascii_case("latest")
            {
                let relays = base.join("relays");
                let mut newest: Option<(std::time::SystemTime, String)> = None;
                if let Ok(entries) = fs::read_dir(&relays) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.extension().and_then(|e| e.to_str()) != Some("json") {
                            continue;
                        }
                        let mtime = fs::metadata(&p)
                            .and_then(|m| m.modified())
                            .unwrap_or(std::time::UNIX_EPOCH);
                        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                            let replace = newest.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true);
                            if replace {
                                newest = Some((mtime, stem.to_string()));
                            }
                        }
                    }
                }
                match newest {
                    Some((_, k)) => k,
                    None => {
                        eprintln!("No ZRagy session relay found.");
                        process::exit(1);
                    }
                }
            } else {
                session_arg.to_string()
            };
            let cfg = load_config(&base);
            let relay = load_relay(&base, &session_key, &cfg.default_model);
            match save_preview_media_to_gallery_in(&base, &relay.last_preview_media, selector) {
                Ok(saved) => {
                    for (name, dest) in saved {
                        println!("saved: {} -> {}", name, dest);
                    }
                }
                Err(e) => {
                    eprintln!("{}", e);
                    process::exit(1);
                }
            }
        }
        "history" => {
            let cfg = load_config(&base);
            let accounts = load_accounts(&base);
            let active = match pick_ready_account(&accounts, &cfg.active_account_id, now_ms()) {
                Some(a) => a,
                None => {
                    eprintln!("No ready Gemini Web account available.");
                    process::exit(1);
                }
            };
            let sub = args.get(1).map(|s| s.as_str()).unwrap_or("list");
            match sub {
                "list" => match list_remote_chats(&active.cookie, 15) {
                    Ok(items) => {
                        for c in items {
                            println!("{} | {}", c.conversation_id, c.title);
                        }
                    }
                    Err(e) => {
                        eprintln!("{}", e);
                        process::exit(1);
                    }
                },
                "read" => {
                    let cid = match args.get(2) {
                        Some(c) => c,
                        None => {
                            usage();
                            process::exit(2);
                        }
                    };
                    match read_remote_chat(&active.cookie, cid) {
                        Ok(txt) => println!("{}", txt),
                        Err(e) => {
                            eprintln!("{}", e);
                            process::exit(1);
                        }
                    }
                }
                _ => {
                    usage();
                    process::exit(2);
                }
            }
        }
        _ => {
            usage();
            process::exit(2);
        }
    }
}
