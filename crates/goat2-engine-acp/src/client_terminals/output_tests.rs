//! What the agent gets of a long command output, and the file that holds the rest.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use super::super::{ClientTerminalOptions, ClientTerminals, TerminalEnvironment};
use super::*;

const SECRET: &str = "session-bearer-value";
/// 108,894 bytes of numbers, an error on the last line and a failing exit code.
const LONG: &str =
    "echo START; seq 1 20000; echo 'token session-bearer-value'; echo '오류: boom'; exit 101";

fn terminals(thread_dir: &Path, writes: &Arc<AtomicUsize>) -> ClientTerminals {
    let (dir, writes) = (thread_dir.to_path_buf(), Arc::clone(writes));
    let sink: ToolOutputSink = Arc::new(move |thread, name, text| {
        assert_eq!(thread.as_str(), "thr_1");
        writes.fetch_add(1, Ordering::SeqCst);
        goat2_engine_api::output_cap::write_spill(&dir, name, text.as_bytes()).ok()
    });
    ClientTerminals::new(
        ClientTerminalOptions::default(),
        std::env::temp_dir().to_string_lossy().into_owned(),
        TerminalEnvironment::default(),
    )
    .with_output_files(
        ThreadId::from("thr_1"),
        sink,
        Arc::new(ToolRedaction::new(SECRET, None)),
    )
}

fn start(terminals: &ClientTerminals, script: &str, limit: Option<u64>) -> Value {
    let mut request = json!({"sessionId": "s", "command": "/bin/sh", "args": ["-c", script]});
    if let Some(limit) = limit {
        request["outputByteLimit"] = json!(limit);
    }
    let created = terminals.create(&request).expect("terminal");
    json!({"sessionId": "s", "terminalId": created["terminalId"]})
}

fn spill_files(thread_dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(thread_dir.join("scratch/tool-output"))
        .map(|dir| dir.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default()
}

#[tokio::test]
async fn a_long_output_is_cut_in_the_middle_and_saved_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let writes = Arc::new(AtomicUsize::new(0));
    let terminals = terminals(dir.path(), &writes);
    let id = start(&terminals, LONG, None);
    terminals.wait_for_exit(&id).await.expect("exit");
    let (one, two) = (
        terminals.output(&id).expect("output"),
        terminals.output(&id).expect("output"),
    );
    // A release right behind the requests does not take their terminal away.
    terminals.release(&id).await.expect("release");
    let (one, two) = tokio::join!(one, two);
    assert_eq!(one, two);
    assert_eq!(one["truncated"], true);
    assert_eq!(one["exitStatus"], json!({"exitCode": 101, "signal": null}));
    let text = one["output"].as_str().expect("text");
    assert!(text.len() <= ANSWER_HEAD_BYTES + ANSWER_TAIL_BYTES + 512);
    assert!(text.starts_with("START\n1\n2\n") && text.ends_with("오류: boom\n"));

    assert_eq!(writes.load(Ordering::SeqCst), 1);
    let files = spill_files(dir.path());
    assert_eq!(files.len(), 1);
    assert!(text.contains(&files[0].display().to_string()), "{text}");
    let saved = std::fs::read_to_string(&files[0]).expect("file");
    assert!(!saved.contains(SECRET));
    let whole = terminals.snapshot("s", "goat2-term-1").expect("snapshot");
    assert_eq!(saved, whole.replace(SECRET, "[redacted]"));
    assert_eq!(
        whole.lines().count(),
        20_003,
        "the timeline keeps every line"
    );
}

#[tokio::test]
async fn short_output_and_the_agents_own_limit_are_answered_as_before() {
    let dir = tempfile::tempdir().expect("tempdir");
    let writes = Arc::new(AtomicUsize::new(0));
    let terminals = terminals(dir.path(), &writes);
    let short = start(&terminals, "printf done", None);
    terminals.wait_for_exit(&short).await.expect("exit");
    let answer = terminals.output(&short).expect("output").await;
    assert_eq!(answer["output"], "done");
    assert_eq!(answer["truncated"], false);

    let limited = start(&terminals, LONG, Some(1_000));
    terminals.wait_for_exit(&limited).await.expect("exit");
    let answer = terminals.output(&limited).expect("output").await;
    let text = answer["output"].as_str().expect("text");
    assert!(text.len() <= 1_000 && text.ends_with("오류: boom\n"));
    assert!(!text.contains("omitted"));
    assert_eq!(answer["truncated"], true);
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    terminals.dispose_all().await;
}

#[tokio::test]
async fn a_running_command_gets_no_file_yet() {
    let dir = tempfile::tempdir().expect("tempdir");
    let writes = Arc::new(AtomicUsize::new(0));
    let terminals = terminals(dir.path(), &writes);
    let id = start(&terminals, "seq 1 20000; echo READY; exec sleep 30", None);
    let printed = async {
        while !terminals
            .snapshot("s", "goat2-term-1")
            .is_some_and(|text| text.ends_with("READY\n"))
        {
            // discipline-allow: test-fixed-sleep poll interval of a bounded wait
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), printed)
        .await
        .expect("the command printed");
    let answer = terminals.output(&id).expect("output").await;
    let text = answer["output"].as_str().expect("text");
    assert!(text.contains("The command still runs") && text.ends_with("READY\n"));
    assert_eq!(answer["truncated"], true);
    assert!(answer.get("exitStatus").is_none());
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    terminals.dispose_all().await;
}

#[test]
fn the_first_bytes_outlive_the_retained_output() {
    let mut buffer = OutputBuffer::new(10).keeping_head(4);
    buffer.append(b"ab".to_vec());
    buffer.append(b"cdefghij".to_vec());
    let held = |buffer: &OutputBuffer| {
        let held = buffer.held();
        (held.bytes, held.gone)
    };
    assert_eq!(held(&buffer), (b"abcdefghij".to_vec(), 0));
    buffer.append(b"klm".to_vec());
    // The start left the retained output and is still whole with it.
    assert_eq!(held(&buffer), (b"abcdefghijklm".to_vec(), 0));
    buffer.append(b"nopq".to_vec());
    let (bytes, gone) = held(&buffer);
    assert_eq!(gone, 3);
    assert_eq!(bytes, b"abcd\n[... 3 bytes not kept ...]\nhijklmnopq");
    assert_eq!(buffer.read(), "hijklmnopq");
}

/// Lines of ten bytes past the retained output: the answer counts what was dropped before it too.
#[tokio::test]
async fn counts_cover_what_was_not_kept() {
    let mut buffer = OutputBuffer::new(100_000).keeping_head(ANSWER_HEAD_BYTES);
    for number in 0..50_000 {
        buffer.append(format!("{number:09}\n").into_bytes());
    }
    let (saved, number) = (OnceCell::new(), "1");
    let (text, cut) = answer(buffer.held(), false, None, &saved, number).await;
    assert!(cut);
    let shown: Vec<&str> = text.lines().filter(|line| !line.starts_with('[')).collect();
    assert_eq!(
        (shown[0], shown[shown.len() - 1]),
        ("000000000", "000049999")
    );
    let omitted = 50_000 - shown.len();
    let counts = format!(
        "[... {} bytes ({omitted} lines) omitted of 500000 bytes (50000 lines",
        omitted * 10
    );
    assert!(text.contains(&counts), "{counts} not in the marker");
}

#[tokio::test]
async fn a_file_of_output_whose_reading_stopped_is_not_called_full() {
    let dir = tempfile::tempdir().expect("tempdir");
    let folder = dir.path().to_path_buf();
    let files = OutputFiles {
        thread: ThreadId::from("thr_1"),
        sink: Arc::new(move |_, name, text| {
            goat2_engine_api::output_cap::write_spill(&folder, name, text.as_bytes()).ok()
        }),
        redaction: Arc::new(ToolRedaction::new(SECRET, None)),
        session: "s".to_owned(),
    };
    let mut buffer = OutputBuffer::new(1_000_000).keeping_head(ANSWER_HEAD_BYTES);
    buffer.append(vec![b'x'; 100_000]);
    let (whole, _) = answer(
        buffer.held(),
        true,
        Some(files.clone()),
        &OnceCell::new(),
        "1",
    )
    .await;
    assert!(whole.contains("Full output, secrets removed: "));
    buffer.incomplete = true;
    let (stopped, _) = answer(buffer.held(), true, Some(files), &OnceCell::new(), "2").await;
    assert!(!stopped.contains("Full output"));
    assert!(stopped.contains("Output until reading stopped after the exit"));
}

#[test]
fn a_gap_never_leaves_half_a_character() {
    // Three bytes of the second emoji fit in the start, and the retained rest begins inside another.
    let text = "🚀".repeat(10);
    let mut buffer = OutputBuffer::new(10).keeping_head(7);
    buffer.append(text.into_bytes());
    let held = buffer.held();
    assert_eq!(held.gone, 40 - 4 - 8);
    assert_eq!(
        String::from_utf8(held.bytes).expect("whole characters"),
        "🚀\n[... 28 bytes not kept ...]\n🚀🚀"
    );
    for (bytes, whole) in [
        ("줄".as_bytes(), 3),
        (&"줄".as_bytes()[..2], 0),
        (b"ab", 2),
        (b"", 0),
    ] {
        assert_eq!(whole_chars(bytes), whole);
    }
}

/// The retained rest is about as long as the tail of the answer, so the note for the gap falls in the
/// omitted part, across its edge and in the tail. The counts add up in each case.
#[tokio::test]
async fn counts_hold_when_the_gap_meets_the_tail() {
    for retained in (ANSWER_TAIL_BYTES - 60)..(ANSWER_TAIL_BYTES + 60) {
        let mut buffer = OutputBuffer::new(retained).keeping_head(ANSWER_HEAD_BYTES);
        buffer.append(vec![b'x'; 200_000]);
        let (text, cut) = answer(buffer.held(), false, None, &OnceCell::new(), "1").await;
        assert!(cut);
        let shown = text.bytes().filter(|b| *b == b'x').count();
        if let Some((_, counts)) = text.split_once("omitted of ") {
            assert!(counts.starts_with("200000 bytes"), "{retained}");
            assert!(
                text.contains(&format!("[... {} bytes (", 200_000 - shown)),
                "{retained}: {shown} shown"
            );
        }
    }
}
