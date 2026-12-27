//! Documents from a message to a search result, through a real worker process.
//!
//! This binary starts itself as the worker, exactly as goat2-host does, so it has its own main: a
//! test harness would print to the stdout the worker answers on.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ChatAttachment, ChatAttachmentTypeKnown, EngineConfig, FollowUpMode, InputAccepted, InputId,
    InputMode, InputSource, LogEvent, ModelSelection, RunFinished, RunId, RunOutcome, RunStarted,
    RuntimeMode, ThreadCreated, ThreadId, ThreadKind,
};
use goat2_host_search::backfill::NoPressure;
use goat2_host_search::documents::worker::{WORKER_FLAG, maybe_run_from_args};
use goat2_host_search::documents::{DocumentFormat, WorkerCommand};
use goat2_host_search::{SearchIndex, SearchMatch, SearchRequest, SearchingStore};
use goat2_host_store::{LaneAStore, ThreadStore};
use goat2_host_testkit as _;

#[path = "../src/search/documents/testdata/build.rs"]
mod build;

fn main() {
    if let Some(code) = maybe_run_from_args() {
        std::process::exit(code);
    }
    let tests: [(&str, fn()); 5] = [
        (
            "attached_files_of_every_format_are_found",
            attached_files_of_every_format_are_found,
        ),
        (
            "named_files_are_found_and_links_out_are_not",
            named_files_are_found_and_links_out_are_not,
        ),
        (
            "a_hostile_file_gives_no_text_and_the_next_one_is_read",
            a_hostile_file_gives_no_text_and_the_next_one_is_read,
        ),
        (
            "the_store_closes_while_a_worker_hangs",
            the_store_closes_while_a_worker_hangs,
        ),
        (
            "the_worker_refuses_bad_arguments",
            the_worker_refuses_bad_arguments,
        ),
    ];
    let filter = std::env::args().skip(1).find(|arg| !arg.starts_with('-'));
    for (name, test) in tests {
        if filter.as_ref().is_none_or(|filter| name.contains(filter)) {
            test();
            println!("test {name} ... ok");
        }
    }
}

struct Fixture {
    index: Arc<SearchIndex>,
    store: SearchingStore,
    dir: tempfile::TempDir,
}

fn open(command: WorkerCommand) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    index.set_document_worker(command, Arc::new(NoPressure));
    let store = SearchingStore::new(Arc::new(lane), index.clone());
    index.catch_up(&store).unwrap();
    Fixture { index, store, dir }
}

fn worker() -> WorkerCommand {
    WorkerCommand {
        program: std::env::current_exe().unwrap(),
        args: vec![WORKER_FLAG.into()],
    }
}

fn thread(f: &Fixture, id: &str, cwd: &Path) -> ThreadId {
    let id = ThreadId::from(id);
    let created = ThreadCreated {
        google_workspace_connectors: None,
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "Quiet title".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: cwd.to_str().unwrap().into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
    };
    f.store.create(&id, created).unwrap();
    id
}

fn send(f: &Fixture, id: &ThreadId, input: &str, text: &str, files: Vec<ChatAttachment>) {
    let accepted = LogEvent::InputAccepted(InputAccepted {
        context_records: Vec::new(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: InputId::from(input),
        from: InputSource::User,
        kind: None,
        source: None,
        request_hash: None,
        mode: InputMode::Followup,
        text: text.into(),
        attachments: files,
        client_request_id: format!("c-{input}"),
        starts_run: false,
        model_override: None,
        quoted_message: None,
        trigger: None,
    });
    let started = LogEvent::RunStarted(RunStarted {
        run_id: RunId::from(format!("run-{input}").as_str()),
        input_ids: vec![InputId::from(input)],
        generation: 1,
        engine_ref: None,
    });
    let finished = LogEvent::RunFinished(RunFinished {
        run_id: RunId::from(format!("run-{input}").as_str()),
        outcome: RunOutcome::Completed,
        reason: None,
        token_usage: None,
        stopped_by: None,
        model_unavailable: None,
    });
    f.store
        .append(id, vec![accepted, started, finished])
        .unwrap();
}

fn attach(f: &Fixture, id: &ThreadId, name: &str, bytes: &[u8]) -> ChatAttachment {
    ChatAttachment {
        kind: ChatAttachmentTypeKnown::File.into(),
        id: name.into(),
        name: name.into(),
        mime_type: "application/octet-stream".into(),
        size_bytes: bytes.len() as u64,
        blob: Some(f.store.put_blob(id, name, bytes).unwrap()),
        duration_ms: None,
        width: None,
        height: None,
    }
}

fn search(f: &Fixture, query: &str) -> Vec<SearchMatch> {
    f.index
        .search(&SearchRequest {
            query: query.into(),
            limit: 50,
            ..SearchRequest::default()
        })
        .unwrap()
        .matches
}

/// Waits until no document is left to read.
fn settle(f: &Fixture) {
    assert!(f.index.wait_indexed(Duration::from_secs(20)));
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let left: i64 = f
            .index
            .write
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM documents WHERE state < 2", [], |r| {
                r.get(0)
            })
            .unwrap();
        if left == 0 {
            return;
        }
        // discipline-allow: test-wall-clock the bound of a poll
        assert!(Instant::now() < until, "{left} documents not read");
        // discipline-allow: test-fixed-sleep a poll with a deadline
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn attached_files_of_every_format_are_found() {
    let f = open(worker());
    let id = thread(&f, "attached", f.dir.path());
    let pdf = include_bytes!("../src/search/documents/testdata/printed-report.pdf");
    let files = [
        (
            "report.docx",
            build::docx("the aardvark clause"),
            "aardvark",
        ),
        ("numbers.xlsx", build::xlsx("bandicoot costs"), "bandicoot"),
        (
            "deck.pptx",
            build::pptx(&["intro", "capybara plan"]),
            "capybara",
        ),
        ("printed.pdf", pdf.to_vec(), "Operating costs fell"),
    ];
    for (n, (name, bytes, _)) in files.iter().enumerate() {
        let file = attach(&f, &id, name, bytes);
        send(&f, &id, &format!("in-{n}"), "please read this", vec![file]);
    }
    settle(&f);
    for (n, (name, _, query)) in files.iter().enumerate() {
        let found = search(&f, query);
        assert_eq!(found.len(), 1, "{query}");
        assert_eq!(found[0].message_id.as_deref(), Some(&*format!("in-{n}")));
        assert!(found[0].snippet.starts_with(name), "{}", found[0].snippet);
    }
}

fn named_files_are_found_and_links_out_are_not() {
    let f = open(worker());
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join("docs")).unwrap();
    std::fs::write(
        project.path().join("docs/q3 plan.docx"),
        build::docx("dugong budget"),
    )
    .unwrap();
    std::fs::write(
        outside.path().join("private.docx"),
        build::docx("echidna secret"),
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside.path().join("private.docx"),
        project.path().join("link.docx"),
    )
    .unwrap();
    let id = thread(&f, "named", project.path());
    let absolute = outside.path().join("private.docx");
    let text = format!(
        "Compare [the plan](docs/q3%20plan.docx), link.docx and {}",
        absolute.display()
    );
    send(&f, &id, "in-1", &text, Vec::new());
    settle(&f);
    assert_eq!(search(&f, "dugong").len(), 1);
    assert!(search(&f, "echidna").is_empty());
}

fn a_hostile_file_gives_no_text_and_the_next_one_is_read() {
    let f = open(worker());
    let id = thread(&f, "hostile", f.dir.path());
    let bomb = build::docx(&" ".repeat(40 * 1024 * 1024));
    let bomb = attach(&f, &id, "bomb.docx", &bomb);
    let good = attach(&f, &id, "good.docx", &build::docx("fennec notes"));
    send(&f, &id, "in-1", "two files", vec![bomb, good]);
    settle(&f);
    assert_eq!(search(&f, "fennec").len(), 1);
    let refused: i64 = f
        .index
        .write
        .lock()
        .unwrap()
        .query_row("SELECT count(*) FROM documents WHERE state = 3", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(refused, 1);
}

/// A worker that never answers must not hold the store (and so the host's exit).
fn the_store_closes_while_a_worker_hangs() {
    #[cfg(unix)]
    {
        let proof = tempfile::tempdir().unwrap();
        let started = proof.path().join("started");
        let script = format!("echo $$ > '{}'; exec sleep 600", started.display());
        let f = open(WorkerCommand {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("PATH=/usr/bin:/bin; {script}").into()],
        });
        let id = thread(&f, "hang", f.dir.path());
        let file = attach(&f, &id, "a.docx", b"x");
        send(&f, &id, "in-1", "one file", vec![file]);
        let until = Instant::now() + Duration::from_secs(20);
        let pid: i32 = loop {
            if let Some(pid) = std::fs::read_to_string(&started)
                .ok()
                .and_then(|pid| pid.trim().parse().ok())
            {
                break pid;
            }
            // discipline-allow: test-wall-clock the bound of a poll
            assert!(Instant::now() < until, "the fake worker did not start");
            // discipline-allow: test-fixed-sleep a poll with a deadline
            std::thread::sleep(Duration::from_millis(10));
        };
        let index = f.index.clone();
        let closing = Instant::now();
        drop(f.store);
        assert!(
            closing.elapsed() < Duration::from_secs(10),
            "{:?}",
            closing.elapsed()
        );
        // SAFETY: signal 0 only asks whether the process exists.
        assert_ne!(
            unsafe { libc::kill(pid, 0) },
            0,
            "the worker is still there"
        );
        // The interrupted read does not count as an attempt.
        let attempts: i64 = index
            .write
            .lock()
            .unwrap()
            .query_row("SELECT attempts FROM documents", [], |r| r.get(0))
            .unwrap();
        assert_eq!(attempts, 0);
    }
}

fn the_worker_refuses_bad_arguments() {
    for args in [
        &[WORKER_FLAG][..],
        &[WORKER_FLAG, "exe"],
        &[WORKER_FLAG, "pdf", "more"],
    ] {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(args)
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(2), "{args:?}");
    }
    assert_eq!(DocumentFormat::parse("PDF"), Some(DocumentFormat::Pdf));
}
