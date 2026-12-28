//! Lane W2-B12: typed chat approvals. Red-first adversarial cases for the word table, both identity
//! gates, the authoritative TOCTOU match and the eligibility allowlist.

use goat2_contracts::{
    ComputerUseApp, InputSource, RequestId, RequestKind, RequestOpened, RequestOutcome, ThreadId,
};

fn no_host_only(_: &RequestOpened) -> bool {
    false
}

use super::*;

const OPENED: &str = "2026-12-18T10:00:00.250Z";
const OPENED_MS: u64 = 1_797_588_000_250;
const NOW: i64 = 1_797_588_060_000; // one minute after opening

fn approval(id: &str, summary: &str) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        opened_at: Some(OPENED.to_owned()),
        computer_use_app: None,
        request_id: RequestId::new(id.to_owned()),
        run_id: None,
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.to_owned(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

fn command(text: &str, binding: goat2_contracts::ChatApprovalTargetBinding) -> ChatApprovalCommand {
    ChatApprovalCommand {
        text: text.to_owned(),
        binding,
        caller: ChatApprovalCaller::LocalOwnerApp,
        source: InputSource::User,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
    }
}

#[test]
fn exact_words_only_after_normalizing() {
    for word in APPROVE_WORDS {
        assert_eq!(classify(word), Some(RequestOutcome::Accept), "{word}");
    }
    for word in DENY_WORDS {
        assert_eq!(classify(word), Some(RequestOutcome::Decline), "{word}");
    }
    for (text, want) in [
        ("Yes!", Some(RequestOutcome::Accept)),
        ("  YES.  ", Some(RequestOutcome::Accept)),
        ("yep!!", Some(RequestOutcome::Accept)),
        (" 승인. ", Some(RequestOutcome::Accept)),
        ("ㅇㅇ", Some(RequestOutcome::Accept)),
        ("응!", Some(RequestOutcome::Accept)),
        ("No.", Some(RequestOutcome::Decline)),
        ("거절!", Some(RequestOutcome::Decline)),
        ("취소", Some(RequestOutcome::Decline)),
        ("yes?", None),
        ("yes please", None),
        ("yes, but only once", None),
        ("ok", None),
        ("yess", None),
        ("", None),
        ("   ", None),
        ("!", None),
        ("승인해", None),
        ("no way", None),
        ("y e s", None),
    ] {
        assert_eq!(classify(text), want, "{text:?}");
    }
}

#[test]
fn both_identity_gates_are_required() {
    let request = approval("req_1", "Run ls -la in the project");
    let binding = binding_for(&request).unwrap();
    assert_eq!(
        precheck(&command("yes", binding.clone())),
        Ok(RequestOutcome::Accept)
    );
    // Gate 1b: only the owner's local app or a listed owner phone.
    let mut other = command("yes", binding.clone());
    other.caller = ChatApprovalCaller::Other;
    assert_eq!(precheck(&other), Err(ChatApprovalRefusal::NotOwner));
    let mut phone = command("yes", binding.clone());
    phone.caller = ChatApprovalCaller::OwnerPhone;
    assert_eq!(precheck(&phone), Ok(RequestOutcome::Accept));
    // Gate 1a: person-composed input; each non-person shape is refused even from the owner app.
    let mut agent = command("yes", binding.clone());
    agent.created_by = Some(goat2_contracts::Actor::Agent);
    assert_eq!(precheck(&agent), Err(ChatApprovalRefusal::NotOwner));
    let mut relayed = command("yes", binding.clone());
    relayed.sender_thread_id = Some(ThreadId::new("thr_other".to_owned()));
    assert_eq!(precheck(&relayed), Err(ChatApprovalRefusal::NotOwner));
    let mut mcp = command("yes", binding.clone());
    mcp.creation_source = Some(goat2_contracts::CreationSource::Mcp);
    assert_eq!(precheck(&mcp), Err(ChatApprovalRefusal::NotOwner));
    let mut system = command("yes", binding.clone());
    system.source = InputSource::System;
    assert_eq!(precheck(&system), Err(ChatApprovalRefusal::NotOwner));
    // Messenger channels stay off.
    const { assert!(!ALLOW_CHANNEL_CHAT_APPROVAL) };
    let mut channel = command("yes", binding.clone());
    channel.source = InputSource::Discord {
        connection_id: "c".into(),
        guild_id: None,
        guild_name: None,
        channel_id: "ch".into(),
        channel_name: None,
        thread_id: None,
        user_id: "u".into(),
        user_name: None,
        is_direct_message: Some(true),
        message_id: "m".into(),
    };
    assert_eq!(precheck(&channel), Err(ChatApprovalRefusal::NotOwner));
    // The word is checked first: a non-word is a normal message whoever sent it.
    assert_eq!(
        precheck(&command("yes?", binding)),
        Err(ChatApprovalRefusal::NotAPhrase)
    );
}

#[test]
fn binding_fields_follow_the_contract() {
    let request = approval("req_1", "Run ls");
    let binding = binding_for(&request).unwrap();
    assert_eq!(binding.card_revision, OPENED_MS);
    assert_eq!(
        binding.expires_at_ms,
        OPENED_MS as i64 + goat2_contracts::CHAT_APPROVAL_WINDOW_MS
    );
    // The hash is over the documented compact JSON array (what JSON.stringify writes).
    let expected = {
        use sha2::{Digest, Sha256};
        let text = r#"["req_1","approval","Run ls","","",""]"#;
        let digest = Sha256::digest(text.as_bytes());
        format!(
            "sha256:{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        )
    };
    assert_eq!(binding.approval_content_hash, expected);
    let mut with_expiry = approval("req_1", "Run ls");
    with_expiry.expires_at = Some("2026-12-18T10:05:00Z".to_owned());
    assert_eq!(
        binding_for(&with_expiry).unwrap().expires_at_ms,
        1_797_588_300_000
    );
    let mut unopened = approval("req_1", "Run ls");
    unopened.opened_at = None;
    assert!(binding_for(&unopened).is_none());
}

#[test]
fn matches_only_the_single_unchanged_card() {
    let caller = ChatApprovalCaller::LocalOwnerApp;
    let shown = approval("req_1", "Run ls -la");
    let binding = binding_for(&shown).unwrap();
    // Same card: answered.
    let open = vec![shown.clone()];
    assert!(match_open_request(&open, &binding, caller, NOW, no_host_only).is_ok());

    let changed = |r: Result<&RequestOpened, ChatApprovalRefusal>| {
        matches!(r, Err(ChatApprovalRefusal::CardChanged(_)))
    };
    // TOCTOU card swap: the shown card closed and another opened with the same text.
    let swapped = vec![approval("req_2", "Run ls -la")];
    assert!(changed(match_open_request(
        &swapped,
        &binding,
        caller,
        NOW,
        no_host_only
    )));
    // Same id, content changed underneath.
    let edited = vec![approval("req_1", "Run rm -rf build")];
    assert!(changed(match_open_request(
        &edited,
        &binding,
        caller,
        NOW,
        no_host_only
    )));
    let mut context = shown.clone();
    context.context = Some("now deletes the whole folder".into());
    assert!(changed(match_open_request(
        &[context],
        &binding,
        caller,
        NOW,
        no_host_only
    )));
    // Reopened (new revision) with identical content.
    let mut reopened = shown.clone();
    reopened.opened_at = Some("2026-12-18T10:00:30Z".into());
    assert!(changed(match_open_request(
        &[reopened],
        &binding,
        caller,
        NOW,
        no_host_only
    )));
    // A second request appeared: never guess which one "yes" meant.
    let two = vec![shown.clone(), approval("req_2", "Send the report")];
    assert!(changed(match_open_request(
        &two,
        &binding,
        caller,
        NOW,
        no_host_only
    )));
    // Nothing open any more.
    assert!(changed(match_open_request(
        &[],
        &binding,
        caller,
        NOW,
        no_host_only
    )));
    // Client-side expiry that differs from the host's.
    let mut stale = binding.clone();
    stale.expires_at_ms += 60_000;
    assert!(changed(match_open_request(
        &open,
        &stale,
        caller,
        NOW,
        no_host_only
    )));
    let mut revision = binding.clone();
    revision.card_revision += 1;
    assert!(changed(match_open_request(
        &open,
        &revision,
        caller,
        NOW,
        no_host_only
    )));
    // Server-side expiry check.
    let late = binding.expires_at_ms + 1;
    assert!(changed(match_open_request(
        &open,
        &binding,
        caller,
        late,
        no_host_only
    )));
    assert!(
        match_open_request(&open, &binding, caller, binding.expires_at_ms, no_host_only).is_ok()
    );
    // A caller that is not an owner session never matches.
    assert!(changed(match_open_request(
        &open,
        &binding,
        ChatApprovalCaller::Other,
        NOW,
        no_host_only
    )));
}

fn refused(request: RequestOpened) -> bool {
    let binding = binding_for(&request).unwrap();
    matches!(
        match_open_request(
            std::slice::from_ref(&request),
            &binding,
            ChatApprovalCaller::LocalOwnerApp,
            NOW,
            no_host_only
        ),
        Err(ChatApprovalRefusal::CardChanged(_))
    )
}

#[test]
fn only_plain_approvals_are_eligible() {
    for kind in [
        RequestKind::Secret,
        RequestKind::Signin,
        RequestKind::Handoff,
        RequestKind::Question,
        RequestKind::Decision,
        RequestKind::Resend,
        RequestKind::UsageLimit,
        RequestKind::Unknown("future_kind".into()),
    ] {
        let mut request = approval("req_1", "Continue?");
        request.kind = kind.clone();
        assert!(refused(request), "{kind:?} must need a tap");
    }
    let mut cua = approval("req_1", "Allow control of Finder?");
    cua.computer_use_app = Some(ComputerUseApp {
        app: "Finder".into(),
    });
    assert!(refused(cua));
    assert!(!refused(approval(
        "req_1",
        "Run cargo test in the workspace"
    )));
}

#[test]
fn every_person_only_setting_needs_a_tap() {
    let keys: Vec<&str> = crate::control::settings::known_setting_keys()
        .filter(|key| crate::control::settings::is_person_only(key))
        .collect();
    // Every key of the canonical list (35 at the lane's spec, more as keys are added).
    assert!(keys.len() >= 35, "{}", keys.len());
    for key in keys {
        assert!(crate::control::settings::is_person_only(key));
        assert!(
            refused(approval("req_1", &format!("Change setting {key} to true"))),
            "summary naming {key}"
        );
        let mut in_context = approval("req_1", "Change a setting");
        in_context.context = Some(format!("settings.update {{\"key\":\"{key}\"}}"));
        assert!(refused(in_context), "context naming {key}");
    }
    // An agent-writable key alone stays eligible.
    assert!(!refused(approval(
        "req_1",
        "Change setting threadTitleInstructions"
    )));
}

#[test]
fn high_risk_connector_actions_need_a_tap() {
    for summary in [
        "Call mcp__gmail__send_message to bob@example.com",
        "Call gmail.send_draft",
        "Call mcp__gmail__delete_message",
        "Call mcp__mail__empty_trash",
        "Call mcp__stripe__create_payment",
        "Call mcp__bank__transfer_funds",
        "Call mcp__fs__write_file",
        "Run connector.install for a new server",
        "Approve install_preview",
    ] {
        assert!(refused(approval("req_1", summary)), "{summary}");
    }
    // Ordinary external sends still need their D5 receipt at the gateway; the engine approval
    // itself may be answered from chat.
    assert!(!refused(approval(
        "req_1",
        "Call mcp__slack__list_channels"
    )));
}

#[test]
fn cards_only_the_host_recognises_need_a_tap() {
    let request = approval("req_1", "Let the bot message the team");
    let binding = binding_for(&request).unwrap();
    let open = [request];
    assert!(matches!(
        match_open_request(
            &open,
            &binding,
            ChatApprovalCaller::LocalOwnerApp,
            NOW,
            |_| true
        ),
        Err(ChatApprovalRefusal::CardChanged(_))
    ));
    assert!(
        match_open_request(
            &open,
            &binding,
            ChatApprovalCaller::LocalOwnerApp,
            NOW,
            |_| false
        )
        .is_ok()
    );
}

/// The click is the person's signature on a change to GOAT itself. A typed "yes" is none.
#[test]
fn a_control_plan_is_never_answered_with_words() {
    let id = format!("{}abc", crate::mcp::control_plane::APPROVAL_PREFIX);
    let owner = ChatApprovalCaller::LocalOwnerApp;
    let mut card = approval(&id, "Let this agent make 1 change to GOAT?");
    let why = ineligible_reason(&card, owner, |_| false);
    assert_eq!(why, Some("a change to GOAT itself needs a tap"));
    card.request_id = RequestId::new("grant_abc");
    assert_eq!(ineligible_reason(&card, owner, |_| false), None);
}
