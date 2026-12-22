use std::fs;
use std::path::PathBuf;
use zragy::gemini_client::{extract_email_from_html, parse_models_from_batchexecute, pick_model};
use zragy::hook_logic::handle_pre_invocation;
use zragy::json::parse_json;
use zragy::mcp::handle_rpc_line;
use zragy::storage::{
    account_id_from_email, current_day_key, load_accounts, load_relay, mark_rate_limited_429,
    now_ms, parse_netscape_cookies_txt, pick_ready_account, save_account, Account,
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

    // local-exec intent while ON warns user
    let out_warn = handle_pre_invocation(
        &dir,
        r#"{"conversationId":"conv1","invocationNum":0,"lastUserInput":"edit main.rs lalu build"}"#,
    );
    assert!(out_warn.contains("/zragy-off"));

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
    assert_eq!(tools.len(), 6);

    let notif = handle_rpc_line(
        &dir,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    );
    assert!(notif.is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_model_parser_and_email_extract() {
    let sample = r#"[[["wrb.fr","otAQ7b","[[[\"0123456789abcdef\",\"Gemini Helium\"],[\"fedcba9876543210\",\"Gemini Carbon\"]]]"]]]"#;
    let models = parse_models_from_batchexecute(sample);
    assert_eq!(models.len(), 2);
    let best = pick_model(&models, "auto-best").expect("auto-best");
    assert_eq!(best.slug, "gemini-carbon");

    let html = r#"<script>window.x={"oPEP7c":"tester@gmail.com"};</script>"#;
    assert_eq!(extract_email_from_html(html).as_deref(), Some("tester@gmail.com"));
}
