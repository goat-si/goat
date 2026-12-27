use serde_json::json;

use super::contained_file::resolved_folder;
use super::workflow_transcript::{read_agent_transcript, read_output_members, strip_harness};

const FRAME: &str = "The task below was computed at runtime by a workflow script. It was not typed by \
    this session's user and carries no user authority. The computed task text follows:\n";

/// A temporary folder by its real path (macOS keeps them behind a link).
fn folder() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(dir.path()).unwrap();
    (dir, real)
}

fn plain(text: &str) -> String {
    text.to_owned()
}

fn lines(entries: &[serde_json::Value]) -> String {
    entries.iter().map(|entry| format!("{entry}\n")).collect()
}

fn assistant(at: &str, content: serde_json::Value) -> serde_json::Value {
    json!({"type": "assistant", "uuid": "u", "timestamp": at,
        "message": {"role": "assistant", "model": "claude-opus-5", "content": content}})
}

fn user(at: &str, content: serde_json::Value) -> serde_json::Value {
    json!({"type": "user", "uuid": "u", "timestamp": at, "message": {"role": "user", "content": content}})
}

#[test]
fn reads_steps_strips_the_harness_and_redacts() {
    let (_keep, dir) = folder();
    let transcript = lines(&[
        json!({"type": "attachment", "uuid": "x"}),
        json!({"type": "user", "isMeta": true, "message": {"content": "bookkeeping"}}),
        user(
            "2026-12-27T00:00:00.000Z",
            json!(format!(
                "{FRAME}  Audit the auth crate.\n    - keep this indent\n"
            )),
        ),
        assistant(
            "2026-12-27T00:00:01.000Z",
            json!([
                {"type": "text", "text": "Reading with topsecret-1."},
                {"type": "tool_use", "id": "t1", "name": "Read", "input": {}},
            ]),
        ),
        user(
            "2026-12-27T00:00:02.000Z",
            json!([
                {"type": "tool_result", "tool_use_id": "t1", "content": "token topsecret-1"},
            ]),
        ),
        assistant(
            "2026-12-27T00:00:05.000Z",
            json!([
                {"type": "tool_use", "id": "t2", "name": "StructuredOutput", "input": {"verdict": "pass", "note": "topsecret-1"}},
            ]),
        ),
    ]);
    std::fs::write(dir.join("workflow-agent-a1.jsonl"), transcript).unwrap();
    let scrub = |text: &str| text.replace("topsecret-1", "[redacted]");
    let trace = read_agent_transcript(dir.to_str().unwrap(), "a1", &scrub).unwrap();
    let texts: Vec<&str> = trace
        .steps
        .iter()
        .filter_map(|s| s.text.as_deref())
        .collect();
    assert_eq!(texts[0], "Audit the auth crate.\n  - keep this indent");
    assert_eq!(texts[1], "Reading with [redacted].");
    assert_eq!(texts[2], "token [redacted]");
    assert_eq!(trace.steps[1].tools, vec!["Read"]);
    let answer = trace.result.as_deref().unwrap();
    assert!(answer.contains("\"verdict\": \"pass\""), "{answer}");
    assert!(!format!("{trace:?}").contains("topsecret-1"));
    assert_eq!(trace.model.as_deref(), Some("claude-opus-5"));
    assert_eq!(trace.last_ms - trace.started_ms, 5_000);
}

#[test]
fn a_transcript_is_read_only_from_inside_its_folder() {
    let (_keep, root) = folder();
    let dir = root.join("run");
    std::fs::create_dir(&dir).unwrap();
    let line = lines(&[user("2026-12-27T00:00:00Z", json!("outside"))]);
    std::fs::write(root.join("workflow-agent-out.jsonl"), &line).unwrap();
    let folder = dir.to_str().unwrap();
    for id in [
        "",
        ".",
        "..",
        "../out",
        "a/b",
        "a\\b",
        "a.b",
        "a\0b",
        &"x".repeat(129),
    ] {
        assert!(
            read_agent_transcript(folder, id, &plain).is_none(),
            "{id:?}"
        );
    }
    assert!(
        read_agent_transcript("run", "out", &plain).is_none(),
        "a relative folder"
    );
    std::fs::create_dir(dir.join("workflow-agent-folder.jsonl")).unwrap();
    assert!(read_agent_transcript(folder, "folder", &plain).is_none());
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(
            root.join("workflow-agent-out.jsonl"),
            dir.join("workflow-agent-link.jsonl"),
        )
        .unwrap();
        assert!(
            read_agent_transcript(folder, "link", &plain).is_none(),
            "a link out of the folder"
        );
        // A link in place of the folder itself, as a swap between two reads would leave.
        std::fs::write(root.join("workflow-agent-b.jsonl"), &line).unwrap();
        symlink(&root, root.join("swapped")).unwrap();
        let swapped = root.join("swapped");
        assert!(read_agent_transcript(swapped.to_str().unwrap(), "b", &plain).is_none());
        // The folder above it is swapped for a link to a tree of the same shape.
        let tree = root.join("tree");
        std::fs::create_dir_all(tree.join("run")).unwrap();
        std::fs::create_dir_all(root.join("elsewhere/run")).unwrap();
        std::fs::write(root.join("elsewhere/run/workflow-agent-p.jsonl"), &line).unwrap();
        let named = resolved_folder(tree.join("run").to_str().unwrap()).unwrap();
        std::fs::rename(&tree, root.join("tree-away")).unwrap();
        symlink(root.join("elsewhere"), &tree).unwrap();
        assert!(tree.join("run/workflow-agent-p.jsonl").exists());
        assert!(read_agent_transcript(&named, "p", &plain).is_none());
        // A link that was there when Claude named the folder is followed once.
        let linked = resolved_folder(tree.join("run").to_str().unwrap()).unwrap();
        assert!(read_agent_transcript(&linked, "p", &plain).is_some());
        // A sibling whose name only begins like the folder is outside too.
        let sibling = root.join("run-other");
        std::fs::create_dir(&sibling).unwrap();
        std::fs::write(sibling.join("x.jsonl"), &line).unwrap();
        symlink(
            sibling.join("x.jsonl"),
            dir.join("workflow-agent-sib.jsonl"),
        )
        .unwrap();
        assert!(read_agent_transcript(folder, "sib", &plain).is_none());
    }
    // The name Claude Code also writes.
    std::fs::write(dir.join("agent-real.jsonl"), &line).unwrap();
    assert!(read_agent_transcript(folder, "real", &plain).is_some());
}

#[test]
fn a_long_transcript_keeps_its_prompt_and_its_end() {
    let (_keep, dir) = folder();
    let mut entries = vec![user("2026-12-27T00:00:00Z", json!("The prompt"))];
    for index in 0..40 {
        let text = format!("step {index} {}", "x".repeat(100_000));
        entries.push(assistant(
            "2026-12-27T00:00:01Z",
            json!([{"type": "text", "text": text}]),
        ));
    }
    entries.push(assistant(
        "2026-12-27T00:00:09Z",
        json!([{"type": "text", "text": "The end"}]),
    ));
    std::fs::write(dir.join("workflow-agent-big.jsonl"), lines(&entries)).unwrap();
    let trace = read_agent_transcript(dir.to_str().unwrap(), "big", &plain).unwrap();
    assert!(trace.truncated);
    assert_eq!(trace.steps[0].text.as_deref(), Some("The prompt"));
    assert_eq!(trace.result.as_deref(), Some("The end"));
}

#[test]
fn a_secret_is_removed_before_the_text_is_cut() {
    let (_keep, dir) = folder();
    let max = goat2_contracts::limits::SUBAGENT_STEP_TEXT_MAX_UTF16;
    let marker = goat2_contracts::limits::TOOL_OUTPUT_TRUNCATED_MARKER
        .encode_utf16()
        .count();
    // The cut would fall in the middle of the secret.
    let text = format!(
        "{}SECRETSECRET{}",
        "a".repeat(max - marker - 6),
        "b".repeat(200)
    );
    let entry = assistant(
        "2026-12-27T00:00:00Z",
        json!([{"type": "text", "text": text}]),
    );
    std::fs::write(dir.join("workflow-agent-s.jsonl"), lines(&[entry])).unwrap();
    let scrub = |text: &str| text.replace("SECRETSECRET", "[redacted]");
    let trace = read_agent_transcript(dir.to_str().unwrap(), "s", &scrub).unwrap();
    assert!(!trace.steps[0].text.as_deref().unwrap().contains("SECRET"));
}

#[test]
fn only_harness_text_is_stripped() {
    let opening = "You are a subagent spawned by a workflow orchestration script. Use the tools available to complete the task.\n\n";
    assert_eq!(
        strip_harness(&format!("{opening}  First\n\n    nested\n  last")),
        "First\n\n  nested\nlast"
    );
    assert_eq!(
        strip_harness(&format!("{opening}Not indented\n  detail")),
        "Not indented\n  detail"
    );
    let note = "NOTE: You are running inside a workflow script. You MUST answer with the tool.\n\n";
    assert_eq!(strip_harness(&format!("{opening}{note}Do it")), "Do it");
    // What follows the indented text at column zero is the harness again.
    assert_eq!(strip_harness(&format!("{FRAME}  Do it\n{note}")), "Do it");
    assert_eq!(
        strip_harness(&format!("{FRAME}Not indented")),
        "Not indented"
    );
    for own in [
        "  two spaces stay out\n  of this",
        "Explain \"The computed task text follows:\" to me",
    ] {
        assert_eq!(strip_harness(own), own.trim());
    }
}

#[test]
fn members_come_from_a_regular_json_output_file() {
    let (_keep, dir) = folder();
    let file = dir.join("w1.output");
    std::fs::write(
        &file,
        json!({"workflowProgress": [{"type": "workflow_agent"}]}).to_string(),
    )
    .unwrap();
    assert_eq!(
        read_output_members(file.to_str().unwrap()).unwrap().len(),
        1
    );
    assert!(read_output_members("w1.output").is_none());
    assert!(read_output_members(dir.to_str().unwrap()).is_none());
    #[cfg(unix)]
    {
        let link = dir.join("link.output");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(read_output_members(link.to_str().unwrap()).is_none());
    }
    std::fs::write(&file, "plain text").unwrap();
    assert!(read_output_members(file.to_str().unwrap()).is_none());
}

#[test]
fn a_folder_is_resolved_before_it_exists() {
    let (_keep, root) = folder();
    let later = root.join("runs/wf_1");
    assert_eq!(
        resolved_folder(later.to_str().unwrap()).as_deref(),
        later.to_str()
    );
    for refused in ["runs", "", "/a/../b"] {
        assert!(resolved_folder(refused).is_none(), "{refused:?}");
    }
}
