use serde_json::json;

use super::osc7501::*;

#[test]
fn parses_json_and_kv_grammars_all_states_blocked_kinds_and_chunk_splits() {
    let mut parser = Osc7501Parser::new();

    // JSON grammar with BEL terminator, split across arbitrary byte chunks.
    let seq1 = b"\x1b]7501;{\"state\":\"blocked\",\"blockedKind\":\"permission\",\"title\":\"Run cargo\",\"message\":\"Approve command\",\"revision\":1}\x07";
    let mut events = Vec::new();
    for chunk in seq1.chunks(5) {
        events.extend(parser.feed(chunk));
    }
    assert_eq!(events.len(), 1);
    match &events[0] {
        Osc7501Event::Update(rec) => {
            assert_eq!(rec.state, ProgramStateKind::Blocked);
            assert_eq!(rec.blocked_kind, Some(BlockedKind::Permission));
            assert_eq!(rec.title.as_deref(), Some("Run cargo"));
            assert_eq!(rec.message.as_deref(), Some("Approve command"));
            assert_eq!(rec.revision, Some(1));
        }
        other => panic!("expected Update, got {other:?}"),
    }

    // herdr-core 0.1.22 key=value grammar with ST (ESC \) terminator.
    let seq2 = b"\x1b]7501;state=working;progress=42;msg=Building crate;rev=2\x1b\\";
    let ev2 = parser.feed(seq2);
    assert_eq!(ev2.len(), 1);
    match &ev2[0] {
        Osc7501Event::Update(rec) => {
            assert_eq!(rec.state, ProgramStateKind::Working);
            assert_eq!(rec.progress, Some(42));
            assert_eq!(rec.message.as_deref(), Some("Building crate"));
            assert_eq!(rec.revision, Some(2));
        }
        other => panic!("expected Update, got {other:?}"),
    }

    // All remaining states & blocked kinds + clear + capability query.
    let all = concat!(
        "\x1b]7501;{\"state\":\"idle\",\"revision\":3}\x07",
        "\x1b]7501;{\"state\":\"done\",\"revision\":4}\x07",
        "\x1b]7501;{\"state\":\"error\",\"message\":\"failed\",\"revision\":5}\x07",
        "\x1b]7501;state=blocked;kind=question;rev=6\x07",
        "\x1b]7501;state=blocked;kind=auth;rev=7\x07",
        "\x1b]7501;clear;rev=8\x07",
        "\x1b]7501;?\x07",
        "\x1b]133;A;aid=42\x07"
    );
    let evs = parser.feed(all.as_bytes());
    assert_eq!(evs.len(), 8);
    assert!(matches!(
        &evs[0],
        Osc7501Event::Update(r) if r.state == ProgramStateKind::Idle
    ));
    assert!(matches!(
        &evs[1],
        Osc7501Event::Update(r) if r.state == ProgramStateKind::Done
    ));
    assert!(matches!(
        &evs[2],
        Osc7501Event::Update(r) if r.state == ProgramStateKind::Error
    ));
    assert!(matches!(
        &evs[3],
        Osc7501Event::Update(r) if r.blocked_kind == Some(BlockedKind::Question)
    ));
    assert!(matches!(
        &evs[4],
        Osc7501Event::Update(r) if r.blocked_kind == Some(BlockedKind::Auth)
    ));
    assert!(matches!(
        &evs[5],
        Osc7501Event::Update(r) if r.state == ProgramStateKind::Clear
    ));
    assert_eq!(evs[6], Osc7501Event::CapabilityQuery);
    assert_eq!(evs[7], Osc7501Event::PromptMarker133A);
}

#[test]
fn enforces_dos_caps_raw_len_nesting_depth_id_title_message_c0_and_bidi() {
    let mut parser = Osc7501Parser::new();

    // 1. Raw sequence > 4096 B is rejected without unbounded buffering (including NUL flooding).
    let mut oversized = b"\x1b]7501;{\"state\":\"working\",\"message\":\"".to_vec();
    oversized.extend(std::iter::repeat_n(b'a', OSC_MAX_RAW_BYTES));
    oversized.extend_from_slice(b"\"}\x07");
    let ev = parser.feed(&oversized);
    assert_eq!(
        ev,
        vec![Osc7501Event::Rejected(
            OscParseRejectReason::RawSequenceTooLong
        )]
    );

    // Raw C0 NUL bytes still count toward the 4096 B cap so infinite NUL flood cannot bypass it.
    let mut nul_flood = b"\x1b]7501;".to_vec();
    nul_flood.extend(std::iter::repeat_n(0x00u8, OSC_MAX_RAW_BYTES + 10));
    nul_flood.extend_from_slice(b"{\"state\":\"idle\"}\x07");
    assert_eq!(
        parser.feed(&nul_flood),
        vec![Osc7501Event::Rejected(
            OscParseRejectReason::RawSequenceTooLong
        )]
    );

    // 2. JSON nesting depth > 8 rejected before serde recursion; depth == 8 allowed.
    let depth_9 = "\x1b]7501;{\"state\":\"idle\",\"x\":[[[[[[[[]]]]]]]]}\x07"; // { (1) + 8 '[' = 9
    assert_eq!(
        parser.feed(depth_9.as_bytes()),
        vec![Osc7501Event::Rejected(
            OscParseRejectReason::NestingDepthExceeded
        )]
    );
    let depth_8 = "\x1b]7501;{\"state\":\"idle\",\"x\":[[[[[[[]]]]]]]}\x07"; // { (1) + 7 '[' = 8
    assert!(matches!(
        parser.feed(depth_8.as_bytes()).as_slice(),
        [Osc7501Event::Update(r)] if r.state == ProgramStateKind::Idle
    ));

    // 3. id > 128 B or invalid charset (C0/Bidi/space) is strictly rejected (never truncated/stripped).
    let long_id = "a".repeat(OSC_MAX_ID_BYTES + 1);
    let seq_long_id = format!("\x1b]7501;{{\"state\":\"working\",\"id\":\"{long_id}\"}}\x07");
    assert_eq!(
        parser.feed(seq_long_id.as_bytes()),
        vec![Osc7501Event::Rejected(OscParseRejectReason::InvalidId)]
    );
    let bad_id = "\x1b]7501;{\"state\":\"working\",\"id\":\"bad\u{202E}id\"}\x07";
    assert_eq!(
        parser.feed(bad_id.as_bytes()),
        vec![Osc7501Event::Rejected(OscParseRejectReason::InvalidId)]
    );
    // Raw C0 byte inside KV `id` is strictly rejected (never stripped into a colliding ID),
    // whereas raw C0 inside KV `msg` is discarded.
    let raw_c0_id = b"\x1b]7501;state=working;id=bad\x00id\x07";
    assert_eq!(
        parser.feed(raw_c0_id),
        vec![Osc7501Event::Rejected(OscParseRejectReason::InvalidId)]
    );
    let raw_c0_msg = b"\x1b]7501;state=working;msg=ok\x00\x08hi\x07";
    assert!(matches!(
        parser.feed(raw_c0_msg).as_slice(),
        [Osc7501Event::Update(r)] if r.message.as_deref() == Some("okhi")
    ));

    // 4. title > 192 B and message > 2048 B are sanitized (C0 discarded, Bidi stripped) and truncated on UTF-8 boundary.
    let long_title = format!(
        "ok\u{0000}\u{001b}[31m\u{202E}\u{2066}{}",
        "한".repeat(100) // 300 bytes of 3-byte UTF-8 chars
    );
    let long_msg = format!(
        "msg\u{0007}\u{0008}\u{202E}\u{061C}\u{200F}{}",
        "x".repeat(OSC_MAX_MESSAGE_BYTES + 200)
    );
    let payload = serde_json::to_string(&json!({
        "state": "working",
        "title": long_title,
        "message": long_msg,
    }))
    .unwrap();
    let framed = format!("\x1b]7501;{payload}\x07");
    assert!(framed.len() <= OSC_MAX_RAW_BYTES);
    let parsed = parser.feed(framed.as_bytes());
    assert_eq!(parsed.len(), 1);
    match &parsed[0] {
        Osc7501Event::Update(rec) => {
            let t = rec.title.as_deref().unwrap();
            let m = rec.message.as_deref().unwrap();
            assert!(t.len() <= OSC_MAX_TITLE_BYTES, "title len {}", t.len());
            assert!(m.len() <= OSC_MAX_MESSAGE_BYTES, "msg len {}", m.len());
            assert!(rec.title_truncated);
            assert!(rec.message_truncated);
            assert!(!t.chars().any(|c| c <= '\u{001F}' || c == '\u{007F}'));
            assert!(!t.contains('\u{202E}') && !t.contains('\u{2066}'));
            assert!(!m.chars().any(|c| c <= '\u{001F}' || c == '\u{007F}'));
            assert!(!m.contains('\u{202E}') && !m.contains('\u{061C}') && !m.contains('\u{200F}'));
        }
        other => panic!("expected sanitized Update, got {other:?}"),
    }

    // 5. UTF-8 multi-byte sequence containing continuation byte 0x9d is NOT misparsed as 8-bit OSC.
    // U+075D is 0xDD 0x9D in UTF-8; U+009D inside valid UTF-8 U+075D followed by 7501;state=error BEL must NOT fire.
    let utf8_with_9d = b"\xdd\x9d7501;state=error\x07";
    assert!(parser.feed(utf8_with_9d).is_empty());
}

#[test]
fn store_enforces_monotonic_revision_133a_expiry_lru_256_and_native_agent_precedence() {
    let mut store = ProgramStateStore::new();

    // Monotonic revision: rev 2 accepted, stale rev 2 and rev 1 rejected.
    assert!(store.feed_bytes(b"\x1b]7501;{\"state\":\"working\",\"revision\":2}\x07"));
    assert_eq!(
        store.effective_status().map(|s| s.state),
        Some(ProgramStateKind::Working)
    );
    assert!(!store.feed_bytes(b"\x1b]7501;{\"state\":\"done\",\"revision\":2}\x07"));
    assert!(!store.feed_bytes(b"\x1b]7501;{\"state\":\"idle\",\"revision\":1}\x07"));
    assert_eq!(
        store.effective_status().map(|s| s.state),
        Some(ProgramStateKind::Working)
    );

    // Native agent self-reported status takes precedence over OSC 7501!
    assert!(store.set_native_agent_status(Some(NativeAgentStatus {
        state: ProgramStateKind::Blocked,
        blocked_kind: Some(BlockedKind::Auth),
        title: Some("Sign in".into()),
        message: Some("Needs OAuth".into()),
    })));
    let eff = store.effective_status().unwrap();
    assert_eq!(eff.source, ProgramStateSource::NativeAgent);
    assert_eq!(eff.state, ProgramStateKind::Blocked);
    assert_eq!(eff.blocked_kind, Some(BlockedKind::Auth));

    // OSC 7501 update while native agent is active does NOT override effective status.
    assert!(!store.feed_bytes(b"\x1b]7501;{\"state\":\"done\",\"revision\":3}\x07"));
    assert_eq!(
        store.effective_status().unwrap().source,
        ProgramStateSource::NativeAgent
    );
    // Yet OSC root record was updated internally to rev 3 (done).
    assert_eq!(
        store.osc_root_record().map(|r| (r.state, r.revision)),
        Some((ProgramStateKind::Done, Some(3)))
    );

    // Clearing native agent status yields back to current non-expired OSC 7501 state.
    assert!(store.set_native_agent_status(None));
    let eff2 = store.effective_status().unwrap();
    assert_eq!(eff2.source, ProgramStateSource::Osc7501);
    assert_eq!(eff2.state, ProgramStateKind::Done);
    assert_eq!(eff2.revision, Some(3));

    // OSC 133;A expires previous OSC 7501 state while preserving revision tombstone.
    assert!(store.feed_bytes(b"\x1b]133;A\x07"));
    assert_eq!(store.effective_status(), None);
    // Stale rev 3 cannot resurrect after OSC 133;A tombstone!
    assert!(!store.feed_bytes(b"\x1b]7501;{\"state\":\"error\",\"revision\":3}\x07"));
    assert_eq!(store.effective_status(), None);
    // Fresh rev 4 after OSC 133;A succeeds.
    assert!(store.feed_bytes(b"\x1b]7501;{\"state\":\"idle\",\"revision\":4}\x07"));
    assert_eq!(
        store.effective_status().map(|s| s.state),
        Some(ProgramStateKind::Idle)
    );

    // 256 LRU cap: insert 300 distinct child IDs; root is NEVER evicted and total records <= 256.
    for i in 0..300usize {
        let seq =
            format!("\x1b]7501;{{\"state\":\"working\",\"id\":\"task-{i}\",\"revision\":1}}\x07");
        store.feed_bytes(seq.as_bytes());
    }
    assert!(store.record_count() <= OSC_MAX_LRU_RECORDS);
    assert!(
        store.osc_root_record().is_some(),
        "root OSC record must never be evicted by child LRU churn"
    );
    assert!(
        store.get_record("task-0").is_none(),
        "oldest LRU child must be evicted"
    );
    assert!(
        store.get_record("task-299").is_some(),
        "newest LRU child must be retained"
    );
}

#[test]
fn store_sanitizes_herdr_core_status_events_at_host_boundary() {
    let mut store = ProgramStateStore::new();
    let hc_event = json!({
        "status": {
            "state": "blocked",
            "kind": "permission",
            "progress": 50,
            "msg": "Allow\u{001b}[31m\u{202E} write"
        },
        "records": {
            "sub-1": {
                "state": "working",
                "progress": 80,
                "msg": "Running\u{0000} test"
            }
        }
    });
    assert!(store.apply_hc_status_event(&hc_event));
    let eff = store.effective_status().unwrap();
    assert_eq!(eff.state, ProgramStateKind::Blocked);
    assert_eq!(eff.blocked_kind, Some(BlockedKind::Permission));
    assert_eq!(eff.progress, Some(50));
    assert_eq!(eff.message.as_deref(), Some("Allow[31m write"));
    let child = store.get_record("sub-1").unwrap();
    assert_eq!(child.message.as_deref(), Some("Running test"));
}

fn resume_events(payload: &str) -> Vec<Osc7501Event> {
    Osc7501Parser::new().feed(format!("\x1b]7577;{payload}\x1b\\").as_bytes())
}

#[test]
fn osc_7577_tells_of_a_resume_and_never_of_its_command() {
    let mac = "ab".repeat(32);
    let announced =
        format!("pid=42:time=1766600000:argv=Y2xhdWRl,LS1yZXN1bWU=:cwd=L3RtcA==:mac={mac}");
    let expected = |announced| vec![Osc7501Event::Resume(ResumeReport { pid: 42, announced })];
    assert_eq!(resume_events(&announced), expected(true));
    assert_eq!(
        resume_events(&format!("pid=42:time=1:clear=1:mac={mac}")),
        expected(false)
    );
    // One byte at a time, with BEL.
    let mut parser = Osc7501Parser::new();
    let bytes = format!("a\x1b]7577;{announced}\x07b");
    let events: Vec<_> = bytes.bytes().flat_map(|b| parser.feed(&[b])).collect();
    assert_eq!(events, expected(true));

    for refused in [
        String::new(),
        format!("pid=42:time=1:argv=:mac={mac}"),
        format!("pid=42:time=1:mac={mac}"),
        format!("pid=42:time=1:argv=YQ==:clear=1:mac={mac}"),
        format!("pid=-1:time=1:argv=YQ==:mac={mac}"),
        format!("time=1:argv=YQ==:mac={mac}"),
        format!("pid=42:argv=YQ==:mac={mac}"),
        "pid=42:time=1:argv=YQ==".to_owned(),
        format!("pid=42:time=1:argv=YQ==:mac={}", mac.to_uppercase()),
        format!("mac={mac}:pid=42:time=1:argv=YQ=="),
        format!("pid=42:time=1:argv={}:mac={mac}", "YQ==,".repeat(1000)),
    ] {
        assert_eq!(resume_events(&refused), vec![], "{refused}");
    }
}

#[test]
fn a_resume_is_announced_until_its_program_or_the_prompt_ends_it() {
    let report = |pid: u32, what: &str| {
        format!(
            "\x1b]7577;pid={pid}:time=1:{what}:mac={}\x07",
            "0".repeat(64)
        )
        .into_bytes()
    };
    let mut store = ProgramStateStore::new();
    assert_eq!(store.resume_announced(), None);
    store.feed_bytes(b"\x1b]133;A\x07$ ");
    assert_eq!(store.resume_announced(), None);
    store.feed_bytes(&report(1, "argv=YQ=="));
    assert_eq!(store.resume_announced(), Some(true));
    store.feed_bytes(&report(2, "argv=Yg=="));
    store.feed_bytes(&report(1, "clear=1"));
    assert_eq!(
        store.resume_announced(),
        Some(true),
        "the older program ended"
    );
    store.feed_bytes(&report(2, "clear=1"));
    assert_eq!(store.resume_announced(), Some(false));
    store.feed_bytes(&report(3, "argv=YQ=="));
    store.feed_bytes(b"\x1b]133;A\x07$ ");
    assert_eq!(store.resume_announced(), Some(false));
    store.feed_bytes(&report(3, "argv=YQ=="));
    store.reset_parser();
    assert_eq!(store.resume_announced(), None, "output was missed");
}
