use super::*;
fn setup(scenario: &str) -> (Replay, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scenarios")
        .join(scenario)
        .join("transcripts/codex.ndjson");
    // One directory per test: claims are per directory.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "goat2-parity-replay-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    let replay = Replay::open(&root, &dir).unwrap();
    (replay, dir)
}
#[test]
fn simple_replay_and_order() {
    let (mut r, dir) = setup("simple_turn");
    r.handle(&json!({"id":42,"method":"initialize","params":{}}))
        .unwrap();
    r.handle(&json!({"method":"initialized"})).unwrap();
    let start = r
        .handle(&json!({"id":43,"method":"thread/start","params":{"model":"gpt-6-luna"}}))
        .unwrap();
    assert!(
        start
            .iter()
            .any(|f| f["id"] == 43 && f.get("result").is_some())
    );
    r.handle(&json!({"id":44,"method":"config/read","params":{}}))
        .unwrap();
    let thread = r.thread().to_owned();
    let events = r.handle(&json!({"id":45,"method":"turn/start","params":{"threadId":thread,"model":"gpt-6-luna","input":[{"type":"text","text":"Respond with the following text: fixture simple ok"}]}})).unwrap();
    assert!(events.iter().any(|f| method(f) == "turn/completed"));
    assert_eq!(r.report.significant_total, r.report.significant_consumed);
    assert!(r.report.mismatches.is_empty());
    fs::remove_dir_all(dir).unwrap();
}
/// The GOAT 2 Codex driver reads the account's limits once as a session opens; a v1
/// recording has no such call, so it is answered as an account without limits, not a
/// mismatch (lane C's gate flake on b99b3a1138c).
#[test]
fn the_drivers_rate_limit_read_at_open_is_not_a_mismatch() {
    let (mut r, dir) = setup("simple_turn");
    r.handle(&json!({"id":1,"method":"initialize","params":{}}))
        .unwrap();
    r.handle(&json!({"method":"initialized"})).unwrap();
    r.handle(&json!({"id":2,"method":"thread/start","params":{"model":"gpt-6-luna"}}))
        .unwrap();
    let read = r
        .handle(&json!({"id":3,"method":"account/rateLimits/read"}))
        .unwrap();
    assert_eq!(read.len(), 1, "{read:?}");
    assert_eq!(read[0]["id"], 3);
    assert!(
        read[0]["result"]["rateLimits"]["primary"].is_null(),
        "{read:?}"
    );
    r.handle(&json!({"id":4,"method":"config/read","params":{}}))
        .unwrap();
    let thread = r.thread().to_owned();
    let events = r.handle(&json!({"id":5,"method":"turn/start","params":{"threadId":thread,"model":"gpt-6-luna","input":[{"type":"text","text":"Respond with the following text: fixture simple ok"}]}})).unwrap();
    assert!(events.iter().any(|f| method(f) == "turn/completed"));
    assert!(r.report.mismatches.is_empty(), "{:?}", r.report.mismatches);
    assert!(
        r.report
            .synthesized
            .iter()
            .any(|m| m == "account/rateLimits/read")
    );
    fs::remove_dir_all(dir).unwrap();
}
/// The GOAT 2 Codex driver reads the thread goal as a session opens; a v1 recording predates
/// it, so it is answered as a thread without a goal, not a mismatch.
#[test]
fn the_drivers_goal_read_at_open_is_not_a_mismatch() {
    let (mut r, dir) = setup("simple_turn");
    r.handle(&json!({"id":1,"method":"initialize","params":{}}))
        .unwrap();
    r.handle(&json!({"method":"initialized"})).unwrap();
    r.handle(&json!({"id":2,"method":"thread/start","params":{"model":"gpt-6-luna"}}))
        .unwrap();
    let thread = r.thread().to_owned();
    let read = r
        .handle(&json!({"id":3,"method":"thread/goal/get","params":{"threadId":thread}}))
        .unwrap();
    assert_eq!(read.len(), 1, "{read:?}");
    assert_eq!(read[0]["id"], 3);
    assert!(read[0]["result"]["goal"].is_null(), "{read:?}");
    assert!(r.report.mismatches.is_empty(), "{:?}", r.report.mismatches);
    assert!(r.report.synthesized.iter().any(|m| m == "thread/goal/get"));
    fs::remove_dir_all(dir).unwrap();
}
/// The GOAT 2 Codex driver registers extra skill roots as a session opens; a v1 recording
/// predates `skills/extraRoots/set`, so it is answered with an empty object, not a mismatch.
#[test]
fn the_drivers_skills_extra_roots_set_at_open_is_not_a_mismatch() {
    let (mut r, dir) = setup("simple_turn");
    r.handle(&json!({"id":1,"method":"initialize","params":{}}))
        .unwrap();
    r.handle(&json!({"method":"initialized"})).unwrap();
    let set_roots = r
        .handle(
            &json!({"id":2,"method":"skills/extraRoots/set","params":{"extraRoots":["/skills"]}}),
        )
        .unwrap();
    assert_eq!(set_roots.len(), 1, "{set_roots:?}");
    assert_eq!(set_roots[0]["id"], 2);
    assert_eq!(set_roots[0]["result"], json!({}));
    r.handle(&json!({"id":3,"method":"thread/start","params":{"model":"gpt-6-luna"}}))
        .unwrap();
    // The driver's per-start setting read (its route read omits includeLayers).
    r.handle(&json!({"id":4,"method":"config/read","params":{"cwd":"/w","includeLayers":false}}))
        .unwrap();
    let thread = r.thread().to_owned();
    let events = r.handle(&json!({"id":5,"method":"turn/start","params":{"threadId":thread,"model":"gpt-6-luna","input":[{"type":"text","text":"Respond with the following text: fixture simple ok"}]}})).unwrap();
    assert!(events.iter().any(|f| method(f) == "turn/completed"));
    assert_eq!(r.report.outbound_checked, 5);
    assert_eq!(r.report.significant_total, r.report.significant_consumed);
    assert!(r.report.mismatches.is_empty(), "{:?}", r.report.mismatches);
    assert!(
        r.report
            .synthesized
            .iter()
            .any(|m| m == "skills/extraRoots/set")
    );
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn mismatch_and_out_of_order() {
    let (mut r, dir) = setup("simple_turn");
    r.handle(&json!({"id":1,"method":"initialize"})).unwrap();
    r.handle(&json!({"method":"initialized"})).unwrap();
    r.handle(&json!({"id":2,"method":"turn/start"})).unwrap();
    assert!(r.report.mismatches[0].contains("out of order"));
    r.handle(&json!({"id":3,"method":"thread/start"})).unwrap();
    r.handle(
        &json!({"id":4,"method":"turn/start","params":{"input":[{"type":"text","text":"wrong"}]}}),
    )
    .unwrap();
    assert!(
        r.report
            .mismatches
            .iter()
            .any(|m| m.contains("text differs"))
    );
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn distinct_claims() {
    let (first, dir) = setup("thread_tools_send_wait");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scenarios/thread_tools_send_wait/transcripts/codex.ndjson");
    let second = Replay::open(&path, &dir).unwrap();
    assert_ne!(first.thread(), second.thread());
    fs::remove_dir_all(dir).unwrap();
}

/// Frames shaped like the GOAT 2 driver's (crates/goat2-engine-codex/tests/fixtures/
/// codex-0.167.0/basic.json): other initialize params, config/read before turn/start.
#[test]
fn goat2_shaped_frames_replay_a_v1_recording() {
    let (mut r, dir) = setup("simple_turn");
    let init = r.handle(&json!({"id": 1, "method": "initialize", "params": {"capabilities": {"experimentalApi": true}, "clientInfo": {"name": "T3 Code", "title": "T3 Code", "version": "0.0.0"}}})).unwrap();
    assert!(
        init.iter()
            .any(|f| f["id"] == 1 && f.get("result").is_some())
    );
    r.handle(&json!({"method": "initialized"})).unwrap();
    let start = r.handle(&json!({"id": 2, "method": "thread/start", "params": {"cwd": "/w", "model": "gpt-6-luna"}})).unwrap();
    let thread = start
        .iter()
        .find_map(|f| f.pointer("/result/thread/id"))
        .unwrap()
        .clone();
    let config = r.handle(&json!({"id": 3, "method": "config/read", "params": {"cwd": "/w", "includeLayers": false}})).unwrap();
    assert!(config.iter().any(|f| f["id"] == 3));
    let turn = r.handle(&json!({"id": 4, "method": "turn/start", "params": {"model": "gpt-6-luna", "threadId": thread, "clientUserMessageId": "goat-input-1", "input": [{"text": "Respond with the following text: fixture simple ok", "text_elements": [], "type": "text"}]}})).unwrap();
    assert!(
        turn.iter()
            .any(|f| f["id"] == 4 && f.get("result").is_some())
    );
    assert!(turn.iter().any(|f| method(f) == "turn/completed"));
    assert_eq!(r.report.significant_consumed, r.report.significant_total);
    assert!(r.report.mismatches.is_empty(), "{:?}", r.report.mismatches);
    fs::remove_dir_all(dir).unwrap();
}
/// The second process of a two-thread recording replays the child's frames only.
#[test]
fn second_claim_replays_the_child_thread() {
    let (_parent, dir) = setup("thread_tools_send_wait");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scenarios/thread_tools_send_wait/transcripts/codex.ndjson");
    let mut child = Replay::open(&path, &dir).unwrap();
    let thread = child.thread().to_owned();
    child
        .handle(&json!({"id": 1, "method": "initialize", "params": {}}))
        .unwrap();
    child.handle(&json!({"method": "initialized"})).unwrap();
    let start = child
        .handle(&json!({"id": 2, "method": "thread/start", "params": {}}))
        .unwrap();
    assert_eq!(
        start
            .iter()
            .find_map(|f| f.pointer("/result/thread/id"))
            .unwrap(),
        &json!(thread)
    );
    let turn = child
        .handle(
            &json!({"id": 3, "method": "turn/start", "params": {"threadId": thread, "input": []}}),
        )
        .unwrap();
    assert!(
        turn.iter()
            .any(|f| f["id"] == 3 && f.get("result").is_some())
    );
    assert!(
        turn.iter()
            .all(|f| thread_id(f).is_none_or(|t| t == thread))
    );
    assert!(turn.iter().any(|f| method(f) == "turn/started"));
    fs::remove_dir_all(dir).unwrap();
}

/// After a host restart the thread's new process claims the recording's next session, which
/// resumes the same native thread.
#[test]
fn a_restarted_process_claims_the_resumed_session() {
    let (first, dir) = setup("restart_idle_resume");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scenarios/restart_idle_resume/transcripts/codex.ndjson");
    let mut second = Replay::open(&path, &dir).unwrap();
    assert_eq!(first.thread(), second.thread());
    second
        .handle(&json!({"id": 1, "method": "initialize", "params": {}}))
        .unwrap();
    second.handle(&json!({"method": "initialized"})).unwrap();
    let resumed = second
        .handle(&json!({"id": 2, "method": "thread/resume", "params": {"model": "gpt-6-luna", "threadId": first.thread()}}))
        .unwrap();
    assert!(
        resumed
            .iter()
            .any(|f| f["id"] == 2 && f.get("result").is_some())
    );
    assert!(
        second.report.mismatches.is_empty(),
        "{:?}",
        second.report.mismatches
    );
    fs::remove_dir_all(dir).unwrap();
}

/// r13: a request naming another model than the recording is a mismatch.
#[test]
fn a_different_model_is_a_mismatch() {
    let recorded = json!({"method": "turn/start", "params": {"model": "gpt-6-luna"}});
    assert!(
        param_mismatch(
            "turn/start",
            &recorded,
            &json!({"params": {"model": "gpt-6-luna"}})
        )
        .is_none()
    );
    assert!(
        param_mismatch(
            "turn/start",
            &recorded,
            &json!({"params": {"model": "other"}})
        )
        .is_some()
    );
    assert!(param_mismatch("turn/start", &recorded, &json!({"params": {}})).is_some());
    assert_eq!(
        claim_count(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("scenarios/thread_tools_send_wait/transcripts/codex.ndjson")
        )
        .unwrap(),
        2
    );
    assert_eq!(
        claim_count(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("scenarios/restart_idle_resume/transcripts/codex.ndjson")
        )
        .unwrap(),
        2
    );
}

/// r14: a resume naming another thread than the recorded one is a mismatch.
#[test]
fn a_resume_of_another_thread_is_a_mismatch() {
    let (first, dir) = setup("restart_idle_resume");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scenarios/restart_idle_resume/transcripts/codex.ndjson");
    let mut second = Replay::open(&path, &dir).unwrap();
    second
        .handle(&json!({"id": 1, "method": "initialize", "params": {}}))
        .unwrap();
    second.handle(&json!({"method": "initialized"})).unwrap();
    second
        .handle(&json!({"id": 2, "method": "thread/resume", "params": {"model": "gpt-6-luna", "threadId": "not-the-recorded-thread"}}))
        .unwrap();
    assert!(
        second
            .report
            .mismatches
            .iter()
            .any(|m| m.contains("threadId differs")),
        "{:?}",
        second.report.mismatches
    );
    drop(first);
    fs::remove_dir_all(dir).unwrap();
}
/// r14: a recorded thread/start without a response naming its thread is refused.
#[test]
fn an_unanswered_thread_start_is_refused() {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scenarios/simple_turn/transcripts/codex.ndjson");
    let mut text = fs::read_to_string(src).unwrap();
    text.push_str(&json!({"type": "runtime_exit", "status": "success"}).to_string());
    text.push('\n');
    text.push_str(&json!({"type": "expect_outbound", "frame": {"id": 99, "method": "thread/start", "params": {}}}).to_string());
    text.push('\n');
    let path = std::env::temp_dir().join(format!(
        "goat2-parity-unanswered-{}.ndjson",
        std::process::id()
    ));
    fs::write(&path, text).unwrap();
    let err = claim_count(&path).unwrap_err();
    let _ = fs::remove_file(&path);
    assert!(err.contains("no response naming its thread"), "{err}");
}
/// Part 1 demo review r1: a host-written turn text must carry the expected result; a wrong
/// one is a mismatch, and the text the host sent is reported.
#[test]
fn a_host_text_without_the_expected_result_is_a_mismatch() {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scenarios/simple_turn/transcripts/codex.ndjson");
    let text: String = fs::read_to_string(src)
        .unwrap()
        .lines()
        .map(|l| {
            let mut v: Value = serde_json::from_str(l).unwrap();
            if v["type"] == "expect_outbound" && v["frame"]["method"] == "turn/start" {
                v["hostTextContains"] = json!(["worker result 42"]);
            }
            v.to_string() + "\n"
        })
        .collect();
    let path = std::env::temp_dir().join(format!(
        "goat2-parity-host-text-{}.ndjson",
        std::process::id()
    ));
    fs::write(&path, text).unwrap();
    let run = |sent: &str| {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "goat2-parity-host-text-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut r = Replay::open(&path, &dir).unwrap();
        r.handle(&json!({"id":1,"method":"initialize","params":{}}))
            .unwrap();
        r.handle(&json!({"method":"initialized"})).unwrap();
        r.handle(&json!({"id":2,"method":"thread/start","params":{"model":"gpt-6-luna"}}))
            .unwrap();
        let thread = r.thread().to_owned();
        r.handle(&json!({"id":3,"method":"turn/start","params":{"threadId":thread,"model":"gpt-6-luna","input":[{"type":"text","text":sent}]}})).unwrap();
        fs::remove_dir_all(dir).unwrap();
        (r.report.mismatches, r.report.host_texts)
    };
    let (bad, bad_texts) = run("child finished: MUTATED WRONG RESULT");
    let (good, good_texts) = run("child finished: worker result 42");
    let _ = fs::remove_file(&path);
    assert!(bad.iter().any(|m| m.contains("host text lacks")), "{bad:?}");
    assert_eq!(bad_texts, ["child finished: MUTATED WRONG RESULT"]);
    assert!(good.is_empty(), "{good:?}");
    assert_eq!(good_texts, ["child finished: worker result 42"]);
}
#[test]
fn an_empty_host_text_requirement_is_refused() {
    let header = r#"{"type":"transcript_start","provider":"codex","protocol":"p","version":"1","scenario":"s"}"#;
    let rec = r#"{"type":"expect_outbound","frame":{"method":"turn/start"},"hostTextContains":[]}"#;
    let err = transcript::parse(format!("{header}\n{rec}\n").as_bytes()).unwrap_err();
    assert!(err.to_string().contains("hostTextContains"), "{err}");
}
/// The approval recording up to its server request: initialize, thread/start, turn/start.
fn approval_turn() -> (Replay, PathBuf, Vec<Value>) {
    let (mut r, dir) = setup("inbox_approval_counted_then_answered");
    r.handle(&json!({"id": 1, "method": "initialize", "params": {}}))
        .unwrap();
    r.handle(&json!({"method": "initialized"})).unwrap();
    r.handle(&json!({"id": 2, "method": "thread/start", "params": {"model": "gpt-6-sol"}}))
        .unwrap();
    let thread = r.thread().to_owned();
    let prompt = "Create or overwrite .codex-probe-write-action.txt with exactly this text: codex app-server approval fixture. Use a local shell command or file edit only, then briefly report what happened. Do not read package metadata, use GitHub, use web, or use MCP.";
    let turn = r
        .handle(&json!({"id": 3, "method": "turn/start", "params": {"threadId": thread, "model": "gpt-6-sol", "input": [{"type": "text", "text": prompt}]}}))
        .unwrap();
    (r, dir, turn)
}

/// H1: the turn stops at the recorded approval request; the host's matching reply is checked
/// against the recorded one and the rest of the turn follows it, so the stream is consumed.
#[test]
fn a_host_reply_to_an_approval_releases_the_rest_of_the_turn() {
    let (mut r, dir, turn) = approval_turn();
    let request = turn
        .iter()
        .find(|f| method(f) == "item/commandExecution/requestApproval")
        .expect("the server request is emitted with the turn");
    assert_eq!(request["id"], 0);
    assert!(!turn.iter().any(|f| method(f) == "turn/completed"));
    assert_ne!(r.report.significant_consumed, r.report.significant_total);
    let rest = r
        .handle(&json!({"id": 0, "result": {"decision": "accept"}}))
        .unwrap();
    let methods: Vec<&str> = rest.iter().map(method).collect();
    assert_eq!(methods.first(), Some(&"serverRequest/resolved"));
    assert_eq!(methods.last(), Some(&"turn/completed"));
    assert!(r.report.mismatches.is_empty(), "{:?}", r.report.mismatches);
    assert_eq!(r.report.significant_consumed, r.report.significant_total);
    fs::remove_dir_all(dir).unwrap();
}

/// A reply with another decision, or to a request nothing recorded, is a mismatch.
#[test]
fn a_different_or_unrecorded_reply_is_a_mismatch() {
    let (mut r, dir, _) = approval_turn();
    r.handle(&json!({"id": 0, "result": {"decision": "decline"}}))
        .unwrap();
    assert!(
        r.report
            .mismatches
            .iter()
            .any(|m| m.contains("result differs")),
        "{:?}",
        r.report.mismatches
    );
    assert!(
        r.handle(&json!({"id": 7, "result": {"decision": "accept"}}))
            .unwrap()
            .is_empty()
    );
    assert!(
        r.report
            .mismatches
            .iter()
            .any(|m| m.contains("unrecorded reply to server request 7"))
    );
    fs::remove_dir_all(dir).unwrap();
    // An error reply where the recording accepted (the host could not place the request).
    let (mut r, dir, _) = approval_turn();
    r.handle(
        &json!({"id": 0, "error": {"code": -32603, "message": "No active Codex turn context"}}),
    )
    .unwrap();
    assert!(
        r.report
            .mismatches
            .iter()
            .any(|m| m.contains("error differs")),
        "{:?}",
        r.report.mismatches
    );
    fs::remove_dir_all(dir).unwrap();
}

/// A reply before the turn that carries its request is out of order and emits nothing.
#[test]
fn a_reply_before_its_request_is_out_of_order() {
    let (mut r, dir) = setup("inbox_approval_counted_then_answered");
    r.handle(&json!({"id": 1, "method": "initialize", "params": {}}))
        .unwrap();
    r.handle(&json!({"method": "initialized"})).unwrap();
    r.handle(&json!({"id": 2, "method": "thread/start", "params": {"model": "gpt-6-sol"}}))
        .unwrap();
    let early = r
        .handle(&json!({"id": 0, "result": {"decision": "accept"}}))
        .unwrap();
    assert!(early.is_empty());
    assert!(
        r.report
            .mismatches
            .iter()
            .any(|m| m.contains("out of order reply")),
        "{:?}",
        r.report.mismatches
    );
    fs::remove_dir_all(dir).unwrap();
}

/// r14: completions are one budget for all fake processes of a run.
#[test]
fn the_completion_budget_is_shared_across_processes() {
    let (_r, dir) = setup("simple_turn");
    fs::write(dir.join("release"), "1").unwrap();
    assert!(take_completion(&dir, true).unwrap());
    // A later process (restarted host) does not get the spent release again.
    assert!(!take_completion(&dir, true).unwrap());
    fs::write(dir.join("release"), "2").unwrap();
    assert!(take_completion(&dir, true).unwrap());
    assert!(take_completion(&dir, false).unwrap());
    // r15: an unwritable counter is an error, never a completion.
    fs::write(dir.join("release"), "9").unwrap();
    fs::remove_file(dir.join("completed")).unwrap();
    fs::create_dir(dir.join("completed")).unwrap();
    assert!(take_completion(&dir, true).is_err());
    fs::remove_dir(dir.join("completed")).unwrap();
    // r15: while another handle holds the OS lock it is not taken; once released it is.
    let held = OpenOptions::new()
        .write(true)
        .open(dir.join("completed.lock"))
        .unwrap();
    held.lock().unwrap();
    let other = OpenOptions::new()
        .write(true)
        .open(dir.join("completed.lock"))
        .unwrap();
    assert!(matches!(
        other.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    drop(held);
    assert!(take_completion(&dir, true).unwrap());
    fs::remove_dir_all(dir).unwrap();
}
