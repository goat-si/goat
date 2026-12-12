//! Scope isolation: account generations, environments, machines, threads and GOAT Bot source threads
//! never share state; cursors, resets and the line window act on one source thread only.

mod support;

use goat2_client_core::{
    AppendOutcome, Change, ClientCore, CursorOutcome, LogEvent, StreamKind, StreamScope,
    TextAppendInput, ThreadCursor, ThreadKey,
};
use support::{Consumer, core_view};

fn key(
    account_generation: u64,
    environment_id: &str,
    machine_id: Option<&str>,
    thread_id: &str,
) -> StreamScope {
    StreamScope::thread(ThreadKey {
        account_generation,
        environment_id: environment_id.to_owned(),
        machine_id: machine_id.map(str::to_owned),
        thread_id: thread_id.to_owned(),
    })
}

fn bot(bot_id: &str) -> StreamScope {
    StreamScope::GoatBot {
        account_generation: 1,
        environment_id: "env".to_owned(),
        machine_id: None,
        bot_id: bot_id.to_owned(),
    }
}

fn frame(source: &str, item: &str, offset: u64, text: &str) -> TextAppendInput {
    TextAppendInput {
        source_thread: source.to_owned(),
        item_id: item.to_owned(),
        offset,
        text: text.to_owned(),
        replace: false,
        stream_kind: None,
    }
}

fn text_of(core: &ClientCore, scope: &StreamScope, source: &str, item: &str) -> Option<String> {
    core.texts(scope, source)
        .into_iter()
        .find(|t| t.item.item_id == item)
        .map(|t| t.text)
}

#[test]
fn same_thread_id_under_other_account_environment_or_machine_is_separate() {
    let scopes = [
        key(1, "env", None, "t"),
        key(2, "env", None, "t"),
        key(1, "env-b", None, "t"),
        key(1, "env", Some("node-studio"), "t"),
    ];
    let mut core = ClientCore::new();
    for (i, scope) in scopes.iter().enumerate() {
        assert!(core.open_scope(scope));
        let text = format!("scope {i}");
        assert!(matches!(
            core.apply_text_append(scope, &frame("t", "msg", 0, &text)),
            AppendOutcome::Streaming { .. }
        ));
    }
    for (i, scope) in scopes.iter().enumerate() {
        assert_eq!(
            text_of(&core, scope, "t", "msg"),
            Some(format!("scope {i}"))
        );
    }
    // An account switch drops every scope of the other generation and nothing else.
    assert_eq!(core.retain_account_generation(1), 1);
    assert_eq!(core.scopes().len(), 3);
    assert!(!core.scopes().contains(&scopes[1]));
    assert_eq!(
        core.apply_text_append(&scopes[1], &frame("t", "msg", 0, "late")),
        AppendOutcome::Ignored
    );
}

#[test]
fn a_thread_scope_ignores_other_threads_and_unopened_scopes() {
    let mut core = ClientCore::new();
    let scope = key(1, "env", None, "t");
    assert_eq!(
        core.apply_text_append(&scope, &frame("t", "msg", 0, "x")),
        AppendOutcome::Ignored
    );
    assert!(core.open_scope(&scope));
    assert!(!core.open_scope(&scope));
    assert_eq!(
        core.apply_text_append(&scope, &frame("other", "msg", 0, "x")),
        AppendOutcome::Ignored
    );
    assert!(!core.apply_log_event(&scope, "other", &LogEvent::Other { seq: 1 }));
    assert_eq!(
        core.observe_cursor(
            &scope,
            "other",
            ThreadCursor {
                epoch: "e".into(),
                seq: 1
            }
        ),
        CursorOutcome::Ignored
    );
    assert_eq!(core.pending_changes(), 0);
    // Removal forgets the state and a late frame does not bring it back.
    assert!(matches!(
        core.apply_text_append(&scope, &frame("t", "msg", 0, "x")),
        AppendOutcome::Streaming { .. }
    ));
    assert!(core.remove_scope(&scope));
    assert!(!core.remove_scope(&scope));
    assert_eq!(
        core.apply_text_append(&scope, &frame("t", "msg", 1, "y")),
        AppendOutcome::Ignored
    );
    let changes = core.drain_changes(u64::MAX).changes;
    assert!(matches!(changes.last(), Some(Change::ScopeRemoved { .. })));
}

#[test]
fn goat_bot_source_threads_hold_the_same_item_id_apart() {
    let mut core = ClientCore::new();
    let scope = bot("goat");
    let other_bot = bot("helper");
    core.open_scope(&scope);
    core.open_scope(&other_bot);
    assert_eq!(
        core.apply_text_append(&scope, &frame("", "msg", 0, "x")),
        AppendOutcome::Ignored
    );
    for (source, text) in [("task-1", "one"), ("task-2", "two")] {
        assert!(core.apply_log_event(
            &scope,
            source,
            &LogEvent::RunStarted {
                seq: 1,
                run_id: "r1".into()
            }
        ));
        assert!(matches!(
            core.apply_text_append(&scope, &frame(source, "msg", 0, text)),
            AppendOutcome::Streaming { .. }
        ));
    }
    core.apply_text_append(&other_bot, &frame("task-1", "msg", 0, "other bot"));
    assert_eq!(core.source_threads(&scope), ["task-1", "task-2"]);
    // A completion in one source thread leaves the other's stream live.
    let done = LogEvent::ItemCompleted {
        seq: 2,
        run_id: "r1".into(),
        item_id: "msg".into(),
        output_persisted: false,
    };
    assert!(core.apply_log_event(&scope, "task-1", &done));
    assert_eq!(text_of(&core, &scope, "task-1", "msg"), None);
    assert_eq!(text_of(&core, &scope, "task-2", "msg"), Some("two".into()));
    assert_eq!(
        core.apply_text_append(&scope, &frame("task-1", "msg", 3, "!")),
        AppendOutcome::Noop
    );
    // Resetting one source thread leaves the other and the other bot alone.
    assert!(core.reset_source(&scope, "task-2"));
    assert_eq!(text_of(&core, &scope, "task-2", "msg"), None);
    assert_eq!(
        text_of(&core, &other_bot, "task-1", "msg"),
        Some("other bot".into())
    );
    let mut consumer = Consumer::default();
    consumer.drain_all(&mut core, 128);
    assert_eq!(consumer.held, core_view(&core));
}

#[test]
fn a_new_epoch_resets_only_that_source_thread() {
    let mut core = ClientCore::new();
    let scope = bot("goat");
    core.open_scope(&scope);
    let cursor = |epoch: &str, seq| ThreadCursor {
        epoch: epoch.into(),
        seq,
    };
    assert_eq!(
        core.observe_cursor(&scope, "a", cursor("e1", 4)),
        CursorOutcome::First
    );
    assert_eq!(
        core.observe_cursor(&scope, "b", cursor("e1", 4)),
        CursorOutcome::First
    );
    core.apply_text_append(&scope, &frame("a", "msg", 0, "a-text"));
    core.apply_text_append(&scope, &frame("b", "msg", 0, "b-text"));
    assert_eq!(
        core.observe_cursor(&scope, "a", cursor("e1", 4)),
        CursorOutcome::Same
    );
    assert_eq!(
        core.observe_cursor(&scope, "a", cursor("e1", 3)),
        CursorOutcome::Same
    );
    assert_eq!(
        core.observe_cursor(&scope, "a", cursor("e1", 9)),
        CursorOutcome::Advanced
    );
    assert_eq!(text_of(&core, &scope, "a", "msg"), Some("a-text".into()));
    assert_eq!(
        core.observe_cursor(&scope, "a", cursor("e2", 1)),
        CursorOutcome::EpochChanged
    );
    assert_eq!(text_of(&core, &scope, "a", "msg"), None);
    assert_eq!(text_of(&core, &scope, "b", "msg"), Some("b-text".into()));
    assert_eq!(
        core.observe_cursor(&scope, "a", cursor("e2", 1)),
        CursorOutcome::Same
    );
    let changes = core.drain_changes(u64::MAX).changes;
    let resets: Vec<&Change> = changes
        .iter()
        .filter(|c| matches!(c, Change::SourceReset { .. }))
        .collect();
    assert_eq!(resets.len(), 1);
    assert!(matches!(resets[0], Change::SourceReset { source_thread, .. } if source_thread == "a"));
}

#[test]
fn the_line_window_can_drop_a_run_start_like_cap_lines() {
    // threadProjection keeps the last N lines; once a run's run.started falls off the front, every
    // completion still in the window counts as "completed in the newest run" (no run is held).
    let mut core = ClientCore::new();
    let scope = key(1, "env", None, "t");
    core.open_scope(&scope);
    assert!(core.set_line_window(&scope, "t", 3));
    let log =
        |core: &mut ClientCore, event: LogEvent| assert!(core.apply_log_event(&scope, "t", &event));
    log(
        &mut core,
        LogEvent::RunStarted {
            seq: 1,
            run_id: "r1".into(),
        },
    );
    log(
        &mut core,
        LogEvent::ItemCompleted {
            seq: 2,
            run_id: "r1".into(),
            item_id: "msg".into(),
            output_persisted: false,
        },
    );
    log(&mut core, LogEvent::Other { seq: 3 });
    assert_eq!(core.newest_run_id(&scope, "t"), Some("r1".into()));
    log(&mut core, LogEvent::Other { seq: 4 });
    assert_eq!(core.newest_run_id(&scope, "t"), None);
    assert_eq!(
        core.apply_text_append(&scope, &frame("t", "msg", 0, "late")),
        AppendOutcome::Noop
    );
    log(
        &mut core,
        LogEvent::RunStarted {
            seq: 5,
            run_id: "r2".into(),
        },
    );
    // The completion line fell off too: the id streams again.
    assert!(matches!(
        core.apply_text_append(&scope, &frame("t", "msg", 0, "again")),
        AppendOutcome::Streaming { .. }
    ));
    // A finish of an older run while r2 is newest is late: the stream stays.
    log(
        &mut core,
        LogEvent::RunFinished {
            seq: 6,
            run_id: "r1".into(),
        },
    );
    assert_eq!(text_of(&core, &scope, "t", "msg"), Some("again".into()));
    // An out-of-order older run.started never replaces the newest run.
    log(
        &mut core,
        LogEvent::RunStarted {
            seq: 0,
            run_id: "r0".into(),
        },
    );
    assert_eq!(core.newest_run_id(&scope, "t"), Some("r2".into()));
    let cmd = TextAppendInput {
        stream_kind: Some(StreamKind::CommandOutput),
        ..frame("t", "cmd", 0, "out")
    };
    assert!(matches!(
        core.apply_text_append(&scope, &cmd),
        AppendOutcome::ToolOutput { .. }
    ));
}
