use std::fs;
use std::path::PathBuf;
use zragy::gemini_client::{
    build_model_header, build_stream_inner_payload, clean_reply_text, detect_image_ext,
    extract_email_from_html, extract_minimal_media_cookie, guess_mime_type, is_valid_mode_id,
    is_valid_mp4, parse_feature_mode, parse_models_from_batchexecute,
    parse_session_meta_from_html, pick_model, FEATURE_MODE_NANO_BANANA, FEATURE_MODE_VEO,
};
use zragy::hook_logic::handle_pre_invocation;
use zragy::json::parse_json;
use zragy::mcp::handle_rpc_line;
use zragy::storage::{
    account_id_from_email, current_day_key, load_accounts, load_config, load_relay,
    mark_rate_limited_429, now_ms, parse_netscape_cookies_txt, pick_ready_account, remove_account,
    save_account, save_config, save_relay, sync_dynamic_model_skills, write_atomic_0600, Account,
    Config, ModelInfo,
};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zragy-test-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn test_json_roundtrip_and_escapes() {
    let raw = r#"{"a":1,"b":"hi\n\"world\"","c":[true,false,null]}"#;
    let v = parse_json(raw).expect("parse ok");
    assert_eq!(v.get("a").and_then(|x| x.as_u64()), Some(1));
    assert_eq!(v.get("b").and_then(|x| x.as_str()), Some("hi\n\"world\""));
    let re = v.to_json_string();
    assert_eq!(parse_json(&re).expect("reparse ok"), v);
}

#[test]
fn test_parse_netscape_cookies_txt() {
    let raw = "\
# Netscape HTTP Cookie File
#HttpOnly_.google.com\tTRUE\t/\tTRUE\t1900000000\tSID\tabc123
.google.com\tTRUE\t/\tTRUE\t1900000000\t__Secure-1PSID\txyz789
.example.com\tTRUE\t/\tTRUE\t1900000000\tIGNORED\tnope
";
    let hdr = parse_netscape_cookies_txt(raw).expect("cookies parsed");
    assert!(hdr.contains("SID=abc123"));
    assert!(hdr.contains("__Secure-1PSID=xyz789"));
    assert!(!hdr.contains("IGNORED"));
}

#[test]
fn test_multi_account_429_failover() {
    let dir = temp_dir("failover");
    let mut a1 = Account {
        id: account_id_from_email("one@gmail.com"),
        email: "one@gmail.com".to_string(),
        cookie: "SID=1".to_string(),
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
    let a2 = Account {
        id: account_id_from_email("two@gmail.com"),
        email: "two@gmail.com".to_string(),
        cookie: "SID=2".to_string(),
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
    save_account(&dir, &a1).expect("save a1");
    save_account(&dir, &a2).expect("save a2");

    mark_rate_limited_429(&dir, &mut a1, 60_000).expect("mark 429");
    let all = load_accounts(&dir);
    let picked = pick_ready_account(&all, &a1.id, now_ms()).expect("failover pick");
    assert_eq!(picked.email, "two@gmail.com");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_pre_invocation_debouncing_and_commands() {
    let dir = temp_dir("hook");

    // invocationNum != 0 must return {}
    let out_skip = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"conv1","invocationNum":1,"lastUserInput":"/zragy-neon hi"}"#,
    );
    assert_eq!(out_skip, "{}");

    // /zragy-neon turns relay ON with model neon
    let out_on = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"conv1","invocationNum":0,"lastUserInput":"/zragy-neon jelaskan arsitektur"}"#,
    );
    let v_on = parse_json(&out_on).expect("valid hook json");
    assert!(v_on.get("injectSteps").is_some());
    assert!(v_on.get("terminationBehavior").is_none());
    let st_on = load_relay(&dir, "conv1", "auto-best");
    assert!(st_on.relay_enabled);
    assert_eq!(st_on.model, "neon");

    // local-exec intent while ON passes through seamlessly to local Antigravity
    let out_warn = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"conv1","invocationNum":0,"lastUserInput":"edit file main.rs lalu build apk"}"#,
    );
    assert_eq!(out_warn, "{}");

    // /zragy-off turns relay OFF with terminate (0 local tokens)
    let out_off = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"conv1","invocationNum":0,"lastUserInput":"/zragy-off"}"#,
    );
    let v_off = parse_json(&out_off).expect("valid off json");
    assert_eq!(
        v_off.get("terminationBehavior").and_then(|x| x.as_str()),
        Some("terminate")
    );
    assert!(!load_relay(&dir, "conv1", "auto-best").relay_enabled);

    // /zragy status terminates with inline markdown
    let out_status = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"conv1","invocationNum":0,"lastUserInput":"/zragy status"}"#,
    );
    assert!(out_status.contains("ZRagy Status"));
    assert!(out_status.contains("terminate"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_mcp_initialize_and_tools_list() {
    let dir = temp_dir("mcp");
    let init = handle_rpc_line(&dir, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
        .expect("init resp");
    assert!(init.contains("2024-11-05"));
    assert!(init.contains("zragy"));

    let list = handle_rpc_line(&dir, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
        .expect("list resp");
    let v = parse_json(&list).expect("valid json-rpc");
    let tools = v
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(|t| t.as_array())
        .expect("tools array");
    assert_eq!(tools.len(), 9);

    let notif = handle_rpc_line(
        &dir,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    );
    assert!(notif.is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_model_parser_and_email_extract() {
    let sample = r#"[[["wrb.fr","otAQ7b","[[[\"0123456789abcdef\",\"Gemini Helium\"],[\"fedcba9876543210\",\"Gemini Carbon\"],[\"1111222233334444\",\"Gemini Deep Think\"]]]"]]]"#;
    let models = parse_models_from_batchexecute(sample);
    assert_eq!(models.len(), 3);
    let best = pick_model(&models, "auto-best").expect("auto-best");
    assert_eq!(best.slug, "gemini-deep-think");

    let html = r#"<script>window.x={"oPEP7c":"tester@gmail.com"};</script>"#;
    assert_eq!(extract_email_from_html(html).as_deref(), Some("tester@gmail.com"));
}

#[test]
fn test_default_relay_auto_enable() {
    let dir = temp_dir("default-relay");
    let cfg = Config {
        default_model: "auto-best".to_string(),
        default_relay: true,
        active_account_id: String::new(),
    };
    save_config(&dir, &cfg).expect("save cfg");
    let out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"brandnew","invocationNum":0,"lastUserInput":"jelaskan konsep async"}"#,
    );
    assert!(out.contains("zragy_relay_chat"));
    assert!(load_relay(&dir, "brandnew", "auto-best").relay_enabled);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_dirty_since_off_resume_triggers_local_context() {
    let dir = temp_dir("dirty-resume");
    let mut st = load_relay(&dir, "c1", "auto-best");
    st.relay_enabled = true;
    st.prior_synced = true;
    st.gemini_conversation_id = "c_abc123".to_string();
    save_relay(&dir, &st).expect("save relay");

    let out_off = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"c1","invocationNum":0,"lastUserInput":"/zragy-off"}"#,
    );
    assert!(out_off.contains("terminate"));
    let st_off = load_relay(&dir, "c1", "auto-best");
    assert!(!st_off.relay_enabled);
    assert!(st_off.dirty_since_off);
    assert_eq!(st_off.gemini_conversation_id, "c_abc123");

    let out_resume = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"c1","invocationNum":0,"lastUserInput":"/zragy lanjut review"}"#,
    );
    assert!(out_resume.contains("local_context"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_symlink_overwrite_refused() {
    #[cfg(unix)]
    {
        let dir = temp_dir("symlink");
        let target = dir.join("victim.txt");
        fs::write(&target, "keep").expect("write victim");
        let link = dir.join("link.json");
        std::os::unix::fs::symlink(&target, &link).expect("create symlink");
        let res = write_atomic_0600(&link, "overwrite");
        assert!(res.is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn test_mcp_account_use_and_remove() {
    let dir = temp_dir("mcp-acc");
    let a1 = Account {
        id: account_id_from_email("a1@gmail.com"),
        email: "a1@gmail.com".to_string(),
        cookie: "SID=1".to_string(),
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
    save_account(&dir, &a1).expect("save a1");
    let r_use = handle_rpc_line(
        &dir,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"zragy_account","arguments":{"action":"use","id_or_email":"a1@gmail.com"}}}"#,
    )
    .expect("use resp");
    assert!(r_use.contains("a1@gmail.com"));
    assert_eq!(load_config(&dir).active_account_id, a1.id);

    let r_rm = handle_rpc_line(
        &dir,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"zragy_account","arguments":{"action":"remove","id_or_email":"a1@gmail.com"}}}"#,
    )
    .expect("rm resp");
    assert!(r_rm.contains("Removed account"));
    assert!(load_accounts(&dir).is_empty());
    assert!(load_config(&dir).active_account_id.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_model_header_validation() {
    assert!(is_valid_mode_id("0123456789abcdef"));
    assert!(!is_valid_mode_id("not-hex"));
    let hdr = build_model_header("0123456789abcdef").expect("header");
    assert!(hdr.contains("\"0123456789abcdef\""));
    assert!(build_model_header("bad").is_none());
}

#[test]
fn test_session_meta_allows_embedded_servicelogin_when_csrf_present() {
    let html = r#"<a href="https://accounts.google.com/ServiceLogin">Add</a><script>{"SNlM0e":"tok123","cfb2h":"bl1","FdrFJe":"sid1","oPEP7c":"ok@gmail.com"}</script>"#;
    let meta = parse_session_meta_from_html(200, html, true).expect("valid logged-in html");
    assert_eq!(meta.csrf_token, "tok123");
    assert_eq!(meta.email, "ok@gmail.com");
    assert!(parse_session_meta_from_html(302, html, true).is_err());
    assert!(parse_session_meta_from_html(200, "<html>no token</html>", true).is_err());
}

#[test]
fn test_auto_best_prefers_auto_over_neon() {
    let sample = r#"[[["wrb.fr","otAQ7b","[[[\"e6fa609c3fa255c0\",\"Neon\"],[\"56fdd199312815e2\",\"Helium\"],[\"8c46e95b1a07cecc\",\"Auto\"]]]"]]]"#;
    let models = parse_models_from_batchexecute(sample);
    let best = pick_model(&models, "auto-best").expect("auto-best");
    assert_eq!(best.slug, "auto");

    let sample_id = r#"[[["wrb.fr","otAQ7b","[[[\"e6fa609c3fa255c0\",\"Neon\"],[\"56fdd199312815e2\",\"Helium\"],[\"8c46e95b1a07cecc\",\"Otomatis\"]]]"]]]"#;
    let models_id = parse_models_from_batchexecute(sample_id);
    let best_id = pick_model(&models_id, "auto-best").expect("auto-best id");
    assert_eq!(best_id.slug, "otomatis");
}

#[test]
fn test_hyphen_status_and_reset_commands() {
    let dir = temp_dir("hyphen-cmds");
    let st_out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"hc1","invocationNum":0,"lastUserInput":"/zragy-status"}"#,
    );
    assert!(st_out.contains("ZRagy Status"));
    assert!(st_out.contains("terminate"));
    assert!(!load_relay(&dir, "hc1", "auto-best").relay_enabled);

    let rst_out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"hc1","invocationNum":0,"lastUserInput":"/zragy-reset"}"#,
    );
    assert!(rst_out.contains("ZRagy reset"));
    assert!(rst_out.contains("terminate"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_default_relay_ignores_subagents_and_old_chats_and_respects_off() {
    let dir = temp_dir("default-relay-guards");
    let cfg = Config {
        default_model: "auto-best".to_string(),
        default_relay: true,
        active_account_id: String::new(),
    };
    save_config(&dir, &cfg).expect("save cfg");

    // Subagent must never be hijacked.
    let sub_out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"sub1","parentConversationId":"parent1","invocationNum":0,"lastUserInput":"halo"}"#,
    );
    assert_eq!(sub_out, "{}");

    // Empty lastUserInput must return {}.
    let empty_out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"empty1","invocationNum":0,"lastUserInput":"   "}"#,
    );
    assert_eq!(empty_out, "{}");

    // Existing long chat must not be auto-hijacked.
    let old_out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"old1","invocationNum":0,"initialNumSteps":50,"lastUserInput":"cek bug"}"#,
    );
    assert_eq!(old_out, "{}");

    // Brand new chat auto-enables.
    let new_out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"new1","invocationNum":0,"initialNumSteps":1,"lastUserInput":"halo"}"#,
    );
    assert!(new_out.contains("zragy_relay_chat"));
    assert!(load_relay(&dir, "new1", "auto-best").relay_enabled);

    // /zragy-off sets explicit_off and stays OFF even with default_relay=true.
    let off_out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"new1","invocationNum":0,"initialNumSteps":2,"lastUserInput":"/zragy-off"}"#,
    );
    assert!(off_out.contains("terminate"));
    let st_off = load_relay(&dir, "new1", "auto-best");
    assert!(!st_off.relay_enabled);
    assert!(st_off.explicit_off);

    let after_off = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"new1","invocationNum":0,"initialNumSteps":3,"lastUserInput":"lanjut lokal"}"#,
    );
    assert_eq!(after_off, "{}");
    assert!(!load_relay(&dir, "new1", "auto-best").relay_enabled);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_hook_skips_non_user_wakeup_transcript() {
    let dir = temp_dir("wakeup-transcript");
    let tpath = dir.join("transcript.jsonl");
    fs::write(
        &tpath,
        "{\"step_index\":0,\"type\":\"USER_INPUT\",\"content\":\"halo\"}\n{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"content\":\"proses\"}\n",
    )
    .expect("write transcript");
    let tpath_str = tpath.to_string_lossy().replace('\\', "\\\\");

    let cfg = Config {
        default_model: "auto-best".to_string(),
        default_relay: true,
        active_account_id: String::new(),
    };
    save_config(&dir, &cfg).expect("save cfg");

    let input_skip = format!(
        r#"{{"conversationId":"wake1","invocationNum":0,"initialNumSteps":1,"lastUserInput":"halo","transcriptPath":"{}"}}"#,
        tpath_str
    );
    assert_eq!(handle_pre_invocation(&dir, &input_skip), "{}");

    // Append a new USER_INPUT line -> should now trigger relay instruction.
    let mut existing = fs::read_to_string(&tpath).expect("read");
    existing.push_str("{\"step_index\":2,\"type\":\"USER_INPUT\",\"content\":\"lanjut\"}\n");
    fs::write(&tpath, existing).expect("append transcript");
    let out = handle_pre_invocation(&dir, &input_skip);
    assert!(out.contains("zragy_relay_chat"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_mcp_accepts_prompt_alias() {
    let dir = temp_dir("mcp-prompt-alias");
    let resp = handle_rpc_line(
        &dir,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"zragy_relay_chat","arguments":{"session_key":"s1","prompt":"halo"}}}"#,
    )
    .expect("resp");
    assert!(!resp.contains("message is required"));
    assert!(resp.contains("No Gemini Web accounts connected"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_clean_reply_text_strips_internal_artifacts() {
    let raw = "Halo [cite: p13n-ltm] dunia!\nLihat [dokumentasi](https://example.com) ini.\n\nhttp://googleusercontent.com/lmdx_content/ABC123xyz\n   ";
    let cleaned = clean_reply_text(raw);
    assert!(!cleaned.contains("[cite:"));
    assert!(!cleaned.contains("lmdx_content"));
    assert!(cleaned.contains("[dokumentasi](https://example.com)"));
    assert!(cleaned.starts_with("Halo  dunia!") || cleaned.starts_with("Halo dunia!"));
}

#[test]
fn test_minimal_media_cookie_and_magic_detection() {
    let full = "NID=abc; COMPASS=xyz; OSID=secret; __Secure-1PSID=psid1; __Secure-1PSIDCC=cc1; __Secure-1PSIDTS=ts1; SID=sid0";
    let min = extract_minimal_media_cookie(full);
    assert!(min.contains("__Secure-1PSID=psid1"));
    assert!(min.contains("__Secure-1PSIDCC=cc1"));
    assert!(min.contains("__Secure-1PSIDTS=ts1"));
    assert!(!min.contains("COMPASS="));
    assert!(!min.contains("OSID="));
    assert!(!min.contains("NID="));
    assert!(!min.contains("SID=sid0"));

    assert_eq!(detect_image_ext(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
    assert_eq!(detect_image_ext(b"\x89PNG\r\n\x1a\nxxxx"), Some("png"));
    assert_eq!(detect_image_ext(b"RIFF\x00\x00\x00\x00WEBP"), Some("webp"));
    assert_eq!(detect_image_ext(b"GIF89a"), Some("gif"));
    assert_eq!(detect_image_ext(b"<!DOCTYPE html>"), None);
}

#[test]
fn test_clean_reply_strips_image_generation_placeholder() {
    let raw = "\n\nhttp://googleusercontent.com/image_generation_content/0_1170\n\n\n\nhttp://googleusercontent.com/lmdx_content/343399\n";
    let cleaned = clean_reply_text(raw);
    assert!(cleaned.is_empty());
}

#[test]
fn test_guess_mime_type() {
    assert_eq!(guess_mime_type("/tmp/a.png"), "image/png");
    assert_eq!(guess_mime_type("/tmp/b.JPG"), "image/jpeg");
    assert_eq!(guess_mime_type("/tmp/c.pdf"), "application/pdf");
    assert_eq!(guess_mime_type("/tmp/main.rs"), "text/rust");
    assert_eq!(guess_mime_type("/tmp/data.bin"), "application/octet-stream");
}

#[test]
fn test_hook_instruction_routes_images_and_files_to_zragy() {
    let dir = temp_dir("hook-full-gemini");
    let cfg = Config {
        default_model: "auto-best".to_string(),
        default_relay: true,
        active_account_id: String::new(),
    };
    save_config(&dir, &cfg).expect("save cfg");
    let out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"img1","invocationNum":0,"initialNumSteps":1,"lastUserInput":"Buatkan gambar logo ZR ungu"}"#,
    );
    assert!(out.contains("zragy_relay_chat"));
    assert!(out.contains("zragy_generate_image"));
    assert!(out.contains("zragy_zragy"));
    assert!(out.contains("ZRagy Plugin Rules"));
    assert!(!out.contains('\u{2014}'));
    assert!(!out.contains("run `/zragy-off`"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_nano_banana_feature_mode_payload_index_49() {
    let locked = build_stream_inner_payload(
        "ZR emblem",
        "",
        "",
        "",
        &[],
        Some(FEATURE_MODE_NANO_BANANA),
    );
    let v = parse_json(&locked).expect("valid locked payload json");
    let arr = v.as_array().expect("top array");
    assert_eq!(arr.len(), 50);
    assert_eq!(arr[1].as_array().and_then(|a| a.first()).and_then(|x| x.as_str()), Some("en"));
    assert_eq!(arr[49].as_u64(), Some(14));

    let normal = build_stream_inner_payload("halo", "", "", "", &[], None);
    let vn = parse_json(&normal).expect("valid normal payload json");
    assert_eq!(vn.as_array().expect("top array").len(), 3);
}

#[test]
fn test_zragy_banana_slash_command_locks_generate_image() {
    let dir = temp_dir("banana-slash");
    let out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"b1","invocationNum":0,"lastUserInput":"/zragy-banana logo ZR neon"}"#,
    );
    assert!(out.contains("zragy_generate_image"));
    assert!(out.contains("Nano Banana 3"));
    assert!(out.contains("zragy_zragy"));
    assert!(out.contains("ZRagy Plugin Rules"));
    assert!(!out.contains('\u{2014}'));
    let st = load_relay(&dir, "b1", "auto-best");
    assert!(st.relay_enabled);
    assert_eq!(st.model, "banana");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_dynamic_model_skills_follow_active_account_including_ultra() {
    let dir = temp_dir("dynamic-skills");
    let skills_dir = dir.join("skills");
    for core in ["zragy", "zragy-banana", "zragy-veo", "zragy-off", "zragy-reset", "zragy-status"] {
        let d = skills_dir.join(core);
        fs::create_dir_all(&d).expect("mkdir core");
        fs::write(d.join("SKILL.md"), format!("core {}", core)).expect("write core");
    }
    // Simulate legacy static model folders that must be cleaned automatically.
    for leg in ["zragy-auto", "zragy-helium", "zragy-neon"] {
        let d = skills_dir.join(leg);
        fs::create_dir_all(&d).expect("mkdir legacy");
        fs::write(d.join("SKILL.md"), "legacy").expect("write legacy");
    }

    let mk = |mid: &str, slug: &str, name: &str, tier: u32| ModelInfo {
        mode_id: mid.to_string(),
        slug: slug.to_string(),
        display_name: name.to_string(),
        tier,
        mode_category: 0,
    };

    let acc_free = Account {
        id: account_id_from_email("free-id@gmail.com"),
        email: "free-id@gmail.com".to_string(),
        cookie: "SID=1".to_string(),
        available_models: vec![
            mk("8c46e95b1a07cecc", "otomatis", "Otomatis", 85),
            mk("56fdd199312815e2", "helium", "Helium", 75),
            mk("e6fa609c3fa255c0", "neon", "Neon", 65),
        ],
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
    let acc_ultra = Account {
        id: account_id_from_email("ultra@gmail.com"),
        email: "ultra@gmail.com".to_string(),
        cookie: "SID=2".to_string(),
        available_models: vec![
            mk("8c46e95b1a07cecc", "auto", "Auto", 85),
            mk("56fdd199312815e2", "helium", "Helium", 75),
            mk("e6fa609c3fa255c0", "neon", "Neon", 65),
            mk("aaaa1111bbbb2222", "carbon", "Carbon", 90),
            mk("cccc3333dddd4444", "deep-think", "Deep Think", 95),
            mk("eeee5555ffff6666", "ultra", "Ultra", 90),
        ],
        active_mode_id: String::new(),
        cooldown_until_ms: 0,
        requests_today: 0,
        chars_sent_today: 0,
        chars_recv_today: 0,
        day_key: current_day_key(),
        last_cookie_refresh_ms: 0,
        agent_supported: true,
        graphql_xsrf: String::new(),
        locale: String::new(),
    };
    save_account(&dir, &acc_free).expect("save free");
    save_account(&dir, &acc_ultra).expect("save ultra");

    // 1. Active = Free (Indonesian)
    save_config(
        &dir,
        &Config {
            default_model: "auto-best".to_string(),
            default_relay: false,
            active_account_id: acc_free.id.clone(),
        },
    )
    .expect("save cfg free");
    assert_eq!(sync_dynamic_model_skills(&dir, Some(&skills_dir)).expect("sync free"), 3);
    for s in ["zragy-otomatis", "zragy-helium", "zragy-neon"] {
        assert!(skills_dir.join(s).join("SKILL.md").is_file(), "missing {}", s);
    }
    for s in ["zragy-auto", "zragy-carbon", "zragy-deep-think", "zragy-ultra"] {
        assert!(!skills_dir.join(s).exists(), "unexpected {}", s);
    }

    // 2. Switch active = Ultra
    save_config(
        &dir,
        &Config {
            default_model: "auto-best".to_string(),
            default_relay: false,
            active_account_id: acc_ultra.id.clone(),
        },
    )
    .expect("save cfg ultra");
    assert_eq!(sync_dynamic_model_skills(&dir, Some(&skills_dir)).expect("sync ultra"), 6);
    for s in [
        "zragy-auto",
        "zragy-helium",
        "zragy-neon",
        "zragy-carbon",
        "zragy-deep-think",
        "zragy-ultra",
    ] {
        let md = fs::read_to_string(skills_dir.join(s).join("SKILL.md")).expect("read ultra skill");
        assert!(md.contains("<!-- zragy-dynamic-model -->"));
    }
    assert!(!skills_dir.join("zragy-otomatis").exists());

    // 3. Remove all accounts -> only 5 core static skills remain
    let _ = remove_account(&dir, &acc_free.id);
    let _ = remove_account(&dir, &acc_ultra.id);
    assert_eq!(sync_dynamic_model_skills(&dir, Some(&skills_dir)).expect("sync empty"), 0);
    let mut dirs: Vec<String> = fs::read_dir(&skills_dir)
        .expect("read skills dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    dirs.sort();
    assert_eq!(
        dirs,
        vec!["zragy", "zragy-banana", "zragy-off", "zragy-reset", "zragy-status", "zragy-veo"]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_veo_feature_mode_and_mp4_detection() {
    assert_eq!(parse_feature_mode("veo"), Some(FEATURE_MODE_VEO));
    assert_eq!(parse_feature_mode("video"), Some(FEATURE_MODE_VEO));
    let payload = build_stream_inner_payload("neon zr", "", "", "", &[], Some(FEATURE_MODE_VEO));
    let v = parse_json(&payload).expect("valid veo payload");
    let arr = v.as_array().expect("top array");
    assert_eq!(arr.len(), 50);
    assert_eq!(arr[49].as_u64(), Some(11));

    assert!(is_valid_mp4(b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00"));
    assert!(!is_valid_mp4(b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01"));
    assert!(!is_valid_mp4(b"\x0a\xbd\x01\x0a\x43\x12\x41\x41\x20\x67\x6c\x6f"));
    assert!(!is_valid_mp4(b"<!DOCTYPE html>"));

    let txt = "Your video is ready!\n\nhttp://googleusercontent.com/generated_video_content/17742938565546783807";
    assert_eq!(clean_reply_text(txt), "Your video is ready!");
}

#[test]
fn test_zragy_veo_and_video_alias_lock() {
    let dir = temp_dir("veo-slash");
    let out1 = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"v1","invocationNum":0,"lastUserInput":"/zragy-veo roket ungu terbang"}"#,
    );
    assert!(out1.contains("zragy_generate_video"));
    assert!(out1.contains("Google Veo"));
    assert_eq!(load_relay(&dir, "v1", "auto-best").model, "veo");

    let out2 = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"v2","invocationNum":0,"lastUserInput":"/zragy-video ombak laut"}"#,
    );
    assert!(out2.contains("zragy_generate_video"));
    assert_eq!(load_relay(&dir, "v2", "auto-best").model, "veo");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_cdp_rejects_non_loopback_ws_url() {
    use zragy::desktop_login::validate_loopback_ws_url;
    assert_eq!(
        validate_loopback_ws_url("ws://127.0.0.1:9222/devtools/browser/abc").unwrap(),
        (9222, "/devtools/browser/abc".to_string())
    );
    assert_eq!(
        validate_loopback_ws_url("ws://localhost:12345/page/1").unwrap(),
        (12345, "/page/1".to_string())
    );
    assert!(validate_loopback_ws_url("ws://evil.com:9222/devtools/browser/abc").is_err());
    assert!(validate_loopback_ws_url("wss://127.0.0.1:9222/devtools/browser/abc").is_err());
    assert!(validate_loopback_ws_url("http://127.0.0.1:9222/json").is_err());
    assert!(validate_loopback_ws_url("ws://127.0.0.1:0/x").is_err());
}

#[test]
fn test_ws_frame_encode_decode_sizes_and_masking() {
    use std::io::Cursor;
    use zragy::desktop_login::{encode_ws_client_text_frame, read_ws_frame};

    for size in [0usize, 50, 300, 70_000] {
        let payload: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        let frame = encode_ws_client_text_frame(&payload, [0x12, 0x34, 0x56, 0x78]);
        let mut cursor = Cursor::new(frame);
        let (opcode, fin, decoded) = read_ws_frame(&mut cursor).expect("decode ws frame");
        assert_eq!(opcode, 0x1);
        assert!(fin);
        assert_eq!(decoded, payload);
    }
}

#[test]
fn test_cdp_websocket_client_mock_server_and_cookie_extraction() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use zragy::desktop_login::{fetch_google_cookies_via_cdp, is_gemini_app_loaded, read_ws_frame};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock cdp");
    let port = listener.local_addr().unwrap().port();

    let server = thread::spawn(move || {
        // Serve 3 requests: /json, /json/version, WS /devtools/browser/test
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).expect("read req");
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let first = req.lines().next().unwrap_or("");
            if first.starts_with("GET /json/version ") {
                let body = format!(
                    r#"{{"Browser":"MockChrome/130","webSocketDebuggerUrl":"ws://127.0.0.1:{}/devtools/browser/test"}}"#,
                    port
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(resp.as_bytes()).unwrap();
            } else if first.starts_with("GET /json ") {
                let body = r#"[{"type":"page","url":"https://gemini.google.com/app","webSocketDebuggerUrl":"ws://127.0.0.1:1/unused"}]"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(resp.as_bytes()).unwrap();
            } else if first.starts_with("GET /devtools/browser/test ") {
                let upgrade = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock==\r\n\r\n";
                stream.write_all(upgrade.as_bytes()).unwrap();
                let (_op, _fin, req_payload) = read_ws_frame(&mut stream).expect("read client ws");
                let req_txt = String::from_utf8_lossy(&req_payload);
                assert!(req_txt.contains("Storage.getCookies"));

                // Send an unsolicited CDP event first to verify client ignores non-matching id.
                let evt = br#"{"method":"Target.attachedToTarget","params":{}}"#;
                let mut f_evt = vec![0x81, evt.len() as u8];
                f_evt.extend_from_slice(evt);
                stream.write_all(&f_evt).unwrap();

                // Send actual Storage.getCookies response with >126 bytes (16-bit length header).
                let res_json = r#"{"id":1,"result":{"cookies":[{"name":"__Secure-1PSID","value":"FAKE_SESSION_TOKEN_VALUE_1234567890","domain":".google.com"},{"name":"__Secure-1PSIDTS","value":"ts_value_999","domain":"gemini.google.com"},{"name":"DECOY","value":"nope","domain":"example.com"}]}}"#;
                let mut f_res = vec![0x81, 126];
                f_res.extend_from_slice(&(res_json.len() as u16).to_be_bytes());
                f_res.extend_from_slice(res_json.as_bytes());
                stream.write_all(&f_res).unwrap();
            }
        }
    });

    assert!(is_gemini_app_loaded(port));
    let (cookie, has_session) = fetch_google_cookies_via_cdp(port).expect("fetch cookies via cdp");
    assert!(has_session);
    assert!(cookie.contains("__Secure-1PSID=FAKE_SESSION_TOKEN_VALUE_1234567890"));
    assert!(cookie.contains("__Secure-1PSIDTS=ts_value_999"));
    assert!(!cookie.contains("DECOY=nope"));
    server.join().unwrap();
}

#[test]
fn test_zragy_login_slash_command_hook_routing() {
    let dir = temp_dir("login-slash");
    let out1 = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"l1","invocationNum":0,"lastUserInput":"/zragy-login"}"#,
    );
    assert!(out1.contains("zragy_account"));
    assert!(out1.contains(r#"\"action\": \"login\""#));
    assert!(!out1.contains(r#""terminationBehavior":"terminate""#));
    assert!(!load_relay(&dir, "l1", "auto-best").relay_enabled);

    let out2 = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"l2","invocationNum":0,"lastUserInput":"/zragy login /tmp/cookies.txt"}"#,
    );
    assert!(out2.contains("cookies_path"));
    assert!(out2.contains("/tmp/cookies.txt"));
    assert!(!load_relay(&dir, "l2", "auto-best").relay_enabled);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_core_static_skills_preserves_zragy_login() {
    let dir = temp_dir("static-login");
    let skills_root = dir.join("skills");
    fs::create_dir_all(skills_root.join("zragy-login")).unwrap();
    fs::write(skills_root.join("zragy-login").join("SKILL.md"), "---\nname: zragy-login\ndescription: login\n---\n").unwrap();
    let _ = zragy::storage::sync_dynamic_model_skills(&dir, Some(&skills_root)).unwrap();
    assert!(skills_root.join("zragy-login").join("SKILL.md").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_mcp_account_login_cookies_fallback_invalid_path() {
    let dir = temp_dir("mcp-login-err");
    let line = r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"zragy_account","arguments":{"action":"login","cookies_path":"/nonexistent/zragy-missing-cookies.txt"}}}"#;
    let resp = handle_rpc_line(&dir, line).expect("rpc resp");
    assert!(resp.contains(r#""isError":true"#));
    assert!(resp.contains("failed to read"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_merge_set_cookies_updates_and_preserves_session() {
    use zragy::gemini_client::merge_set_cookies;
    let existing = "__Secure-1PSID=orig_psid_value; __Secure-1PSIDTS=old_ts; __Secure-1PSIDCC=old_cc";
    let hdrs = vec![
        "__Secure-1PSIDTS=new_ts_value; Path=/; Secure; HttpOnly".to_string(),
        "__Secure-1PSIDCC=new_cc_value; Path=/; Secure".to_string(),
        "SIDCC=brand_new_sidcc; Path=/".to_string(),
        "__Secure-1PSID=; Expires=Thu, 01 Jan 1970 00:00:00 GMT; Path=/".to_string(),
        "__Secure-1PSID=wipe_me; Max-Age=0; Path=/".to_string(),
        "__Secure-1PSIDCC=deleted; Path=/".to_string(),
    ];
    let (merged, changed) = merge_set_cookies(existing, &hdrs);
    assert!(changed);
    assert!(merged.contains("__Secure-1PSID=orig_psid_value"));
    assert!(merged.contains("__Secure-1PSIDTS=new_ts_value"));
    assert!(merged.contains("__Secure-1PSIDCC=new_cc_value"));
    assert!(merged.contains("SIDCC=brand_new_sidcc"));
    assert!(!merged.contains("wipe_me"));
    assert!(!merged.contains("deleted"));

    // Calling again with identical values reports changed == false.
    let (_merged2, changed2) = merge_set_cookies(&merged, &hdrs);
    assert!(!changed2);
}

#[test]
fn test_account_last_cookie_refresh_ms_roundtrip() {
    let dir = temp_dir("acc-refresh-ts");
    let ts = 1_798_000_123_456u64;
    let acc = Account {
        id: account_id_from_email("persist@gmail.com"),
        email: "persist@gmail.com".to_string(),
        cookie: "__Secure-1PSID=abc".to_string(),
        available_models: Vec::new(),
        active_mode_id: String::new(),
        cooldown_until_ms: 0,
        requests_today: 0,
        chars_sent_today: 0,
        chars_recv_today: 0,
        day_key: current_day_key(),
        last_cookie_refresh_ms: ts,
        agent_supported: false,
        graphql_xsrf: String::new(),
        locale: String::new(),
    };
    save_account(&dir, &acc).expect("save acc");
    let loaded = load_accounts(&dir);
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].last_cookie_refresh_ms, ts);

    // Legacy JSON without last_cookie_refresh_ms defaults cleanly to 0.
    let legacy_path = dir.join("accounts").join("legacy0123456789.json");
    fs::write(
        &legacy_path,
        r#"{"id":"legacy0123456789","email":"old@gmail.com","cookie":"__Secure-1PSID=xyz"}"#,
    )
    .unwrap();
    let loaded2 = load_accounts(&dir);
    let legacy = loaded2.iter().find(|a| a.id == "legacy0123456789").unwrap();
    assert_eq!(legacy.last_cookie_refresh_ms, 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_upload_blocks_sensitive_files_and_symlinks() {
    use std::path::Path;
    use zragy::gemini_client::{is_sensitive_upload_path, upload_file};

    let blocked_paths = [
        "/home/u/.config/zragy/accounts/abc.json",
        "/home/u/.config/zragy/config.json",
        "/home/u/.config/gh/hosts.yml",
        "/home/u/.ssh/id_rsa",
        "/home/u/.keys/prod.keystore",
        "/home/u/.gemini/config/config.json",
        "/tmp/.netrc",
        "/tmp/cookies.txt",
        "/tmp/.local-secrets",
        "/tmp/service-account.json",
        "/tmp/token.json",
        "/tmp/.env",
        "/tmp/.env.local",
        "/tmp/server.pem",
        "/tmp/app.jks",
        "/tmp/secret.key",
        "/tmp/vault.kdbx",
    ];
    for p in blocked_paths {
        assert!(
            is_sensitive_upload_path(Path::new(p)).is_some(),
            "expected blocked: {}",
            p
        );
    }

    let allowed_paths = [
        "/tmp/logo.png",
        "/tmp/document.pdf",
        "/tmp/.env.example",
        "/tmp/.env.sample",
        "/tmp/.env.template",
        "/storage/emulated/0/ZR Agy/ZR Project/zragy/assets/logo.png",
    ];
    for p in allowed_paths {
        assert!(
            is_sensitive_upload_path(Path::new(p)).is_none(),
            "expected allowed: {}",
            p
        );
    }

    #[cfg(unix)]
    {
        let dir = temp_dir("upload-symlink-block");
        let secret = dir.join(".netrc");
        fs::write(&secret, "machine github.com password secret").unwrap();
        let link = dir.join("innocent.png");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        assert!(is_sensitive_upload_path(&link).is_some());
        let err = upload_file("SID=test", &link.to_string_lossy()).unwrap_err();
        assert!(
            err.to_string().contains("blocked for security"),
            "unexpected err: {}",
            err
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn test_allowed_google_media_url_strict_validation() {
    use zragy::gemini_client::{download_generated_image, is_allowed_google_media_url};

    let valid = [
        "https://lh3.googleusercontent.com/gg-dl/abc123",
        "https://contribution.usercontent.google.com/download?id=1",
        "https://www.gstatic.com/images/test.png",
        "https://googleusercontent.com/img/1",
        "https://lh3.googleusercontent.com:443/abc",
    ];
    for u in valid {
        assert!(is_allowed_google_media_url(u), "expected valid: {}", u);
    }

    let invalid = [
        "",
        "http://lh3.googleusercontent.com/gg-dl/abc",
        "https://google.com.evil.com/x",
        "https://evilgoogleusercontent.com/x",
        "https://lh3.googleusercontent.com@evil.com/x",
        "https://127.0.0.1/x",
        "https://lh3.googleusercontent.com:8443/x",
        "file:///etc/passwd",
        "https://lh3.googleusercontent.com/a\nb",
        "https://lh3.googleusercontent.com\\@evil.com/x",
    ];
    for u in invalid {
        assert!(!is_allowed_google_media_url(u), "expected invalid: {}", u);
    }

    let dir = temp_dir("media-url-block");
    let err = download_generated_image("__Secure-1PSID=abc", "https://evil.com/steal.png", &dir, 0)
        .unwrap_err();
    assert!(
        err.to_string().contains("blocked for security"),
        "unexpected err: {}",
        err
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_hook_instructions_always_specify_zragy_zragy_server_name() {
    let dir = temp_dir("server-name");
    for (conv, input) in [
        ("sn1", "/zragy halo"),
        ("sn2", "/zragy-banana logo ZR"),
        ("sn3", "/zragy-veo roket ungu"),
        ("sn4", "/zragy-login"),
    ] {
        let out = handle_pre_invocation(
            &dir,
            &format!(
                r#"{{"conversationId":"{}","invocationNum":0,"lastUserInput":"{}"}}"#,
                conv, input
            ),
        );
        assert!(out.contains("zragy_zragy"), "missing zragy_zragy for {}: {}", input, out);
        assert!(!out.contains('\u{2014}'), "unexpected em dash for {}: {}", input, out);
        let parsed = parse_json(&out).expect("valid hook json");
        let msg = parsed
            .get("injectSteps")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|s| s.get("systemMessage"))
            .and_then(|s| s.get("systemMessage"))
            .and_then(|s| s.as_str())
            .unwrap_or("");
        assert!(msg.len() < 260, "hook message too long ({} chars) for {}: {}", msg.len(), input, msg);
    }
    // Follow-up message while relay is enabled must also specify zragy_zragy and remain concise
    let follow = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"sn1","invocationNum":0,"lastUserInput":"apa kabar"}"#,
    );
    assert!(follow.contains("zragy_zragy"), "missing zragy_zragy on follow-up: {}", follow);
    assert!(!follow.contains('\u{2014}'));
    let parsed = parse_json(&follow).expect("valid follow hook json");
    let msg = parsed
        .get("injectSteps")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.get("systemMessage"))
        .and_then(|s| s.get("systemMessage"))
        .and_then(|s| s.as_str())
        .unwrap_or("");
    assert!(msg.len() < 260, "follow-up hook message too long ({} chars): {}", msg.len(), msg);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_package_version_matches_plugin_json() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let plugin_txt = fs::read_to_string(manifest_dir.join("plugin.json")).expect("read plugin.json");
    let plugin_json = parse_json(&plugin_txt).expect("parse plugin.json");
    let plugin_ver = plugin_json
        .get("version")
        .and_then(|v| v.as_str())
        .expect("plugin.json version");
    assert_eq!(env!("CARGO_PKG_VERSION"), plugin_ver);
    assert_eq!(plugin_ver, "1.3.5-zr");
}

#[test]
fn test_agent_protobuf_and_graphql_helpers() {
    use zragy::gemini_client::{
        build_ext_525001261, decode_graphql_stream_objects, mode_category_enum,
        parse_graphql_agent_reply, parse_thinking_level, ClientError,
    };

    assert_eq!(parse_thinking_level("low"), ("THINKING_LEVEL_STANDARD", 1));
    assert_eq!(parse_thinking_level("medium"), ("THINKING_LEVEL_MEDIUM", 4));
    assert_eq!(parse_thinking_level("high"), ("THINKING_LEVEL_EXTENDED", 2));
    assert_eq!(parse_thinking_level("max"), ("THINKING_LEVEL_DEEP_THINK", 3));
    assert_eq!(parse_thinking_level("auto"), ("THINKING_LEVEL_UNSPECIFIED", 0));

    assert_eq!(mode_category_enum(1), "MODE_CATEGORY_FAST");
    assert_eq!(mode_category_enum(3), "MODE_CATEGORY_PRO");
    assert_eq!(mode_category_enum(8), "MODE_CATEGORY_ULTRA");
    assert_eq!(mode_category_enum(99), "");

    let hdr = build_ext_525001261(
        "boq_gemini-web-uiserver_20261224.00_p0",
        "id",
        "Asia/Jakarta",
        3,
        2,
        "e6fa609c3fa255c0",
    );
    assert!(!hdr.is_empty());
    assert!(hdr.len() % 4 == 0);
    assert!(hdr
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')));

    // Normal markdownResponse stream with XSSI prefix
    let stream_ok = ")]}'\n[{\"data\":{\"generate\":{\"phase\":\"ROUTED\",\"conversationId\":\"c_abc123\",\"requestId\":\"r_111\"}}},{\"data\":{\"generate\":{\"phase\":\"DONE\",\"turn\":{\"currentTurnIdentifiers\":{\"conversationId\":\"c_abc123\",\"requestId\":\"r_111\",\"responseId\":\"rc_222\"},\"response\":{\"selectedResponseId\":\"rc_222\",\"modelResponses\":[{\"responseId\":\"rc_222\",\"markdownResponse\":\"Halo dari agent [cite: 1]\"}]}}}}}]";
    assert_eq!(decode_graphql_stream_objects(stream_ok).len(), 2);
    let reply = parse_graphql_agent_reply(stream_ok, "", "", "").expect("parse agent ok");
    assert_eq!(reply.conversation_id, "c_abc123");
    assert_eq!(reply.request_id, "r_111");
    assert_eq!(reply.response_id, "rc_222");
    assert_eq!(reply.text, "Halo dari agent");

    // AST fallback when markdownResponse is absent
    let stream_ast = r#"[{"data":{"generate":{"conversationId":"c_ast","turn":{"response":{"selectedParsedResponse":{"constrainedChildren":[{"text":"Bagian 1 "},{"children":[{"text":"Bagian 2"}]}]}}}}}}]"#;
    let ast_reply = parse_graphql_agent_reply(stream_ast, "", "", "").expect("parse ast");
    assert_eq!(ast_reply.conversation_id, "c_ast");
    assert_eq!(ast_reply.text, "Bagian 1 Bagian 2");

    // Error mapping: 429 & 1061
    let err_429 = r#"[{"errors":[{"code":429,"message":"quota hit"}]}]"#;
    assert!(matches!(
        parse_graphql_agent_reply(err_429, "", "", ""),
        Err(ClientError::RateLimited429(_))
    ));
    let err_auth_fixed = r#"[{"errors":[{"message":"unauth","extensions":{"status":{"details":[{"metadata":{"bard_error_code":"1061"}}]}}}]}]"#;
    assert!(matches!(
        parse_graphql_agent_reply(err_auth_fixed, "", "", ""),
        Err(ClientError::AuthExpired(_))
    ));
}

#[test]
fn test_storage_backward_compat_agent_fields() {
    let dir = temp_dir("agent-compat");
    let legacy_acc_path = dir.join("accounts").join("oldacc123456.json");
    fs::create_dir_all(legacy_acc_path.parent().unwrap()).unwrap();
    fs::write(
        &legacy_acc_path,
        r#"{"id":"oldacc123456","email":"legacy@gmail.com","cookie":"SID=1","available_models":[{"mode_id":"e6fa609c3fa255c0","slug":"neon","display_name":"Neon","tier":65}]}"#,
    )
    .unwrap();
    let accounts = load_accounts(&dir);
    assert_eq!(accounts.len(), 1);
    assert!(!accounts[0].agent_supported);
    assert_eq!(accounts[0].graphql_xsrf, "");
    assert_eq!(accounts[0].locale, "");
    assert_eq!(accounts[0].available_models[0].mode_category, 0);

    let legacy_relay_path = dir.join("relays").join("sess1.json");
    fs::create_dir_all(legacy_relay_path.parent().unwrap()).unwrap();
    fs::write(
        &legacy_relay_path,
        r#"{"session_key":"sess1","relay_enabled":true,"model":"neon"}"#,
    )
    .unwrap();
    let relay = load_relay(&dir, "sess1", "auto-best");
    assert_eq!(relay.effort, "auto");
    assert_eq!(relay.last_transport, "");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_hook_strict_delegation_text() {
    let dir = temp_dir("hook-strict");
    let out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"strict1","invocationNum":0,"lastUserInput":"/zragy-neon halo"}"#,
    );
    assert!(out.contains("MANDATORY: do NOT answer directly"));
    assert!(out.contains("zragy_zragy"));
    assert!(!out.contains('\u{2014}'));
    let parsed = parse_json(&out).expect("parse hook");
    let msg = parsed
        .get("injectSteps")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.get("systemMessage"))
        .and_then(|s| s.get("systemMessage"))
        .and_then(|s| s.as_str())
        .unwrap_or("");
    assert!(msg.len() < 260, "too long: {} ({})", msg.len(), msg);

    let status_out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"strict1","invocationNum":0,"lastUserInput":"/zragy-status"}"#,
    );
    assert!(status_out.contains("Agent (/agent):"));
    assert!(status_out.contains("Last transport:"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_profile_dir_for_email_sanitization() {
    let base = temp_dir("profile-dir");
    let normal = zragy::desktop_login::profile_dir_for_email(&base, "User@Example.COM");
    assert_eq!(normal, base.join("profiles").join("user@example.com"));

    let traversal = zragy::desktop_login::profile_dir_for_email(&base, "../../etc/passwd");
    let parent = traversal.parent().expect("parent");
    assert_eq!(parent, base.join("profiles"));
    let name = traversal.file_name().unwrap().to_string_lossy();
    assert!(!name.contains('/') && !name.contains(".."));

    let dots = zragy::desktop_login::profile_dir_for_email(&base, "...");
    assert_eq!(dots, base.join("profiles").join("default"));
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_refresh_cookies_headless_missing_profile() {
    let base = temp_dir("refresh-missing");
    let res = zragy::desktop_login::refresh_cookies_headless(&base, "nobody@example.com", 10);
    assert!(res.is_err());
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_looks_like_local_exec_accuracy() {
    use zragy::hook_logic::looks_like_local_exec;
    assert!(looks_like_local_exec("@local rapihin ini"));
    assert!(looks_like_local_exec(r"buka D:\Projects\demo"));
    assert!(looks_like_local_exec(r"cek C:\Users\dev\app\main.rs"));
    assert!(looks_like_local_exec(r"lihat .\src\hook_logic"));
    assert!(looks_like_local_exec(r"cek tests\core_tests"));
    assert!(looks_like_local_exec("cek src/mcp.rs"));
    assert!(looks_like_local_exec("@[plugin:craft-anything] cek dulu"));
    assert!(looks_like_local_exec("git status"));
    assert!(looks_like_local_exec("cargo test"));

    assert!(!looks_like_local_exec("edit file foo"));
    assert!(!looks_like_local_exec("gimana cara pakai drive c: di windows"));
    assert!(!looks_like_local_exec("gimana cara git push yang benar"));
    assert!(!looks_like_local_exec("how to use cargo"));
    assert!(!looks_like_local_exec("git pushの使い方を教えて"));
    assert!(!looks_like_local_exec("jelaskan keunggulan rust"));
}

#[test]
fn test_parse_handoff_marker_strict_and_formatted() {
    use zragy::hook_logic::parse_handoff_marker;
    assert_eq!(
        parse_handoff_marker("[[ZRAGY_HANDOFF_LOCAL]]\nAdd diagram to README.md"),
        Some("Add diagram to README.md".to_string())
    );
    assert_eq!(
        parse_handoff_marker("`[[ZRAGY_HANDOFF_LOCAL]]`\nEdit file lokal"),
        Some("Edit file lokal".to_string())
    );
    assert_eq!(
        parse_handoff_marker("**[[ZRAGY_HANDOFF_LOCAL]]**\nRun build"),
        Some("Run build".to_string())
    );
    assert_eq!(
        parse_handoff_marker("[[ZRAGY_HANDOFF_LOCAL]]"),
        Some(String::new())
    );
    assert_eq!(
        parse_handoff_marker("Penanda [[ZRAGY_HANDOFF_LOCAL]] hanya disebut di tengah kalimat."),
        None
    );
}

#[test]
fn test_has_input_attachments() {
    use zragy::hook_logic::has_input_attachments;
    let with_att = parse_json(r#"{"attachments":["a.png"]}"#).unwrap();
    let with_files = parse_json(r#"{"files":["b.pdf"]}"#).unwrap();
    let empty = parse_json(r#"{"attachments":[]}"#).unwrap();

    assert!(has_input_attachments(&with_att, "halo"));
    assert!(has_input_attachments(&with_files, "halo"));
    assert!(has_input_attachments(&empty, "lihat [Attachment: image.jpg]"));
    assert!(!has_input_attachments(&empty, "jelaskan rust"));
}

#[test]
fn test_hook_auto_local_passthrough_preserves_relay() {
    use zragy::storage::{load_relay, save_relay};
    let dir = temp_dir("auto-local");
    let mut state = load_relay(&dir, "al1", "neon");
    state.relay_enabled = true;
    state.gemini_conversation_id = "c_123".to_string();
    state.dirty_since_off = false;
    save_relay(&dir, &state).unwrap();

    let out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"al1","invocationNum":0,"lastUserInput":"cek src/hook_logic.rs"}"#,
    );
    assert_eq!(out, "{}");
    let after = load_relay(&dir, "al1", "neon");
    assert!(after.relay_enabled);
    assert!(after.dirty_since_off);
    assert_eq!(after.gemini_conversation_id, "c_123");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_hook_slash_toggle_zero_token_when_account_ready() {
    use zragy::storage::{current_day_key, save_account, save_config, Account, Config};
    let dir = temp_dir("slash-zero-tok");
    let acc = Account {
        id: "acc_test".to_string(),
        email: "test@example.com".to_string(),
        cookie: "__Secure-1PSID=dummy_cookie_value_1234567890".to_string(),
        available_models: vec![],
        active_mode_id: String::new(),
        cooldown_until_ms: 0,
        requests_today: 0,
        chars_sent_today: 0,
        chars_recv_today: 0,
        day_key: current_day_key(),
        last_cookie_refresh_ms: 0,
        agent_supported: true,
        graphql_xsrf: String::new(),
        locale: "en".to_string(),
    };
    save_account(&dir, &acc).unwrap();
    let cfg = Config {
        active_account_id: "acc_test".to_string(),
        default_model: "neon".to_string(),
        default_relay: false,
    };
    save_config(&dir, &cfg).unwrap();

    let out = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"zt1","invocationNum":0,"lastUserInput":"/zragy-neon"}"#,
    );
    let parsed = parse_json(&out).expect("parse hook");
    assert_eq!(
        parsed.get("terminationBehavior").and_then(|v| v.as_str()),
        Some("terminate")
    );
    assert!(out.contains("direct 0-token"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_extract_transcript_context_filters_and_dedups() {
    use zragy::hook_logic::extract_transcript_context;
    let dir = temp_dir("transcript-ctx");
    let tpath = dir.join("transcript.jsonl");
    let lines = [
        r#"{"type":"USER_INPUT","content":"<USER_REQUEST>\nkode proyek UNGU-99\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\ntime\n</ADDITIONAL_METADATA>"}"#,
        r#"{"type":"PLANNER_RESPONSE","thinking":"hmm","tool_calls":[{"name":"run_command"}]}"#,
        r#"{"type":"GENERIC","content":"command output noise"}"#,
        r#"{"type":"PLANNER_RESPONSE","content":"Dicatat, kode proyek adalah UNGU-99."}"#,
        r#"{"type":"USER_INPUT","content":"<USER_REQUEST>\n/zragy-off\n</USER_REQUEST>"}"#,
        r#"{"type":"SYSTEM_MESSAGE","content":"ignored system"}"#,
        r#"{"type":"USER_INPUT","content":"<USER_REQUEST>\n/compact\n</USER_REQUEST>"}"#,
        r#"{"type":"USER_INPUT","content":"<USER_REQUEST>\n/zragy-neon sebutkan kode tadi\n</USER_REQUEST>"}"#,
    ];
    fs::write(&tpath, lines.join("\n")).expect("write transcript");

    let ctx = extract_transcript_context(
        tpath.to_str().unwrap(),
        "sebutkan kode tadi",
        8,
        3500,
    );
    assert!(ctx.contains("[Recent Antigravity local conversation context"));
    assert!(ctx.contains("User: kode proyek UNGU-99"));
    assert!(ctx.contains("Assistant: Dicatat, kode proyek adalah UNGU-99."));
    assert!(!ctx.contains("/zragy-off"));
    assert!(!ctx.contains("/compact"));
    assert!(!ctx.contains("command output noise"));
    assert!(!ctx.contains("ignored system"));
    assert!(!ctx.contains("User: sebutkan kode tadi"));
    let u_pos = ctx.find("User: kode proyek UNGU-99").unwrap();
    let a_pos = ctx.find("Assistant: Dicatat, kode proyek adalah UNGU-99.").unwrap();
    assert!(u_pos < a_pos);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_extract_transcript_context_utf8_and_max_chars() {
    use zragy::hook_logic::extract_transcript_context;
    let dir = temp_dir("transcript-utf8");
    let tpath = dir.join("transcript.jsonl");
    let old_msg = "lama ".repeat(80);
    let new_msg = "baru 🚀 日本語 ".repeat(20);
    let lines = [
        format!(r#"{{"type":"USER_INPUT","content":"<USER_REQUEST>\n{}\n</USER_REQUEST>"}}"#, old_msg.trim()),
        format!(r#"{{"type":"PLANNER_RESPONSE","content":"{}"}}"#, new_msg.trim()),
    ];
    fs::write(&tpath, lines.join("\n")).expect("write transcript");

    let ctx = extract_transcript_context(
        tpath.to_str().unwrap(),
        "pertanyaan berikutnya",
        8,
        240,
    );
    assert!(ctx.contains("Assistant: baru 🚀 日本語"));
    assert!(!ctx.contains("User: lama"));
    assert!(ctx.chars().count() <= 260);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_extract_transcript_context_watermark_and_head_tail() {
    use zragy::hook_logic::extract_transcript_context_since;
    let dir = temp_dir("transcript-watermark");
    let tpath = dir.join("transcript.jsonl");
    let filler = "detail teknis panjang ".repeat(120); // ~2640 chars
    let long_reply = format!("Pembukaan analisis. {} Kode baru: AMBER-202.", filler);
    let lines = [
        r#"{"step_index":10,"type":"USER_INPUT","content":"<USER_REQUEST>\nLama sekali\n</USER_REQUEST>"}"#.to_string(),
        r#"{"step_index":11,"type":"PLANNER_RESPONSE","content":"Kode lama: UNGU-99"}"#.to_string(),
        r#"{"step_index":20,"type":"USER_INPUT","content":"<USER_REQUEST>\nMinta kode baru\n</USER_REQUEST>"}"#.to_string(),
        format!(
            r#"{{"step_index":21,"type":"PLANNER_RESPONSE","content":"{}"}}"#,
            long_reply
        ),
    ];
    fs::write(&tpath, lines.join("\n")).expect("write transcript");

    let (ctx, seen_step) = extract_transcript_context_since(
        tpath.to_str().unwrap(),
        "kode apa dari lokal",
        11,
        8,
        5000,
    );
    assert_eq!(seen_step, 21);
    assert!(!ctx.contains("UNGU-99"));
    assert!(ctx.contains("Pembukaan analisis."));
    assert!(ctx.contains("...[truncated]..."));
    assert!(ctx.contains("AMBER-202"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_zragy_reset_advances_watermark_for_isolation() {
    use zragy::storage::{load_relay, save_relay};
    let dir = temp_dir("reset-watermark");
    let tpath = dir.join("transcript.jsonl");
    fs::write(
        &tpath,
        concat!(
            r#"{"step_index":49,"type":"PLANNER_RESPONSE","content":"Kode rahasia: KOBALT-731"}"#,
            "\n",
            r#"{"step_index":50,"type":"USER_INPUT","content":"<USER_REQUEST>\n/zragy-reset\n</USER_REQUEST>"}"#,
        ),
    )
    .expect("write transcript");

    let mut state = load_relay(&dir, "rw1", "neon");
    state.gemini_conversation_id = "c_old".to_string();
    state.last_synced_step_index = 12;
    save_relay(&dir, &state).unwrap();

    let payload = format!(
        r#"{{"conversationId":"rw1","invocationNum":0,"lastUserInput":"/zragy-reset","transcriptPath":"{}"}}"#,
        tpath.to_str().unwrap().replace('\\', "\\\\")
    );
    let _ = handle_pre_invocation(&dir, &payload);
    let after = load_relay(&dir, "rw1", "neon");
    assert_eq!(after.gemini_conversation_id, "");
    assert_eq!(after.last_synced_step_index, 50);
    assert!(after.prior_synced);
    assert!(!after.dirty_since_off);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_extract_transcript_context_resets_when_step_index_shrinks() {
    use zragy::hook_logic::extract_transcript_context_since;
    let dir = temp_dir("transcript-shrink");
    let tpath = dir.join("transcript.jsonl");
    let lines = [
        r#"{"step_index":5,"type":"USER_INPUT","content":"<USER_REQUEST>\nSesi baru\n</USER_REQUEST>"}"#,
        r#"{"step_index":6,"type":"PLANNER_RESPONSE","content":"Token baru: SHRINK-OK"}"#,
    ];
    fs::write(&tpath, lines.join("\n")).expect("write transcript");

    let (ctx, seen_step) =
        extract_transcript_context_since(tpath.to_str().unwrap(), "cek lanjut", 500, 8, 5000);
    assert_eq!(seen_step, 6);
    assert!(ctx.contains("SHRINK-OK"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_extract_transcript_context_over_128kb_utf8_boundary() {
    use zragy::hook_logic::extract_transcript_context_since;
    let dir = temp_dir("transcript-160kb");
    let tpath = dir.join("transcript.jsonl");
    let mut content = String::new();
    let chunk = "日本語 café 🚀 data multibyte panjang ";
    let filler = chunk.repeat(40);
    for i in 1..=120u64 {
        content.push_str(&format!(
            r#"{{"step_index":{},"type":"PLANNER_RESPONSE","content":"row-{} {}"}}"#,
            i, i, filler
        ));
        content.push('\n');
    }
    content.push_str(
        r#"{"step_index":121,"type":"PLANNER_RESPONSE","content":"Penanda akhir: TAIL-160KB-OK"}"#,
    );
    assert!(content.len() > 160_000, "len was {}", content.len());
    fs::write(&tpath, &content).expect("write large transcript");

    let (ctx, seen_step) =
        extract_transcript_context_since(tpath.to_str().unwrap(), "cek akhir", 0, 8, 5000);
    assert_eq!(seen_step, 121);
    assert!(ctx.contains("TAIL-160KB-OK"));
    assert!(!ctx.contains("row-1 "));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_extract_transcript_context_special_chars_quotes_backslash_backticks() {
    use zragy::hook_logic::extract_transcript_context_since;
    let dir = temp_dir("transcript-special");
    let tpath = dir.join("transcript.jsonl");
    let line = r#"{"step_index":10,"type":"PLANNER_RESPONSE","content":"Token: ZIRKON-909 \"quote\" \\slash\\ café 日本語\n```rust\nfn main() {}\n```"}"#;
    fs::write(&tpath, line).expect("write special transcript");

    let (ctx, seen_step) =
        extract_transcript_context_since(tpath.to_str().unwrap(), "ulangi token", 0, 8, 5000);
    assert_eq!(seen_step, 10);
    assert!(ctx.contains("ZIRKON-909 \"quote\" \\slash\\ café 日本語"));
    assert!(ctx.contains("```rust\nfn main() {}\n```"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_load_relay_legacy_json_without_watermark() {
    use zragy::storage::load_relay;
    let dir = temp_dir("legacy-relay");
    let relays = dir.join("relays");
    fs::create_dir_all(&relays).expect("mkdir relays");
    let legacy = r#"{
  "session_key": "legacy1",
  "relay_enabled": true,
  "model": "neon",
  "effort": "auto",
  "last_transport": "agent",
  "account_email": "test@example.com",
  "gemini_conversation_id": "c_legacy",
  "parent_request_id": "r_1",
  "parent_response_id": "rc_1",
  "subagent_id": "",
  "dirty_since_off": true,
  "prior_synced": true,
  "explicit_off": false
}"#;
    fs::write(relays.join("legacy1.json"), legacy).expect("write legacy relay");

    let state = load_relay(&dir, "legacy1", "auto-best");
    assert_eq!(state.last_synced_step_index, 0);
    assert_eq!(state.gemini_conversation_id, "c_legacy");
    assert!(state.relay_enabled);
    assert!(state.dirty_since_off);
    assert!(state.prior_synced);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_sync_dynamic_model_skills_if_changed_skips_isolated_base() {
    use zragy::storage::sync_dynamic_model_skills_if_changed;
    let dir = temp_dir("skip-sync-isolated");
    assert_eq!(sync_dynamic_model_skills_if_changed(&dir), Ok(false));
    assert_eq!(sync_dynamic_model_skills(&dir, None), Ok(0));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_extract_latest_user_media_reads_only_latest_turn() {
    use zragy::hook_logic::extract_latest_user_media;
    let dir = temp_dir("latest-media");
    let img1 = dir.join("img1.jpg");
    let img2 = dir.join("img2.png");
    fs::write(&img1, b"fake-jpg").expect("write img1");
    fs::write(&img2, b"fake-png").expect("write img2");
    let transcript = dir.join("transcript.jsonl");
    let img1_json =
        zragy::json::JsonValue::String(img1.to_string_lossy().to_string()).to_json_string();
    let img2_uri_json =
        zragy::json::JsonValue::String(format!("file://{}", img2.to_string_lossy()))
            .to_json_string();
    let lines = format!(
        "{{\"step_index\":1,\"type\":\"USER_INPUT\",\"content\":\"first\",\"media\":[{{\"mime_type\":\"image/jpeg\",\"uri\":{}}}]}}\n\
         {{\"step_index\":2,\"type\":\"USER_INPUT\",\"content\":\"second\",\"media\":[{{\"mime_type\":\"image/png\",\"uri\":{}}},{{\"uri\":\"/nonexistent/file.png\"}}]}}\n",
        img1_json, img2_uri_json
    );
    fs::write(&transcript, &lines).expect("write transcript");
    let found = extract_latest_user_media(&transcript.to_string_lossy());
    assert_eq!(found, vec![img2.to_string_lossy().to_string()]);

    let with_step3 = format!(
        "{}{{\"step_index\":3,\"type\":\"USER_INPUT\",\"content\":\"text only\"}}\n",
        lines
    );
    fs::write(&transcript, &with_step3).expect("update transcript");
    assert!(extract_latest_user_media(&transcript.to_string_lossy()).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_normalize_media_uri_handles_unix_and_windows() {
    use zragy::hook_logic::normalize_media_uri;
    assert_eq!(
        normalize_media_uri("file:///data/user/0/img.jpg"),
        "/data/user/0/img.jpg"
    );
    assert_eq!(
        normalize_media_uri("file:///C:/Users/runner/img.png"),
        "C:/Users/runner/img.png"
    );
    assert_eq!(
        normalize_media_uri("file://C:\\Users\\runner\\img.png"),
        "C:\\Users\\runner\\img.png"
    );
    assert_eq!(
        normalize_media_uri("file://localhost/tmp/a.png"),
        "/tmp/a.png"
    );
    assert_eq!(normalize_media_uri("  /tmp/a.png  "), "/tmp/a.png");
}

#[test]
fn test_extract_input_media_combines_hook_payload_and_transcript() {
    use zragy::hook_logic::extract_input_media;
    let dir = temp_dir("input-media-combine");
    let img1 = dir.join("hook_str.jpg");
    let img2 = dir.join("hook_obj.png");
    let img3 = dir.join("transcript_only.webp");
    fs::write(&img1, b"1").expect("write img1");
    fs::write(&img2, b"2").expect("write img2");
    fs::write(&img3, b"3").expect("write img3");
    let transcript = dir.join("transcript.jsonl");
    let img2_uri_json =
        zragy::json::JsonValue::String(format!("file://{}", img2.to_string_lossy()))
            .to_json_string();
    let img3_uri_json =
        zragy::json::JsonValue::String(format!("file://{}", img3.to_string_lossy()))
            .to_json_string();
    let img1_json =
        zragy::json::JsonValue::String(img1.to_string_lossy().to_string()).to_json_string();
    let tlines = format!(
        "{{\"step_index\":1,\"type\":\"USER_INPUT\",\"content\":\"\",\"media\":[{{\"uri\":{}}},{{\"uri\":{}}}]}}\n",
        img2_uri_json, img3_uri_json
    );
    fs::write(&transcript, &tlines).expect("write transcript");

    let hook_json = format!(
        "{{\"attachments\":[{},{{\"uri\":\"/nonexistent/nope.png\"}}],\"media\":[{{\"path\":{}}}]}}",
        img1_json, img2_uri_json
    );
    let input = parse_json(&hook_json).expect("parse hook");
    let found = extract_input_media(&input, &transcript.to_string_lossy());
    assert_eq!(
        found,
        vec![
            img1.to_string_lossy().to_string(),
            img2.to_string_lossy().to_string(),
            img3.to_string_lossy().to_string(),
        ]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_hook_image_only_without_text_does_not_bail_out() {
    let dir = temp_dir("image-only-hook");
    let img = dir.join("shot.jpg");
    fs::write(&img, b"fake-jpeg").expect("write img");
    let mut state = load_relay(&dir, "imgonly1", "neon");
    state.relay_enabled = true;
    save_relay(&dir, &state).expect("save relay");

    let img_json =
        zragy::json::JsonValue::String(img.to_string_lossy().to_string()).to_json_string();
    let payload = format!(
        "{{\"conversationId\":\"imgonly1\",\"invocationNum\":0,\"lastUserInput\":\"\",\"attachments\":[{}]}}",
        img_json
    );
    let out = handle_pre_invocation(&dir, &payload);
    assert_ne!(out, "{}", "image-only turn must not be ignored");
    assert!(out.contains("ZRagy relay ON"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_mcp_relay_chat_allows_empty_message_when_files_present() {
    let dir = temp_dir("mcp-empty-msg-files");
    let img = dir.join("pic.png");
    fs::write(&img, b"fake-png").expect("write img");
    let img_json =
        zragy::json::JsonValue::String(img.to_string_lossy().to_string()).to_json_string();

    let no_files_req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"zragy_relay_chat","arguments":{"session_key":"s1","message":""}}}"#;
    let no_files_resp = handle_rpc_line(&dir, no_files_req).expect("no_files rpc");
    assert!(no_files_resp.contains("message is required"));

    let with_files_req = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"zragy_relay_chat\",\"arguments\":{{\"session_key\":\"s1\",\"message\":\"\",\"files\":[{}]}}}}}}",
        img_json
    );
    let with_files_resp = handle_rpc_line(&dir, &with_files_req).expect("with_files rpc");
    assert!(
        !with_files_resp.contains("message is required"),
        "expected empty message with files to pass validation, got: {}",
        with_files_resp
    );
    assert!(with_files_resp.contains("No Gemini Web accounts connected"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_hook_logout_active_switches_backup_and_all() {
    use zragy::desktop_login::profile_dir_for_email;
    let dir = temp_dir("hook-logout");
    let acc1 = Account {
        id: account_id_from_email("alpha@example.com"),
        email: "alpha@example.com".to_string(),
        cookie: "__Secure-1PSID=dummy_alpha_value_1234567890".to_string(),
        available_models: vec![],
        active_mode_id: String::new(),
        cooldown_until_ms: 0,
        requests_today: 0,
        chars_sent_today: 0,
        chars_recv_today: 0,
        day_key: current_day_key(),
        last_cookie_refresh_ms: 0,
        agent_supported: false,
        graphql_xsrf: String::new(),
        locale: "en".to_string(),
    };
    let acc2 = Account {
        id: account_id_from_email("beta@example.com"),
        email: "beta@example.com".to_string(),
        cookie: "__Secure-1PSID=dummy_beta_value_1234567890".to_string(),
        available_models: vec![],
        active_mode_id: String::new(),
        cooldown_until_ms: 0,
        requests_today: 0,
        chars_sent_today: 0,
        chars_recv_today: 0,
        day_key: current_day_key(),
        last_cookie_refresh_ms: 0,
        agent_supported: false,
        graphql_xsrf: String::new(),
        locale: "en".to_string(),
    };
    save_account(&dir, &acc1).unwrap();
    save_account(&dir, &acc2).unwrap();
    save_config(
        &dir,
        &Config {
            default_model: "auto-best".to_string(),
            default_relay: false,
            active_account_id: acc1.id.clone(),
        },
    )
    .unwrap();
    let prof1 = profile_dir_for_email(&dir, &acc1.email);
    let prof2 = profile_dir_for_email(&dir, &acc2.email);
    fs::create_dir_all(&prof1).unwrap();
    fs::create_dir_all(&prof2).unwrap();

    // 1. Logout active account -> removes acc1 + prof1, promotes acc2
    let out1 = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"lo1","invocationNum":0,"lastUserInput":"/zragy-logout"}"#,
    );
    let parsed1 = parse_json(&out1).expect("parse logout1");
    assert_eq!(
        parsed1.get("terminationBehavior").and_then(|v| v.as_str()),
        Some("terminate")
    );
    assert!(out1.contains("alpha@example.com"));
    assert!(out1.contains("beta@example.com"));
    assert!(!prof1.exists());
    assert!(prof2.exists());
    assert_eq!(load_config(&dir).active_account_id, acc2.id);
    assert_eq!(load_accounts(&dir).len(), 1);

    // 2. Logout all -> clears remaining accounts & profiles dir
    let out2 = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"lo1","invocationNum":0,"lastUserInput":"/zragy-logout all"}"#,
    );
    let parsed2 = parse_json(&out2).expect("parse logout all");
    assert_eq!(
        parsed2.get("terminationBehavior").and_then(|v| v.as_str()),
        Some("terminate")
    );
    assert!(load_accounts(&dir).is_empty());
    assert!(!dir.join("profiles").exists());
    assert!(load_config(&dir).active_account_id.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_guess_mime_type_and_is_video_ext_cover_all_formats() {
    use zragy::gemini_client::{guess_mime_type, is_video_ext};
    assert_eq!(
        guess_mime_type("doc.docx"),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );
    assert_eq!(
        guess_mime_type("sheet.xlsx"),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    );
    assert_eq!(
        guess_mime_type("slides.pptx"),
        "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    );
    assert_eq!(guess_mime_type("paper.pdf"), "application/pdf");
    assert_eq!(guess_mime_type("clip.mp3"), "audio/mpeg");
    assert_eq!(guess_mime_type("voice.m4a"), "audio/mp4");
    assert_eq!(guess_mime_type("note.ogg"), "audio/ogg");
    assert_eq!(guess_mime_type("raw.wav"), "audio/wav");
    assert_eq!(guess_mime_type("vid.mp4"), "video/mp4");
    assert_eq!(guess_mime_type("vid.mov"), "video/quicktime");
    assert_eq!(guess_mime_type("vid.mkv"), "video/x-matroska");
    assert_eq!(guess_mime_type("vid.webm"), "video/webm");
    assert_eq!(guess_mime_type("app.py"), "text/x-python");
    assert_eq!(guess_mime_type("main.rs"), "text/rust");
    assert_eq!(guess_mime_type("Cargo.toml"), "text/plain");
    assert_eq!(guess_mime_type("a.png"), "image/png");
    assert_eq!(guess_mime_type("b.jpg"), "image/jpeg");
    assert!(is_video_ext("a.mp4"));
    assert!(is_video_ext("b.MOV"));
    assert!(is_video_ext("c.mkv"));
    assert!(is_video_ext("d.webm"));
    assert!(!is_video_ext("a.png"));
    assert!(!is_video_ext("a.mp3"));
    assert!(!is_video_ext("a.pdf"));
}

#[test]
fn test_agent_graphql_extracts_generated_images_only_from_response() {
    use zragy::gemini_client::parse_graphql_agent_reply;

    let stream = r#"[{"data":{"generate":{"conversationId":"c_img1","requestId":"r_1","turn":{"request":{"query":{"attachments":[{"servingUrl":"https://lh3.googleusercontent.com/gg-dl/REQUEST_SHOULD_BE_IGNORED"}]}},"response":{"selectedResponseId":"rc_img1","modelResponses":[{"responseId":"rc_img1","markdownResponse":"Ini hasil gambarnya [cite: 1]\nhttp://googleusercontent.com/image_generation_content/0_14"}],"selectedParsedResponse":{"constrainedChildren":[{"text":"Ini hasil gambarnya "},{"generatedImageContent":[{"image":{"fileAttachment":{"servingUrl":"https://lh3.googleusercontent.com/gg-dl/GENERATED_IMG_1"}}}]}]}}}}}}]"#;
    let reply = parse_graphql_agent_reply(stream, "", "", "").expect("parse agent image reply");
    assert_eq!(reply.conversation_id, "c_img1");
    assert_eq!(reply.text, "Ini hasil gambarnya");
    assert_eq!(reply.images.len(), 1);
    assert_eq!(
        reply.images[0].url,
        "https://lh3.googleusercontent.com/gg-dl/GENERATED_IMG_1"
    );

    // Image-only turn where markdownResponse contains only the stripped placeholder URL.
    let img_only = r#"[{"data":{"generate":{"conversationId":"c_img2","turn":{"response":{"selectedResponseId":"rc_img2","modelResponses":[{"responseId":"rc_img2","markdownResponse":"http://googleusercontent.com/image_generation_content/0_14"}],"selectedParsedResponse":{"constrainedChildren":[{"generatedImageContent":[{"image":{"fileAttachment":{"servingUrl":"https://lh3.googleusercontent.com/gg-dl/GENERATED_IMG_ONLY"}}}]}]}}}}}}]"#;
    let reply2 = parse_graphql_agent_reply(img_only, "", "", "").expect("parse image-only agent");
    assert_eq!(reply2.images.len(), 1);
    assert_eq!(
        reply2.images[0].url,
        "https://lh3.googleusercontent.com/gg-dl/GENERATED_IMG_ONLY"
    );
    assert!(!reply2.text.is_empty());
}

#[test]
fn test_path_to_file_uri_and_prune_preview_cache() {
    use zragy::storage::{path_to_file_uri, prune_preview_cache};

    assert_eq!(
        path_to_file_uri("/data/user/0/cache/img 1.png"),
        "file:///data/user/0/cache/img%201.png"
    );
    assert_eq!(
        path_to_file_uri(r"C:\Users\Dev Name\pic#1%a.png"),
        "file:///C:/Users/Dev%20Name/pic%231%25a.png"
    );

    let dir = temp_dir("prune-cache");
    for i in 0..5 {
        let p = dir.join(format!("item-{}.png", i));
        fs::write(&p, format!("data-{}", i)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    prune_preview_cache(&dir, 2);
    let mut left: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    left.sort();
    assert_eq!(left.len(), 2);
    assert_eq!(left, vec!["item-3.png", "item-4.png"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_preview_media_save_and_hook_commands() {
    use zragy::storage::{save_preview_media_to_gallery, save_relay};

    let base = temp_dir("preview-save");
    let cache = zragy::storage::preview_cache_dir(&base);
    let pics = base.join("out-pics");
    let vids = base.join("out-vids");
    fs::create_dir_all(&cache).unwrap();

    let img_src = cache.join("zragy-img-test.png");
    let vid_src = cache.join("zragy-veo-test.mp4");
    fs::write(&img_src, b"PNGDATA").unwrap();
    fs::write(&vid_src, b"MP4DATA").unwrap();

    std::env::set_var("ZRAGY_MEDIA_DIR", &pics);
    std::env::set_var("ZRAGY_VIDEO_DIR", &vids);

    // Empty preview state returns clear error.
    let empty_res = handle_pre_invocation(
        &base,
        r#"{"conversationId":"prev-empty","invocationNum":0,"lastUserInput":"/zragy save"}"#,
    );
    assert!(empty_res.contains("Belum ada preview"));
    assert!(empty_res.contains("\"terminate\""));

    // Seed relay with both image and video previews.
    let mut st = load_relay(&base, "prev-sess", "auto-best");
    st.relay_enabled = true;
    st.gemini_conversation_id = "c_prev123".to_string();
    st.last_preview_media = vec![
        img_src.to_string_lossy().to_string(),
        vid_src.to_string_lossy().to_string(),
    ];
    save_relay(&base, &st).unwrap();

    // /zragy-off preserves last_preview_media.
    let _ = handle_pre_invocation(
        &base,
        r#"{"conversationId":"prev-sess","invocationNum":0,"lastUserInput":"/zragy-off"}"#,
    );
    let after_off = load_relay(&base, "prev-sess", "auto-best");
    assert_eq!(after_off.last_preview_media.len(), 2);

    // /zragy-save 1 routes image to ZRAGY_MEDIA_DIR.
    let save1 = handle_pre_invocation(
        &base,
        r#"{"conversationId":"prev-sess","invocationNum":0,"lastUserInput":"/zragy-save 1"}"#,
    );
    assert!(save1.contains("Disimpan ke Galeri"));
    assert!(pics.join("zragy-img-test.png").is_file());
    assert!(!vids.join("zragy-img-test.png").exists());

    // /zragy save 2 routes video to ZRAGY_VIDEO_DIR.
    let save2 = handle_pre_invocation(
        &base,
        r#"{"conversationId":"prev-sess","invocationNum":0,"lastUserInput":"/zragy save 2"}"#,
    );
    assert!(save2.contains("Disimpan ke Galeri"));
    assert!(vids.join("zragy-veo-test.mp4").is_file());
    assert!(!pics.join("zragy-veo-test.mp4").exists());

    // Duplicate save creates suffixed copy instead of overwriting.
    let dup = save_preview_media_to_gallery(&after_off.last_preview_media, "1").unwrap();
    assert_eq!(dup[0].0, "zragy-img-test-2.png");
    assert!(pics.join("zragy-img-test-2.png").is_file());

    // Missing file error.
    let missing_err = save_preview_media_to_gallery(
        &[cache.join("nope.png").to_string_lossy().to_string()],
        "",
    );
    assert!(missing_err.is_err());

    // /zragy-reset clears last_preview_media.
    let _ = handle_pre_invocation(
        &base,
        r#"{"conversationId":"prev-sess","invocationNum":0,"lastUserInput":"/zragy-reset"}"#,
    );
    let after_reset = load_relay(&base, "prev-sess", "auto-best");
    assert!(after_reset.last_preview_media.is_empty());

    std::env::remove_var("ZRAGY_MEDIA_DIR");
    std::env::remove_var("ZRAGY_VIDEO_DIR");
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_hook_banana_direct_confirmation() {
    let base = temp_dir("banana-direct");
    let acc_dir = base.join("accounts");
    fs::create_dir_all(&acc_dir).unwrap();
    fs::write(
        acc_dir.join("acc1.json"),
        r#"{"id":"acc1","email":"u@gmail.com","cookie":"__Secure-1PSID=FAKE_TEST_COOKIE_123456","available_models":[]}"#,
    )
    .unwrap();
    let out = handle_pre_invocation(
        &base,
        r#"{"conversationId":"banana1","invocationNum":0,"lastUserInput":"/zragy-banana"}"#,
    );
    assert!(out.contains("Nano Banana 3 ON (direct 0-token)"));
    assert!(out.contains("/zragy save"));
    assert!(out.contains("\"terminate\""));
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_clean_reply_text_strips_agent_tags_and_collapses_blanks() {
    let raw = "Ini hasilnya:\n\n\n\n\n\nhttp://googleusercontent.com/image_generation_content/0_14\n\n\n\n<StyleElicitation />\n<styleelicitation/>\n\n\nSelesai.";
    let cleaned = clean_reply_text(raw);
    assert!(!cleaned.contains("StyleElicitation"));
    assert!(!cleaned.contains("styleelicitation"));
    assert!(!cleaned.contains("image_generation_content"));
    assert!(!cleaned.contains("\n\n\n"));
    assert_eq!(cleaned, "Ini hasilnya:\n\nSelesai.");

    let with_fence = "Contoh:\n```tsx\n<StyleElicitation />\n\n\nconst x = 1;\n```\n\n\n\n<StyleElicitation />\n\n\nAkhir.";
    let cleaned_fence = clean_reply_text(with_fence);
    assert!(cleaned_fence.contains("```tsx\n<StyleElicitation />\n\n\nconst x = 1;\n```"));
    assert!(cleaned_fence.ends_with("```\n\nAkhir."));

    let with_code_ref = "```python?code_reference&code_event_index=1\nprint(1)\n```";
    assert_eq!(clean_reply_text(with_code_ref), "```python\nprint(1)\n```");
}

#[test]
fn test_other_slash_commands_bypass_to_local() {
    use zragy::hook_logic::is_other_slash_command;
    use zragy::storage::save_relay;

    for yes in [
        "/compact",
        "/plan buat fitur",
        "/goal",
        "/schedule",
        "/grill-me",
        "/plugin",
    ] {
        assert!(is_other_slash_command(yes), "expected bypass for {}", yes);
    }
    for no in [
        "/zragy",
        "/zragy-neon",
        "/zragy-off",
        "/storage/emulated/0/a.txt",
        "/",
        "//comment",
        "halo",
    ] {
        assert!(!is_other_slash_command(no), "expected non-bypass for {}", no);
    }

    let base = temp_dir("slash-bypass");
    let acc_dir = base.join("accounts");
    fs::create_dir_all(&acc_dir).unwrap();
    fs::write(
        acc_dir.join("acc1.json"),
        r#"{"id":"acc1","email":"u@gmail.com","cookie":"__Secure-1PSID=FAKE_TEST_COOKIE_123456","available_models":[]}"#,
    )
    .unwrap();

    let mut st = load_relay(&base, "bypass-on", "neon");
    st.relay_enabled = true;
    st.gemini_conversation_id = "c_bypass".to_string();
    save_relay(&base, &st).unwrap();

    let out_compact = handle_pre_invocation(
        &base,
        r#"{"conversationId":"bypass-on","invocationNum":0,"lastUserInput":"/compact"}"#,
    );
    assert_eq!(out_compact, "{}");
    let out_plan = handle_pre_invocation(
        &base,
        r#"{"conversationId":"bypass-on","invocationNum":0,"lastUserInput":"/plan review kode"}"#,
    );
    assert_eq!(out_plan, "{}");

    // New chat with default_relay=true and /plan must bypass and keep relay OFF.
    let mut cfg = load_config(&base);
    cfg.default_relay = true;
    save_config(&base, &cfg).unwrap();

    let out_new = handle_pre_invocation(
        &base,
        r#"{"conversationId":"bypass-new","invocationNum":0,"initialNumSteps":1,"lastUserInput":"/plan cek kode"}"#,
    );
    assert_eq!(out_new, "{}");
    let new_state = load_relay(&base, "bypass-new", "neon");
    assert!(!new_state.relay_enabled);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_banana_default_media_prompt() {
    use zragy::hook_logic::{DEFAULT_BANANA_MEDIA_PROMPT, DEFAULT_MEDIA_PROMPT};

    assert!(!DEFAULT_BANANA_MEDIA_PROMPT.trim().is_empty());
    assert_ne!(DEFAULT_BANANA_MEDIA_PROMPT, DEFAULT_MEDIA_PROMPT);
    assert!(!DEFAULT_BANANA_MEDIA_PROMPT.contains("Analyze"));
}

#[test]
fn test_guess_mime_type_extended_office_and_images() {
    assert_eq!(guess_mime_type("legacy.doc"), "application/msword");
    assert_eq!(guess_mime_type("LEGACY.DOC"), "application/msword");
    assert_eq!(guess_mime_type("sheet.xls"), "application/vnd.ms-excel");
    assert_eq!(guess_mime_type("SHEET.XLS"), "application/vnd.ms-excel");
    assert_eq!(guess_mime_type("deck.ppt"), "application/vnd.ms-powerpoint");
    assert_eq!(
        guess_mime_type("macro.docm"),
        "application/vnd.ms-word.document.macroEnabled.12"
    );
    assert_eq!(
        guess_mime_type("macro.xlsm"),
        "application/vnd.ms-excel.sheet.macroEnabled.12"
    );
    assert_eq!(
        guess_mime_type("bin.xlsb"),
        "application/vnd.ms-excel.sheet.binary.macroEnabled.12"
    );
    assert_eq!(
        guess_mime_type("macro.pptm"),
        "application/vnd.ms-powerpoint.presentation.macroEnabled.12"
    );
    assert_eq!(
        guess_mime_type("notes.odt"),
        "application/vnd.oasis.opendocument.text"
    );
    assert_eq!(
        guess_mime_type("calc.ods"),
        "application/vnd.oasis.opendocument.spreadsheet"
    );
    assert_eq!(
        guess_mime_type("slides.odp"),
        "application/vnd.oasis.opendocument.presentation"
    );
    assert_eq!(guess_mime_type("rich.rtf"), "application/rtf");
    assert_eq!(guess_mime_type("data.tsv"), "text/plain");
    assert_eq!(guess_mime_type("pic.bmp"), "image/bmp");
    assert_eq!(guess_mime_type("iphone.heic"), "image/heic");
    assert_eq!(guess_mime_type("iphone.heif"), "image/heif");
}

#[test]
fn test_mcp_tools_list_preview_first_and_task_start_session_key() {
    let dir = temp_dir("mcp-preview-schema");
    let resp = handle_rpc_line(&dir, r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#)
        .expect("tools/list response");
    let val = parse_json(&resp).expect("parse tools/list json");
    let tools = val
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(|t| t.as_array())
        .expect("tools array");
    assert_eq!(tools.len(), 9);

    let find_tool = |name: &str| {
        tools
            .iter()
            .find(|t| t.get("name").and_then(|v| v.as_str()) == Some(name))
            .expect(name)
    };

    let task_start = find_tool("zragy_task_start");
    let ts_props = task_start
        .get("inputSchema")
        .and_then(|s| s.get("properties"))
        .expect("task_start properties");
    assert!(ts_props.get("session_key").is_some());

    let gen_img_desc = find_tool("zragy_generate_image")
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert!(gen_img_desc.contains("cache/previews/"));
    assert!(gen_img_desc.contains("/zragy save"));
    assert!(!gen_img_desc.contains("/storage/emulated/0/Pictures/ZRagy/"));

    let gen_vid_desc = find_tool("zragy_generate_video")
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert!(gen_vid_desc.contains("cache/previews/"));
    assert!(gen_vid_desc.contains("/zragy save"));
    assert!(!gen_vid_desc.contains("/storage/emulated/0/Movies/ZRagy/"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_latest_transcript_step_index_supports_camel_and_snake_case() {
    use zragy::hook_logic::latest_transcript_step_index;
    let dir = temp_dir("step-index-dual");
    let tpath = dir.join("transcript.jsonl");
    fs::write(
        &tpath,
        concat!(
            r#"{"step_index":4,"type":"USER_INPUT","content":"a"}"#,
            "\n",
            r#"{"stepIndex":7,"type":"PLANNER_RESPONSE","content":"b"}"#,
        ),
    )
    .expect("write transcript");
    assert_eq!(latest_transcript_step_index(tpath.to_str().unwrap()), 7);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_desktop_packaging_and_launcher_hardening() {
    let root = env!("CARGO_MANIFEST_DIR");
    let setup_cmd = fs::read_to_string(format!("{}/scripts/zragy-setup.cmd", root))
        .expect("read zragy-setup.cmd");
    assert!(setup_cmd.contains("UTF8Encoding]::new($false)"));
    assert!(!setup_cmd.contains("Set-Content -Path"));
    assert!(!setup_cmd.contains("echo %VER%>"));
    assert!(setup_cmd.contains("$env:HOOK_EXE"));

    let run_sh = fs::read_to_string(format!("{}/scripts/zragy-run.sh", root))
        .expect("read zragy-run.sh");
    assert!(run_sh.contains("tr -d '\\r\\n'"));
    assert!(run_sh.contains("IS_ANDROID_BIONIC"));

    let pack_py = fs::read_to_string(format!("{}/pack_plugin.py", root))
        .expect("read pack_plugin.py");
    assert!(pack_py.contains("scripts/zragy-setup.cmd"));
    assert!(pack_py.contains("README.id.md"));

    let release_yml = fs::read_to_string(format!("{}/.github/workflows/release.yml", root))
        .expect("read release.yml");
    assert!(release_yml.contains("UTF8Encoding]::new($false)"));
    assert!(release_yml.contains("scripts/zragy-setup.cmd"));
    assert!(release_yml.contains("README.id.md"));
}

#[test]
fn test_mcp_banana_and_veo_footer_formatting() {
    use zragy::gemini_client::{GeneratedImage, VideoGenerationResult};
    use zragy::mcp::{
        format_banana_mcp_output, format_mcp_footer, format_veo_pending_output,
        format_veo_poll_output,
    };

    let dir = temp_dir("mcp-media-footers");
    let img_path = dir.join("banana-preview.png");
    let mp4_path = dir.join("veo-preview.mp4");
    let thumb_path = dir.join("veo-thumb.jpg");
    fs::write(&img_path, b"png").expect("write dummy png");
    fs::write(&mp4_path, b"mp4bytes").expect("write dummy mp4");
    fs::write(&thumb_path, b"jpg").expect("write dummy jpg");

    let banana_footer = format_mcp_footer("banana");
    let veo_footer = format_mcp_footer("veo");
    assert_eq!(banana_footer, "\n\n> [ZRagy | banana | mcp]");
    assert_eq!(veo_footer, "\n\n> [ZRagy | veo | mcp]");
    assert!(!banana_footer.contains("0 Antigravity tokens"));
    assert!(!veo_footer.contains("0 Antigravity tokens"));

    let images = vec![GeneratedImage {
        url: "https://example.invalid/img.png".to_string(),
        alt: "Preview".to_string(),
        saved_path: Some(img_path.to_string_lossy().to_string()),
    }];
    let banana_out = format_banana_mcp_output("Gambar siap.", &images);
    assert!(banana_out.contains("Gambar siap."));
    assert!(banana_out.contains("![Gemini Preview 1](file:///"));
    assert!(banana_out.contains("/zragy save"));
    assert!(banana_out.ends_with("\n\n> [ZRagy | banana | mcp]"));

    let banana_empty = format_banana_mcp_output("Tanpa preview.", &[]);
    assert!(banana_empty.ends_with("\n\n> [ZRagy | banana | mcp]"));

    let veo_pending = format_veo_pending_output("Video sedang diproses", "c_veo123");
    assert!(veo_pending.contains("conversation_id: `c_veo123`"));
    assert!(veo_pending.contains("status: `pending`"));
    assert!(veo_pending.ends_with("\n\n> [ZRagy | veo | mcp]"));

    let veo_done = format_veo_poll_output(&VideoGenerationResult {
        conversation_id: "c_veo456".to_string(),
        status: "done".to_string(),
        message: "Video siap.".to_string(),
        saved_path: Some(mp4_path.to_string_lossy().to_string()),
        thumbnail_path: Some(thumb_path.to_string_lossy().to_string()),
    });
    assert!(veo_done.contains("![Veo Video Preview](file:///"));
    assert!(veo_done.contains("Putar Preview Video"));
    assert!(veo_done.contains("/zragy save"));
    assert!(veo_done.contains("conversation_id: `c_veo456`"));
    assert!(veo_done.ends_with("\n\n> [ZRagy | veo | mcp]"));

    let veo_still_pending = format_veo_poll_output(&VideoGenerationResult {
        conversation_id: "c_veo789".to_string(),
        status: "pending".to_string(),
        message: "Masih diproses.".to_string(),
        saved_path: None,
        thumbnail_path: None,
    });
    assert!(veo_still_pending.contains("status: `pending`"));
    assert!(veo_still_pending.contains("conversation_id: `c_veo789`"));
    assert!(veo_still_pending.ends_with("\n\n> [ZRagy | veo | mcp]"));

    let _ = fs::remove_dir_all(&dir);
}
