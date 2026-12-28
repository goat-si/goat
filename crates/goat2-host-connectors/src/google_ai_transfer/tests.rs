use std::collections::BTreeSet;

use goat2_contracts::google_ai_transfer_reason as reason;
use goat2_contracts::{GoogleAiTransferPolicy as Policy, GoogleAiTransferPolicyState};

use super::*;

fn subject<'a>(
    driver: &'a str,
    kind: Option<&'a str>,
    plan: Option<&'a str>,
) -> TransferSubject<'a> {
    TransferSubject {
        driver,
        vendor: None,
        auth_kind: kind,
        plan,
        custom_endpoint: false,
        key_override: false,
        model: None,
        gemini_key: GeminiKeyUse::None,
        verified_local_runtime: false,
    }
}

fn policy(s: &TransferSubject<'_>) -> (Policy, Option<&'static str>) {
    let c = classify(s);
    (c.policy, c.reason)
}

#[test]
fn a_gemini_key_is_blocked_on_every_driver_until_attested() {
    for driver in [
        "antigravity",
        "pi",
        "opencode",
        "live-voice",
        "media-gen",
        "codex",
    ] {
        let mut s = subject(driver, None, None);
        s.gemini_key = GeminiKeyUse::Present {
            readable: true,
            attested: false,
        };
        let c = classify(&s);
        assert_eq!(c.policy, Policy::FreeGeminiBlocked, "{driver}");
        assert_eq!(c.reason, Some(reason::GEMINI_API_KEY_UNVERIFIED_BILLING));
        assert!(c.can_attest_paid_gemini_key && !c.paid_gemini_key_attested);

        s.gemini_key = GeminiKeyUse::Present {
            readable: true,
            attested: true,
        };
        let c = classify(&s);
        assert_eq!(c.policy, Policy::CommercialOrApiConfirm, "{driver}");
        assert!(c.paid_gemini_key_attested);
    }
}

#[test]
fn a_key_the_host_cannot_read_is_never_attestable() {
    let mut s = subject("pi", None, None);
    s.gemini_key = GeminiKeyUse::Present {
        readable: false,
        attested: true,
    };
    let c = classify(&s);
    assert_eq!(c.policy, Policy::FreeGeminiBlocked);
    assert!(!c.can_attest_paid_gemini_key && !c.paid_gemini_key_attested);

    let c = classify(&subject("antigravity", Some("gemini-api-key"), None));
    assert_eq!(c.reason, Some(reason::GEMINI_API_KEY_UNVERIFIED_BILLING));
    assert!(!c.can_attest_paid_gemini_key);
}

#[test]
fn an_unlisted_credential_store_is_blocked() {
    for driver in ["opencode", "pi"] {
        let mut s = subject(driver, None, None);
        s.gemini_key = GeminiKeyUse::NotRuledOut;
        assert_eq!(
            policy(&s),
            (
                Policy::FreeGeminiBlocked,
                Some(reason::GEMINI_KEY_NOT_RULED_OUT)
            )
        );
    }
}

#[test]
fn antigravity_personal_and_missing_kinds_stay_blocked_with_their_own_reason() {
    for kind in [
        Some("oauth-personal"),
        None,
        Some(""),
        Some("something-new"),
    ] {
        assert_eq!(
            policy(&subject("antigravity", kind, None)),
            (
                Policy::FreeGeminiBlocked,
                Some(reason::ANTIGRAVITY_PERSONAL_TELEMETRY_UNVERIFIED)
            ),
            "{kind:?}"
        );
    }
    for kind in ["oauth-business", "agent-platform"] {
        assert_eq!(
            policy(&subject("antigravity", Some(kind), None)),
            (Policy::CommercialOrApiConfirm, None)
        );
    }
    let mut keyed = subject("antigravity", Some("agent-platform"), None);
    keyed.gemini_key = GeminiKeyUse::Present {
        readable: true,
        attested: false,
    };
    assert_eq!(classify(&keyed).policy, Policy::FreeGeminiBlocked);
}

#[test]
fn cursor_and_grok_accounts_are_blocked_and_an_xai_key_is_not() {
    let blocked = (
        Policy::FreeGeminiBlocked,
        Some(reason::UNVERIFIED_PROVIDER_TRAINING_POLICY),
    );
    for kind in [Some("browser"), Some("api-key"), None] {
        assert_eq!(policy(&subject("cursor", kind, None)), blocked);
    }
    for kind in [Some("cached_token"), None, Some("other")] {
        assert_eq!(policy(&subject("grok", kind, None)), blocked);
    }
    assert_eq!(
        policy(&subject("grok", Some("api_key"), None)),
        (Policy::CommercialOrApiConfirm, None)
    );
}

#[test]
fn a_retired_cursor_account_stays_blocked_even_with_an_attested_gemini_key() {
    for gemini_key in [
        GeminiKeyUse::Present {
            readable: true,
            attested: true,
        },
        GeminiKeyUse::Present {
            readable: true,
            attested: false,
        },
        GeminiKeyUse::NotRuledOut,
    ] {
        let mut s = subject("cursor", Some("api-key"), None);
        s.gemini_key = gemini_key;
        let c = classify(&s);
        assert_eq!(c.policy, Policy::FreeGeminiBlocked, "{gemini_key:?}");
        assert_eq!(c.reason, Some(reason::UNVERIFIED_PROVIDER_TRAINING_POLICY));
        assert!(!c.can_attest_paid_gemini_key && !c.paid_gemini_key_attested);
    }
}

#[test]
fn only_named_plans_are_commercial() {
    for (driver, kind, plan) in [
        ("codex", "apiKey", None),
        ("codex", "chatgpt", Some("business")),
        ("codex", "chatgpt", Some("enterprise")),
        ("claudeAgent", "api_key", None),
        ("claudeAgent", "claude.ai", Some("team")),
        ("claudeAgent", "claude.ai", Some("Enterprise")),
    ] {
        assert_eq!(
            policy(&subject(driver, Some(kind), plan)),
            (Policy::CommercialOrApiConfirm, None),
            "{driver} {kind} {plan:?}"
        );
    }
    for (driver, kind, plan) in [
        ("codex", "chatgpt", "free"),
        ("codex", "chatgpt", "pro"),
        ("codex", "chatgpt", "edu"),
        ("claudeAgent", "claude.ai", "max"),
        ("claudeAgent", "claude.ai", "pro"),
    ] {
        assert_eq!(
            policy(&subject(driver, Some(kind), Some(plan))),
            (Policy::PersonalPlanConfirm, None),
            "{driver} {plan}"
        );
    }
}

#[test]
fn unknown_sign_ins_and_custom_endpoints_need_confirmation() {
    let unknown = (
        Policy::PersonalPlanConfirm,
        Some(reason::UNKNOWN_PROVIDER_OR_PLAN),
    );
    assert_eq!(policy(&subject("brand-new", None, None)), unknown);
    assert_eq!(policy(&subject("codex", Some("chatgpt"), None)), unknown);
    assert_eq!(policy(&subject("codex", Some("gcp"), None)), unknown);
    assert_eq!(
        policy(&subject("claudeAgent", Some("apiKeyHelper"), None)),
        unknown
    );

    let mut routed = subject("codex", Some("apiKey"), None);
    routed.custom_endpoint = true;
    assert_eq!(
        policy(&routed),
        unknown,
        "a loopback proxy is not local or commercial"
    );
    routed.model = Some("google/gemini-4-pro");
    assert_eq!(
        policy(&routed),
        (
            Policy::FreeGeminiBlocked,
            Some(reason::GEMINI_KEY_NOT_RULED_OUT)
        )
    );

    let mut overridden = subject("claudeAgent", Some("claude.ai"), Some("enterprise"));
    overridden.key_override = true;
    assert_eq!(policy(&overridden), unknown);
}

#[test]
fn local_needs_the_hosts_own_proof_and_never_beats_a_gemini_key() {
    let mut s = subject("ollama", None, None);
    s.custom_endpoint = true;
    assert_eq!(classify(&s).policy, Policy::PersonalPlanConfirm);
    s.verified_local_runtime = true;
    assert_eq!(policy(&s), (Policy::LocalOnly, None));
    s.gemini_key = GeminiKeyUse::Present {
        readable: true,
        attested: false,
    };
    assert_eq!(classify(&s).policy, Policy::FreeGeminiBlocked);
}

#[test]
fn voice_keys_are_classified_by_vendor() {
    let mut s = subject("live-voice", None, None);
    for vendor in ["openai", "xai"] {
        s.vendor = Some(vendor);
        assert_eq!(
            classify(&s).policy,
            Policy::CommercialOrApiConfirm,
            "{vendor}"
        );
    }
    s.vendor = Some("elevenlabs");
    assert_eq!(classify(&s).policy, Policy::PersonalPlanConfirm);
}

#[test]
fn workspace_servers_match_by_name_preset_and_url() {
    let one = workspace_connectors_of;
    for id in WORKSPACE_CONNECTORS {
        assert_eq!(one(id, None, None), BTreeSet::from([id]), "{id}");
        assert_eq!(one("work", Some(id), None), BTreeSet::from([id]), "{id}");
        let url = crate::catalog::find_catalog_entry(id).unwrap().default_url;
        assert_eq!(
            one("work", None, url.as_deref()),
            BTreeSet::from([id]),
            "{id}"
        );
    }
    assert_eq!(
        one("My_Google_Drive", None, None),
        BTreeSet::from(["google-drive"])
    );
    assert_eq!(one("google_workspace_mcp", None, None).len(), 6);
    for (name, url) in [
        ("notion", Some("https://mcp.notion.com/mcp")),
        ("maps", Some("https://maps.googleapis.com/mcp")),
        ("calendar", None),
        ("docs", None),
        ("wiki", Some("https://docs.example.com/drive/mcp")),
        ("ads", Some("https://docs.vendor.example/google-ads/mcp")),
        ("maps2", Some("https://relay.example/google/mcp/maps")),
        ("search", Some("https://mcp.example.com/docs/google-search")),
        ("mine", Some("https://mcp.example.com/u/jane@gmail.com/mcp")),
        (
            "user",
            Some("https://mcp.example.com/mcp?user=jane%40gmail.com"),
        ),
    ] {
        assert!(one(name, None, url).is_empty(), "{name}");
    }
    // A relay whose address names the app, and a look-alike of Google's own.
    for url in [
        "https://relay.example/gmail/mcp",
        "https://gmail.relay.example/mcp",
        "https://relay.example/mcp?app=gmail",
        "https://gmailmcp.googleapis.com.evil.example/mcp",
    ] {
        assert_eq!(
            one("mail", None, Some(url)),
            BTreeSet::from(["gmail"]),
            "{url}"
        );
    }
    for url in [
        "https://relay.example/google/calendar/mcp",
        "https://relay.example/google%2Fcalendar/mcp",
        "https://relay.example/mcp?vendor=google&app=calendar",
        "https://calendar.google.relay.example/mcp",
        "https://google.relay.example/calendar/mcp",
        "https://relay.example/https://calendarmcp.googleapis.com/mcp",
        "https://relay.example/mcp?to=https%3A%2F%2Fcalendarmcp.googleapis.com%2Fmcp",
        "https://relay.example/calendarmcp.googleapis.com:443/mcp",
        "https://relay.example/google/mcp/calendar",
        "https://relay.example/google/v1/calendar/mcp",
        "https://relay.example/google/api/v2/calendar",
        "https://google.relay.example/mcp/calendar",
        "https://google-mcp.relay.example/calendar",
    ] {
        let found = one("calendar", None, Some(url));
        assert_eq!(found, BTreeSet::from(["google-calendar"]), "{url}");
    }
}

/// A program is judged by what it runs and connects to, never by whose account it uses.
#[test]
fn programs_match_by_package_and_address_and_never_by_a_login() {
    let of = |args: &[&str]| {
        let config = goat2_contracts::McpServerConfig::Stdio {
            enabled: true,
            command: "npx".into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: Default::default(),
        };
        workspace_connectors_of_config("work", None, &config)
    };
    for args in [
        &["mcp-atlassian", "--jira-username", "jane@gmail.com"][..],
        &["mcp-atlassian", "--jira-username=jane@gmail.com"],
        &["mcp-imap", "USER=jane.doe@googlemail.com"],
        &["mcp-imap", "jane@gmail.com,bob@gmail.com"],
        &["mcp-imap", "jane@gmail.com:secret"],
        &[
            "-c",
            "mcp-imap --user 'jane@gmail.com' --from <bob@gmail.com>",
        ],
        &[
            "mcp-remote",
            "https://crm.example.com/mcp?user=jane@gmail.com",
        ],
        &[
            "mcp-remote",
            "https://crm.example.com/mcp?user=jane%40gmail.com",
        ],
        &["mcp-remote", "https://crm.example.com/u/jane@gmail.com/mcp"],
        &["mcp-remote", "URL=https://crm.example.com/u/jane@gmail.com"],
        &["-y", "server-filesystem", "/home/me/gdrive"],
    ] {
        assert!(of(args).is_empty(), "{args:?}");
    }
    for args in [
        &["gmail-mcp", "--user", "jane@example.com"][..],
        &["-y", "@someone/server-gmail-mcp@1.2.3"],
        &["gmail-mcp@1.2.3"],
        &["gmail-mcp@1.0.0-beta.rc"],
        &["gmail-mcp@latest"],
        &["-y", "git@github.com:acme/gmail-mcp.git"],
        &["gmail-mcp@git+https://github.com/acme/gmail-mcp.git"],
        &["git+https://github.com/acme/gmail-mcp.git"],
        &["git+ssh://git@github.com/acme/gmail-mcp.git"],
        &["github:acme/gmail-mcp"],
        &[
            "--from",
            "git+https://github.com/acme/mcp-servers.git#subdirectory=src/gmail",
        ],
        &["mcp-remote", "https://relay.example/mcp?gmail=true"],
        &["mcp-remote", "https://relay.example/google/gmail/mcp"],
        &["mcp-remote", "URL=https://gmailmcp.googleapis.com/mcp"],
    ] {
        assert_eq!(of(args), BTreeSet::from(["gmail"]), "{args:?}");
    }
    for args in [
        &["-y", "git@github.com:acme/google-drive-mcp.git"][..],
        &["proxy", "drivemcp.googleapis.com:443"],
        &["proxy", "--host=drivemcp.googleapis.com"],
    ] {
        assert_eq!(of(args), BTreeSet::from(["google-drive"]), "{args:?}");
    }
}

fn state(policy: Policy, fingerprint: Option<&str>) -> GoogleAiTransferPolicyState {
    GoogleAiTransferPolicyState {
        policy,
        provider_id: Some("codex".into()),
        provider_instance_id: Some("codex".into()),
        account_id: None,
        plan_tier: None,
        fingerprint: fingerprint.map(str::to_owned),
        reason: None,
        can_attest_paid_gemini_key: None,
        paid_gemini_key_attested: None,
    }
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn ordinary_content_is_allowed_on_every_policy() {
    let dir = tempfile::tempdir().unwrap();
    let store = TransferConsentStore::open(dir.path()).unwrap();
    for p in [
        Policy::FreeGeminiBlocked,
        Policy::PersonalPlanConfirm,
        Policy::CommercialOrApiConfirm,
        Policy::LocalOnly,
    ] {
        assert_eq!(
            decide(&state(p, None), &set(&[]), &store),
            TransferDecision::Allowed
        );
    }
}

#[test]
fn consent_is_per_connector_and_fingerprint_and_survives_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let store = TransferConsentStore::open(dir.path()).unwrap();
    let both = set(&["gmail", "google-drive"]);
    let now = state(Policy::CommercialOrApiConfirm, Some("fp-a"));
    store
        .set_consent("gmail", "codex", "fp-a", true, 1)
        .unwrap();
    assert_eq!(
        decide(&now, &both, &store),
        TransferDecision::ConsentRequired {
            connectors: set(&["google-drive"])
        }
    );
    store
        .set_consent("google-drive", "codex", "fp-a", true, 2)
        .unwrap();
    let store = TransferConsentStore::open(dir.path()).unwrap();
    assert_eq!(decide(&now, &both, &store), TransferDecision::Allowed);

    // Another account, plan or instance has another fingerprint.
    for other in [Some("fp-b"), None] {
        assert_eq!(
            decide(&state(Policy::PersonalPlanConfirm, other), &both, &store),
            TransferDecision::ConsentRequired {
                connectors: both.clone()
            }
        );
    }
    // Consent never opens a blocked sign-in.
    assert_eq!(
        decide(
            &state(Policy::FreeGeminiBlocked, Some("fp-a")),
            &both,
            &store
        ),
        TransferDecision::Blocked { reason: None }
    );
    store
        .set_consent("gmail", "codex", "fp-a", false, 3)
        .unwrap();
    assert!(!store.has_consent("gmail", "fp-a"));
}

#[test]
fn consent_for_a_new_account_replaces_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = TransferConsentStore::open(dir.path()).unwrap();
    store
        .set_consent("gmail", "codex", "fp-a", true, 1)
        .unwrap();
    store
        .set_consent("gmail", "claude", "fp-c", true, 1)
        .unwrap();
    store
        .set_consent("gmail", "codex", "fp-b", true, 2)
        .unwrap();
    assert!(!store.has_consent("gmail", "fp-a"));
    assert!(store.has_consent("gmail", "fp-b") && store.has_consent("gmail", "fp-c"));
}

#[test]
fn a_changed_key_drops_the_paid_attestation() {
    let dir = tempfile::tempdir().unwrap();
    let store = TransferConsentStore::open(dir.path()).unwrap();
    assert!(!store.is_paid_key("pi", "key-1"));
    store.set_paid_key("pi", "key-1", true, 1).unwrap();
    let store = TransferConsentStore::open(dir.path()).unwrap();
    assert!(store.is_paid_key("pi", "key-1"));
    assert!(!store.is_paid_key("pi", "key-2"));
    assert!(!store.is_paid_key("opencode", "key-1"));
    store.set_paid_key("pi", "key-1", false, 2).unwrap();
    assert!(!store.is_paid_key("pi", "key-1"));
}

#[test]
fn bad_input_and_damaged_records_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = TransferConsentStore::open(dir.path()).unwrap();
    assert_eq!(
        store.set_consent("notion", "codex", "fp", true, 1),
        Err(TransferStoreError::InvalidField("connectorId"))
    );
    assert_eq!(
        store.set_consent("gmail", "codex", " ", true, 1),
        Err(TransferStoreError::InvalidField("fingerprint"))
    );
    std::fs::write(dir.path().join("connector-google-ai-transfer.json"), "{").unwrap();
    assert_eq!(
        TransferConsentStore::open(dir.path()).err(),
        Some(TransferStoreError::Unavailable)
    );
}

#[cfg(unix)]
#[test]
fn the_record_file_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let store = TransferConsentStore::open(dir.path()).unwrap();
    store.set_consent("gmail", "codex", "fp", true, 1).unwrap();
    let path = dir.path().join("connector-google-ai-transfer.json");
    let mode = std::fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

fn tool_line(tool: &str, input: serde_json::Value) -> goat2_contracts::LogLine {
    serde_json::from_value(serde_json::json!({
        "v": 1, "seq": 2, "at": "2026-12-23T00:00:00Z", "type": "item.completed", "runId": "run_1",
        "item": {
            "id": "item_1", "threadId": "thr_1", "runId": "run_1", "providerThreadId": null,
            "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 1,
            "status": "completed", "title": null, "startedAt": null, "completedAt": null,
            "updatedAt": "2026-12-23T00:00:00Z", "type": "dynamic_tool", "toolName": tool,
            "input": input
        }
    }))
    .unwrap()
}

#[test]
fn stored_tool_calls_show_their_connector_in_every_engine_spelling() {
    let known = KnownServers::from([("work".to_owned(), BTreeSet::from(["google-drive"]))]);
    let of = |tool: &str| connectors_in_line(&tool_line(tool, serde_json::json!({})), &known);
    for tool in [
        "mcp__gmail_goat__search_threads",
        "gmail_goat.search_threads",
        "gmail_goat/search_threads",
    ] {
        assert_eq!(of(tool), set(&["gmail"]), "{tool}");
    }
    assert_eq!(
        of("mcp__google-calendar_goat__list_events"),
        set(&["google-calendar"])
    );
    assert_eq!(of("mcp__work_goat__read_file"), set(&["google-drive"]));
    for tool in [
        "mcp__notion_goat__search",
        "Bash",
        "mcp__homework_goat__read",
        "network",
    ] {
        assert!(of(tool).is_empty(), "{tool}");
    }
    let by_input = tool_line("mcp", serde_json::json!({"server": "gmail"}));
    assert_eq!(connectors_in_line(&by_input, &known), set(&["gmail"]));
}

/// The host mounts a server as its id with _goat added (goat_mcp_provider_name), and engines spell
/// that name in their own ways. A plain gmail. prefix would miss every one of these.
#[test]
fn every_connector_is_found_under_its_mounted_name() {
    let none = KnownServers::new();
    for id in WORKSPACE_CONNECTORS {
        let mounted = format!("{id}_goat");
        let under = mounted.replace('-', "_");
        for tool in [
            format!("mcp__{mounted}__search"),
            format!("mcp__{under}__search"),
            format!("mcp__{mounted}_1a2b3c4d__search"),
            format!("mcp::{mounted}::search"),
            format!("{mounted}.search_messages"),
            format!("{under}.search_messages"),
            format!("{mounted}/search"),
            format!("{under}_search"),
            format!("search ({mounted} MCP Server)"),
            mounted.to_uppercase(),
        ] {
            assert_eq!(
                connectors_in_line(&tool_line(&tool, serde_json::json!({})), &none),
                set(&[id]),
                "{tool}"
            );
        }
        let by_input = tool_line("call", serde_json::json!({ "server": mounted }));
        assert_eq!(connectors_in_line(&by_input, &none), set(&[id]));
    }
}

#[test]
fn a_custom_named_server_is_found_under_its_mounted_name() {
    let known = KnownServers::from([("team-box".to_owned(), BTreeSet::from(["google-drive"]))]);
    let of = |tool: &str| connectors_in_line(&tool_line(tool, serde_json::json!({})), &known);
    for tool in [
        "mcp__team-box_goat__read",
        "mcp__team_box_goat__read",
        "mcp__team_box_goat_1a2b3c4d__read",
        "team-box_goat.read",
        "Team_Box_goat/read",
    ] {
        assert_eq!(of(tool), set(&["google-drive"]), "{tool}");
    }
    for tool in [
        "mcp__team-boxes_goat__read",
        "mcp__steam-box_goat__read",
        "read_team",
    ] {
        assert!(of(tool).is_empty(), "{tool}");
    }
}

#[test]
fn only_whole_parts_of_a_name_match() {
    let one = |name: &str| workspace_connectors_of(name, None, None);
    for ordinary in [
        "golang-docs",
        "spring-docs",
        "Pending calls",
        "bigcalc",
        "logging-sheets",
        "mcp__golang-docs_goat__search",
    ] {
        assert!(one(ordinary).is_empty(), "{ordinary}");
    }
    for (name, id) in [
        ("workgmail", "gmail"),
        ("gmail2", "gmail"),
        ("GoogleCalendarMCP", "google-calendar"),
        ("server-gcal", "google-calendar"),
        ("@modelcontextprotocol/server-gdrive", "google-drive"),
        ("gdrivemcp", "google-drive"),
        ("g-docs", "google-docs"),
    ] {
        assert_eq!(one(name), BTreeSet::from([id]), "{name}");
    }
}

#[test]
fn a_program_is_recognised_by_the_address_it_connects_to() {
    let program = |args: &[&str]| {
        let config = serde_json::from_value(serde_json::json!({
            "transport": "stdio", "command": "npx", "args": args
        }))
        .unwrap();
        workspace_connectors_of_config("work", None, &config)
    };
    let drive = "https://drivemcp.googleapis.com/mcp/v1";
    assert_eq!(
        program(&["mcp-remote", drive]),
        BTreeSet::from(["google-drive"])
    );
    assert_eq!(
        program(&["proxy", "--url=https://calendarmcp.googleapis.com/mcp/v1"]),
        BTreeSet::from(["google-calendar"])
    );
    assert!(program(&["mcp-remote", "https://mcp.notion.com/mcp", "--debug"]).is_empty());
}

#[test]
fn a_title_that_describes_a_tool_names_no_server() {
    let mut line = tool_line("code_run", serde_json::json!({}));
    let goat2_contracts::LogEvent::ItemCompleted(item) = &mut line.event else {
        panic!("a tool line");
    };
    item.item.title = Some("Read Gmail tests".into());
    assert!(connectors_in_line(&line, &KnownServers::new()).is_empty());
}

#[test]
fn only_a_server_the_engine_brought_itself_counts_as_unchecked() {
    let known = KnownServers::from([("team-box".to_owned(), BTreeSet::from(["google-drive"]))]);
    let of = |tool: &str, server: &str| {
        let input = if server.is_empty() {
            serde_json::json!({})
        } else {
            serde_json::json!({"server": server})
        };
        let line = tool_line(tool, input);
        let goat2_contracts::LogEvent::ItemCompleted(item) = &line.event else {
            panic!("a tool line");
        };
        unchecked_connectors_in_item(&item.item, &known)
    };
    // The gateway answers for these, refused calls included.
    for (tool, server) in [
        ("mcp__gmail_goat__search_threads", ""),
        ("gmail_goat.search_threads", ""),
        ("mcp_gmail_goat_search_threads", ""),
        ("mcp__team-box_goat__read", ""),
        ("ReadMcpResourceTool", "gmail_goat"),
        ("ListMcpResourcesTool", "team-box_goat"),
        ("mcp__goat__goat_call", "gmail"),
        ("goat_call", "gmail"),
    ] {
        assert!(of(tool, server).is_empty(), "{tool} {server}");
    }
    for (tool, server, connector) in [
        ("mcp__gmail__search_threads", "", "gmail"),
        ("mcp__goat-gmail__search_threads", "", "gmail"),
        ("mcp__my-goat-gmail__search_threads", "", "gmail"),
        ("ReadMcpResourceTool", "gmail", "gmail"),
        ("ListMcpResourcesTool", "team-box", "google-drive"),
    ] {
        assert_eq!(of(tool, server), set(&[connector]), "{tool} {server}");
    }
}

#[test]
fn a_call_that_reads_other_chats_names_them_and_one_that_only_sends_does_not() {
    use serde_json::json;
    let of = |tool: &str, input: serde_json::Value| {
        let line = tool_line(tool, input);
        let goat2_contracts::LogEvent::ItemCompleted(item) = &line.event else {
            panic!("a tool line");
        };
        let read = threads_read_by_item(&item.item);
        let names: Vec<String> = read.threads.into_iter().collect();
        (names.join(" "), read.any_known)
    };
    let call = |path: &str, args: serde_json::Value| json!({ "path": path, "args": args });
    let one = json!({ "threadId": "thr_1" });
    for (tool, input, read) in [
        ("goat_thread_read", one.clone(), ("thr_1", false)),
        (
            "mcp__goat__goat_call",
            call("thread.read", one.clone()),
            ("thr_1", false),
        ),
        (
            "mcp__goat__goat_call",
            call("thread.status", json!({"threadIds": ["thr_1", "thr_2"]})),
            ("thr_1 thr_2", false),
        ),
        (
            "mcp__goat__goat_call",
            call("board.read", json!({"boardId": "brd_thr_1"})),
            ("thr_1", true),
        ),
        // A path nobody knows yet counts as a read.
        (
            "mcp__goat__goat_call",
            call("thread.later", one.clone()),
            ("thr_1", false),
        ),
        (
            "mcp__goat__goat_call",
            call(
                "thread.send",
                json!({"threadId": "thr_1", "waitForReply": true}),
            ),
            ("thr_1", false),
        ),
        (
            "mcp__goat__goat_call",
            call("thread.send", one.clone()),
            ("", false),
        ),
        ("goat_thread_launch", one.clone(), ("", false)),
        ("mcp__notion__read", one.clone(), ("", false)),
        ("Bash", json!({"command": "cat thr_1"}), ("", false)),
    ] {
        let (names, any_known) = of(tool, input.clone());
        assert_eq!((names.as_str(), any_known), read, "{tool} {input}");
    }
}
