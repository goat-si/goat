//! Imports from synthetic Codex homes. Every test that imports also proves the home unchanged.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;

use goat2_contracts::{LogEvent, ProviderInstanceId, RunOutcome, TurnItemBody};
use goat2_host_store::LaneAStore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::*;

fn id(n: u32) -> String {
    format!("019b7d00-0000-7000-8000-{n:012x}")
}

struct Fixture {
    codex: tempfile::TempDir,
    data: tempfile::TempDir,
    work: tempfile::TempDir,
}

fn line(at: &str, kind: &str, payload: Value) -> String {
    json!({"timestamp": at, "type": kind, "payload": payload}).to_string()
}

fn event(at: &str, payload: Value) -> String {
    line(at, "event_msg", payload)
}

fn item(at: &str, item: Value) -> String {
    event(at, json!({"type": "item_completed", "item": item}))
}

fn text(kind: &str, text: &str) -> Value {
    json!({"type": kind, "id": "x", "content": [{"type": "text", "text": text}]})
}

const T0: &str = "2026-01-02T03:04:05.000Z";
const T1: &str = "2026-01-02T03:04:06.000Z";
const T2: &str = "2026-01-02T03:04:07.000Z";

impl Fixture {
    fn new() -> Self {
        let made = || tempfile::tempdir().expect("temp dir");
        Self {
            codex: made(),
            data: made(),
            work: made(),
        }
    }

    fn cwd(&self) -> String {
        self.work.path().to_string_lossy().into_owned()
    }

    fn meta(&self, id: &str, change: Value) -> String {
        let mut meta = json!({
            "id": id, "timestamp": T0, "cwd": self.cwd(), "originator": "Codex Desktop",
            "source": "vscode", "model_provider": "openai",
        });
        for (key, value) in change.as_object().expect("object") {
            meta[key] = value.clone();
        }
        line(T0, "session_meta", meta)
    }

    fn turn(turn: &str, ask: &str, answer: &str) -> Vec<String> {
        vec![
            event(T0, json!({"type": "task_started", "turn_id": turn})),
            line(
                T0,
                "turn_context",
                json!({"turn_id": turn, "model": "gpt-6-luna"}),
            ),
            item(T0, text("UserMessage", ask)),
            item(T1, text("AgentMessage", answer)),
            event(T2, json!({"type": "task_complete", "turn_id": turn})),
        ]
    }

    /// Write a session file whose last write was an hour ago.
    fn write(&self, id: &str, archived: bool, lines: &[String]) -> PathBuf {
        let dir = if archived {
            self.codex.path().join("archived_sessions")
        } else {
            self.codex.path().join("sessions/2026/01/02")
        };
        fs::create_dir_all(&dir).expect("dir");
        let path = dir.join(format!("rollout-2026-01-02T03-04-05-{id}.jsonl"));
        fs::write(&path, lines.join("\n") + "\n").expect("write");
        self.touch(&path, Duration::from_secs(3600));
        path
    }

    fn touch(&self, path: &Path, ago: Duration) {
        fs::File::options()
            .append(true)
            .open(path)
            .and_then(|f| f.set_modified(SystemTime::now() - ago))
            .expect("mtime");
    }

    fn simple(&self, n: u32, archived: bool) -> PathBuf {
        let mut lines = vec![self.meta(&id(n), json!({}))];
        lines.extend(Self::turn("t1", &format!("question {n}"), "answer"));
        self.write(&id(n), archived, &lines)
    }

    /// Path, size, time and hash of everything in the Codex home.
    fn snapshot(&self) -> BTreeMap<PathBuf, (u64, Option<SystemTime>, String)> {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, (u64, Option<SystemTime>, String)>) {
            for entry in fs::read_dir(dir).expect("read dir").flatten() {
                let (path, meta) = (entry.path(), entry.metadata().expect("meta"));
                if meta.is_dir() {
                    out.insert(path.clone(), (0, meta.modified().ok(), String::new()));
                    walk(&path, out);
                } else {
                    let hash = format!("{:x}", Sha256::digest(fs::read(&path).expect("read")));
                    out.insert(path, (meta.len(), meta.modified().ok(), hash));
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(self.codex.path(), &mut out);
        out
    }

    fn store(&self) -> LaneAStore {
        LaneAStore::open(self.data.path()).expect("store").0
    }
}

fn codex_engine(model: Option<&str>) -> Engine {
    Engine {
        model_selection: ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: model.unwrap_or("default").to_owned(),
            options: None,
        },
        resumes: true,
    }
}

fn no_codex(_: Option<&str>) -> Engine {
    Engine {
        model_selection: ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "claude".into(),
            options: None,
        },
        resumes: false,
    }
}

fn host<'a>(f: &Fixture, engine: &'a dyn Fn(Option<&str>) -> Engine) -> Host<'a> {
    Host {
        codex_home: f.codex.path().to_path_buf(),
        person_home: None,
        data_dir: f.data.path().to_path_buf(),
        default_cwd: "/default".into(),
        runtime_mode: RuntimeMode::FullAccess,
        known: Known {
            engine_sessions: HashSet::new(),
            recently_deleted: HashSet::new(),
        },
        folder: &folder_answers,
        engine,
    }
}

/// Projects by folder, made on demand.
#[derive(Default)]
struct Projects(RefCell<BTreeMap<String, ProjectId>>);

impl Goat1Projects for Projects {
    fn find(&mut self, _: &str, root: &str) -> ProjectChoice {
        match self.0.borrow().get(root) {
            Some(id) => ProjectChoice::Matched(id.clone()),
            None if Path::new(root).is_dir() => ProjectChoice::WouldCreate,
            None => ProjectChoice::Missing,
        }
    }
    fn create(&mut self, id: &ProjectId, _: &str, root: &str) -> ProjectChoice {
        self.0.borrow_mut().insert(root.to_owned(), id.clone());
        ProjectChoice::Created(id.clone())
    }
}

fn import_ids(f: &Fixture, store: &LaneAStore, ids: &[String]) -> CodexImportReport {
    import(
        &host(f, &codex_engine),
        store,
        &mut Projects::default(),
        ids,
        &|_| {},
    )
    .expect("import")
}

fn events(store: &LaneAStore, n: u32) -> Vec<LogEvent> {
    let thread = codex_thread_id(&id(n)).expect("id");
    store
        .read_after(&thread, 0)
        .expect("lines")
        .into_iter()
        .map(|line| line.event)
        .collect()
}

fn reasons(report: &CodexImportReport) -> Vec<(String, Why)> {
    let pair = |p: &CodexImportProblem| (p.id.clone(), p.reason.clone());
    report.problems.iter().map(pair).collect()
}

#[test]
fn the_catalog_lists_a_persons_conversations_and_counts_the_rest() {
    let f = Fixture::new();
    f.simple(1, false);
    f.simple(2, true);
    let write = |n: u32, change: Value| {
        f.write(&id(n), false, &[f.meta(&id(n), change)]);
    };
    write(3, json!({"source": {"subagent": "review"}}));
    write(4, json!({"source": "exec", "originator": "codex_exec"}));
    write(5, json!({"originator": "Another App"}));
    write(6, json!({}));
    f.write(&id(7), false, &["not json".into()]);
    let before = f.snapshot();
    let store = f.store();
    let mut host = host(&f, &codex_engine);
    host.known.engine_sessions.insert(id(6));
    let list = catalog(&host, &store, &mut Projects::default(), None, None);
    let mut ids: Vec<_> = list
        .threads
        .iter()
        .map(|t| (t.id.clone(), t.archived))
        .collect();
    ids.sort();
    assert_eq!(ids, [(id(1), false), (id(2), true)]);
    assert!(list.threads.iter().any(|t| t.title == "question 1"));
    let out = &list.left_out;
    assert_eq!(
        (
            out.subagents,
            out.automated,
            out.other_apps,
            out.in_goat,
            out.unreadable
        ),
        (1, 1, 1, 1, 1)
    );
    assert_eq!(list.projects.len(), 1);
    assert_eq!(list.projects[0].folder, f.cwd());
    let only = catalog(&host, &store, &mut Projects::default(), Some(true), None);
    assert_eq!(only.threads.len(), 1);
    // Asked for by id, what the list leaves out stays out.
    let ids = [id(3), id(4), id(5), id(6)];
    let report = import(&host, &store, &mut Projects::default(), &ids, &|_| {}).expect("import");
    assert_eq!((report.imported, report.already_present), (0, 1));
    assert_eq!(
        reasons(&report),
        [3, 4, 5].map(|n| (id(n), Why::NotFound)).to_vec()
    );
    assert_eq!(before, f.snapshot(), "listing changed the Codex home");
}

#[test]
fn an_active_conversation_keeps_its_session_and_an_archived_one_carries_its_history() {
    let f = Fixture::new();
    f.simple(1, false);
    f.simple(2, true);
    let before = f.snapshot();
    let store = f.store();
    let report = import_ids(&f, &store, &[id(1), id(2)]);
    assert_eq!(
        (report.imported, report.problems.len()),
        (2, 0),
        "{report:?}"
    );
    let card = |n: u32| {
        store
            .card(&codex_thread_id(&id(n)).expect("id"))
            .expect("card")
    };

    let active = card(1);
    assert_eq!(
        active.engine_ref.as_ref().map(|r| r.id.clone()),
        Some(id(1))
    );
    assert_eq!(active.title, "question 1");
    assert_eq!(active.engine.model_selection.model, "gpt-6-luna");
    assert!(active.archived_at.is_none() && active.project_id.is_some());
    assert_eq!(active.resolved_cwd(), f.cwd());
    assert_eq!(
        active.created_at.as_ref().map(|t| t.0.as_str()),
        Some("2026-01-02T03:04:05Z")
    );

    let archived = card(2);
    assert_eq!(archived.engine_ref, None);
    assert!(archived.archived_at.is_some());
    let fold = store.fold(&archived.id).expect("fold");
    let carried = fold.branch_state.and_then(|b| b.pending_carryover);
    assert_eq!(
        carried.map(|c| c.target_head_run_id.to_string()).as_deref(),
        Some("codex-t1")
    );

    let texts: Vec<String> = events(&store, 1)
        .iter()
        .filter_map(|e| match e {
            LogEvent::InputAccepted(i) => Some(i.text.clone()),
            LogEvent::ItemCompleted(i) => match &i.item.body {
                TurnItemBody::AssistantMessage { text, .. } => Some(text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["question 1", "answer"]);
    assert_eq!(before, f.snapshot(), "the import changed the Codex home");
}

#[test]
fn a_turn_taken_back_does_not_take_the_one_before_it_along() {
    let f = Fixture::new();
    let back = event(T2, json!({"type": "thread_rolled_back", "num_turns": 1}));
    let asked = |store: &LaneAStore, n: u32| -> Vec<String> {
        let text = |e: LogEvent| match e {
            LogEvent::InputAccepted(input) => Some(input.text.clone()),
            _ => None,
        };
        events(store, n).into_iter().filter_map(text).collect()
    };
    // Codex compacted before it wrote the message down.
    let mut compacted = vec![f.meta(&id(1), json!({}))];
    compacted.extend(Fixture::turn("t1", "keep", "answer"));
    let mut second = Fixture::turn("t2", "gone", "answer");
    second.insert(1, item(T0, json!({"type": "ContextCompaction", "id": "c"})));
    compacted.extend(second);
    compacted.push(back.clone());
    f.write(&id(1), true, &compacted);
    // Only an image, stopped before an answer: a turn that makes no run.
    let mut image = vec![f.meta(&id(2), json!({}))];
    image.push(event(
        T0,
        json!({"type": "user_message", "message": "keep"}),
    ));
    image.push(event(
        T1,
        json!({"type": "agent_message", "message": "answer"}),
    ));
    image.push(event(
        T1,
        json!({"type": "user_message", "message": "", "images": ["x"]}),
    ));
    image.push(back);
    f.write(&id(2), true, &image);
    let store = f.store();
    assert_eq!(import_ids(&f, &store, &[id(1), id(2)]).imported, 2);
    assert_eq!(asked(&store, 1), ["keep"]);
    assert_eq!(asked(&store, 2), ["keep"]);
}

/// A folder on a drive that does not answer, next to healthy ones under the same home folder.
#[test]
fn a_silent_folder_leaves_its_conversation_for_later_and_the_others_whole() {
    let f = Fixture::new();
    let work = |name: &str| {
        let dir = f.work.path().join(name);
        fs::create_dir_all(&dir).expect("dir");
        dir.to_string_lossy().into_owned()
    };
    let (dead, healthy) = (work("mnt/server"), work("app"));
    for n in 1..=6 {
        let cwd = if n % 2 == 1 { &dead } else { &healthy };
        let mut lines = vec![f.meta(&id(n), json!({"cwd": cwd}))];
        lines.extend(Fixture::turn("t1", "question", "answer"));
        f.write(&id(n), false, &lines);
    }
    let ids: Vec<String> = (1..=6).map(id).collect();
    let store = f.store();
    let asked = RefCell::new(Vec::new());
    let silent = |path: &Path| {
        asked.borrow_mut().push(path.to_owned());
        (path != Path::new(&dead)).then(|| path.is_dir())
    };
    let mut away = host(&f, &codex_engine);
    away.folder = &silent;
    let list = catalog(&away, &store, &mut Projects::default(), None, None);
    assert_eq!(list.threads.len(), 6);
    asked.borrow_mut().clear();
    let mut projects = Projects::default();
    let report = import(&away, &store, &mut projects, &ids, &|_| {}).expect("import");
    assert_eq!(report.imported, 3, "{report:?}");
    assert_eq!(
        reasons(&report),
        [1, 3, 5]
            .map(|n| (id(n), Why::FolderNotResponding))
            .to_vec()
    );
    let times = |dir: &str| asked.borrow().iter().filter(|p| **p == *dir).count();
    assert_eq!((times(&dead), times(&healthy)), (1, 1), "each asked once");
    let card = |n: u32| (store.card(&codex_thread_id(&id(n)).expect("id"))).expect("card");
    for n in [2, 4, 6] {
        assert_eq!(card(n).resolved_cwd(), healthy);
        assert!(card(n).project_id.is_some());
    }
    // The drive is back: the same import brings the rest, in its own folder and project.
    let report = import(
        &host(&f, &codex_engine),
        &store,
        &mut projects,
        &ids,
        &|_| {},
    );
    let report = report.expect("import");
    assert_eq!((report.imported, report.already_present), (3, 3));
    assert_eq!(card(1).resolved_cwd(), dead);
    assert!(card(1).project_id.is_some() && card(1).project_id != card(2).project_id);
}

/// The drive answers for the folder and is gone when its project is looked up.
#[test]
fn a_drive_that_drops_out_in_a_batch_files_nothing_without_its_project() {
    struct Gone;
    impl Goat1Projects for Gone {
        fn find(&mut self, _: &str, _: &str) -> ProjectChoice {
            ProjectChoice::Missing
        }
        fn create(&mut self, _: &ProjectId, _: &str, _: &str) -> ProjectChoice {
            ProjectChoice::Missing
        }
    }
    let f = Fixture::new();
    f.simple(1, false);
    let store = f.store();
    let asked = std::cell::Cell::new(0);
    let drops = |_: &Path| {
        asked.set(asked.get() + 1);
        (asked.get() == 1).then_some(true)
    };
    let mut away = host(&f, &codex_engine);
    away.folder = &drops;
    let report = import(&away, &store, &mut Gone, &[id(1)], &|_| {}).expect("import");
    assert_eq!(reasons(&report), [(id(1), Why::FolderNotResponding)]);
    assert_eq!(import_ids(&f, &store, &[id(1)]).imported, 1);
}

#[test]
fn only_a_folder_that_is_not_there_counts_as_missing() {
    let failed = |kind: std::io::ErrorKind| folders::told(Err(kind.into()));
    assert_eq!(failed(std::io::ErrorKind::NotFound), Some(false));
    assert_eq!(failed(std::io::ErrorKind::NotADirectory), Some(false));
    assert_eq!(failed(std::io::ErrorKind::StaleNetworkFileHandle), None);
    assert_eq!(failed(std::io::ErrorKind::TimedOut), None);
}

#[test]
fn folders_are_not_asked_after_the_waiting_took_too_long() {
    let asked = std::cell::Cell::new(0);
    let probe = |_: &Path| {
        asked.set(asked.get() + 1);
        None
    };
    let folders = Folders::new(&probe, Some(Duration::ZERO));
    assert_eq!(folders.look(Path::new("/a")), Folder::Silent);
    assert_eq!(asked.get(), 0);
    let folders = Folders::new(&probe, None);
    for _ in 0..3 {
        assert_eq!(folders.look(Path::new("/a")), Folder::Silent);
    }
    assert_eq!(asked.get(), 1);
}

#[test]
fn a_file_with_only_raw_messages_loses_just_the_turns_taken_back() {
    let f = Fixture::new();
    let raw = |role: &str, kind: &str, text: &str| {
        let content = json!([{"type": kind, "text": text}]);
        line(
            T0,
            "response_item",
            json!({"type": "message", "role": role, "content": content}),
        )
    };
    let mut lines = vec![f.meta(&id(1), json!({}))];
    for (turn, ask) in [("t1", "keep"), ("t2", "gone")] {
        lines.push(event(T0, json!({"type": "task_started", "turn_id": turn})));
        lines.push(raw("user", "input_text", ask));
        lines.push(raw("assistant", "output_text", "answer"));
        lines.push(event(T1, json!({"type": "task_complete", "turn_id": turn})));
    }
    lines.push(event(
        T2,
        json!({"type": "thread_rolled_back", "num_turns": 1}),
    ));
    f.write(&id(1), true, &lines);
    let store = f.store();
    assert_eq!(import_ids(&f, &store, &[id(1)]).imported, 1);
    let text = |e: LogEvent| match e {
        LogEvent::InputAccepted(input) => Some(input.text.clone()),
        _ => None,
    };
    let asked: Vec<_> = events(&store, 1).into_iter().filter_map(text).collect();
    assert_eq!(asked, ["keep"]);
}

#[test]
fn a_turn_id_named_twice_makes_two_runs() {
    let f = Fixture::new();
    let mut lines = vec![f.meta(&id(1), json!({}))];
    lines.extend(Fixture::turn("t1", "first", "answer"));
    lines.extend(Fixture::turn("t1", "second", "answer"));
    f.write(&id(1), false, &lines);
    let store = f.store();
    let report = import_ids(&f, &store, &[id(1)]);
    assert_eq!((report.imported, report.runs_imported), (1, 2));
    let run = |e: LogEvent| match e {
        LogEvent::RunFinished(run) => Some(run.run_id.to_string()),
        _ => None,
    };
    let runs: Vec<_> = events(&store, 1).into_iter().filter_map(run).collect();
    assert_eq!(runs, ["codex-t1", "codex-turn-2"]);
}

#[test]
fn turns_the_person_took_back_in_codex_stay_out() {
    let f = Fixture::new();
    let back = |turns: u32| {
        event(
            T2,
            json!({"type": "thread_rolled_back", "num_turns": turns}),
        )
    };
    let mut lines = vec![f.meta(&id(1), json!({}))];
    for (turn, then) in [("t1", 0), ("t2", 0), ("t3", 2), ("t4", 0), ("t5", 1)] {
        lines.extend(Fixture::turn(turn, &format!("ask {turn}"), "answer"));
        if then > 0 {
            lines.push(back(then));
        }
    }
    f.write(&id(1), true, &lines);
    // More than there are.
    let mut all = vec![f.meta(&id(2), json!({}))];
    all.extend(Fixture::turn("t1", "ask", "answer"));
    all.push(back(9));
    f.write(&id(2), true, &all);
    let store = f.store();
    assert_eq!(import_ids(&f, &store, &[id(1), id(2)]).imported, 2);
    let asked = |n: u32| -> Vec<String> {
        let text = |e: LogEvent| match e {
            LogEvent::InputAccepted(input) => Some(input.text.clone()),
            _ => None,
        };
        events(&store, n).into_iter().filter_map(text).collect()
    };
    assert_eq!(asked(1), ["ask t1", "ask t4"]);
    assert!(asked(2).is_empty());
    let thread = codex_thread_id(&id(1)).expect("id");
    let carried = (store.fold(&thread).expect("fold").branch_state)
        .and_then(|branch| branch.pending_carryover)
        .map(|carry| carry.target_head_run_id.to_string());
    assert_eq!(carried.as_deref(), Some("codex-t4"));
}

#[test]
fn a_second_import_leaves_the_first_alone_and_a_restart_keeps_it() {
    let f = Fixture::new();
    f.simple(1, false);
    let store = f.store();
    assert_eq!(import_ids(&f, &store, &[id(1)]).imported, 1);
    let first = events(&store, 1);
    let again = import_ids(&f, &store, &[id(1), id(1).to_uppercase()]);
    assert_eq!((again.imported, again.already_present), (0, 1));
    drop(store);
    let store = f.store();
    assert_eq!(events(&store, 1), first);
    let list = catalog(
        &host(&f, &codex_engine),
        &store,
        &mut Projects::default(),
        None,
        None,
    );
    assert_eq!((list.threads.len(), list.already_imported), (0, 1));
}

#[test]
fn a_conversation_that_cannot_be_kept_whole_is_named_and_not_written() {
    let f = Fixture::new();
    // An open last turn, written a moment ago and an hour ago.
    let open = |n: u32| {
        let mut lines = vec![f.meta(&id(n), json!({}))];
        lines.extend(Fixture::turn("t1", "done", "yes"));
        lines.extend(Fixture::turn("t2", "open", "half").into_iter().take(4));
        f.write(&id(n), false, &lines)
    };
    f.touch(&open(1), Duration::ZERO);
    open(2);
    f.write(&id(3), false, &["{}".into()]);
    f.simple(5, false);
    let store = f.store();
    let mut host = host(&f, &codex_engine);
    let deleted = codex_thread_id(&id(5)).expect("id");
    host.known.recently_deleted.insert(deleted);
    let ids: Vec<String> = (1..=5).map(id).collect();
    let report = import(&host, &store, &mut Projects::default(), &ids, &|_| {}).expect("import");
    assert_eq!(
        reasons(&report),
        [
            (id(1), Why::InUse),
            (id(3), Why::Unreadable),
            (id(4), Why::NotFound),
            (id(5), Why::RecentlyDeleted),
        ]
    );
    assert_eq!(report.imported, 1);
    let ends: Vec<RunOutcome> = events(&store, 2)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RunFinished(r) => Some(r.outcome),
            _ => None,
        })
        .collect();
    assert_eq!(ends, [RunOutcome::Completed, RunOutcome::Interrupted]);
}

#[test]
fn damaged_lines_and_injected_context_stay_out_of_an_older_session() {
    let f = Fixture::new();
    let raw = |role: &str, text: &str| {
        let content = json!([{"type": "input_text", "text": text}]);
        line(
            T0,
            "response_item",
            json!({"type": "message", "role": role, "content": content}),
        )
    };
    let lines = [
        f.meta(&id(1), json!({"source": "cli", "originator": "codex-tui"})),
        raw("user", "<environment_context>secret</environment_context>"),
        event(T0, json!({"type": "user_message", "message": "first"})),
        "{broken".into(),
        event(
            T1,
            json!({"type": "exec_command_end", "command": ["bash", "-lc", "ls"],
            "aggregated_output": "file", "exit_code": 0}),
        ),
        event(T1, json!({"type": "agent_message", "message": "one"})),
        event(T2, json!({"type": "user_message", "message": "second"})),
        event(T2, json!({"type": "agent_message", "message": "two"})),
    ];
    f.write(&id(1), false, &lines);
    // Only raw messages.
    f.write(
        &id(2),
        false,
        &[
            f.meta(&id(2), json!({})),
            raw("user", "# AGENTS.md instructions for /work"),
            raw("user", "only raw"),
            raw("assistant", "fine"),
        ],
    );
    let store = f.store();
    let report = import_ids(&f, &store, &[id(1), id(2)]);
    assert_eq!(
        (report.imported, report.runs_imported),
        (2, 3),
        "{report:?}"
    );
    assert_eq!(report.items_skipped, 1);
    let inputs = |n: u32| -> Vec<String> {
        let input = |e: LogEvent| match e {
            LogEvent::InputAccepted(i) => Some(i.text),
            _ => None,
        };
        events(&store, n).into_iter().filter_map(input).collect()
    };
    assert_eq!(inputs(1), ["first", "second"]);
    assert_eq!(inputs(2), ["only raw"]);
    assert!(
        events(&store, 1)
            .iter()
            .any(|e| matches!(e, LogEvent::ItemCompleted(i)
        if matches!(&i.item.body, TurnItemBody::CommandExecution { input, .. } if input == "ls")))
    );
}

#[test]
fn the_desktop_apps_projects_and_names_are_used() {
    let f = Fixture::new();
    for n in 1..=3 {
        f.simple(n, false);
    }
    let other = tempfile::tempdir().expect("dir");
    let root = other.path().to_string_lossy().into_owned();
    let state = json!({
        "projectless-thread-ids": [id(1)],
        "local-projects": {"p1": {"id": "p1", "name": "Named", "rootPaths": [root]}},
        "thread-project-assignments": {
            (id(2)): {"projectKind": "local", "projectId": "p1"},
            (id(3)): {"projectKind": "remote", "projectId": "p1"},
        },
    });
    fs::write(
        f.codex.path().join(".codex-global-state.json"),
        state.to_string(),
    )
    .expect("state");
    let names = [("old", 1), ("Renamed", 1)]
        .map(|(name, n)| json!({"id": id(n), "thread_name": name, "updated_at": T0}).to_string());
    fs::write(f.codex.path().join("session_index.jsonl"), names.join("\n")).expect("names");
    let list = catalog(
        &host(&f, &codex_engine),
        &f.store(),
        &mut Projects::default(),
        None,
        None,
    );
    let row = |n: u32| list.threads.iter().find(|t| t.id == id(n)).expect("row");
    assert_eq!(
        (row(1).project_key.clone(), row(1).title.as_str()),
        (None, "Renamed")
    );
    assert_eq!(row(2).project_key, Some(root.clone()));
    assert_eq!(row(3).project_key, Some(f.cwd()));
    assert!(
        list.projects
            .iter()
            .any(|p| p.key == root && p.title == "Named")
    );
}

#[test]
fn without_a_codex_provider_the_history_moves_to_the_hosts_own() {
    let f = Fixture::new();
    f.simple(1, false);
    // A conversation without a turn has nothing to carry.
    f.write(&id(2), true, &[f.meta(&id(2), json!({}))]);
    let store = f.store();
    let ids = [id(1), id(2)];
    let report = import(
        &host(&f, &no_codex),
        &store,
        &mut Projects::default(),
        &ids,
        &|_| {},
    )
    .expect("import");
    assert_eq!(report.imported, 2, "{report:?}");
    let thread = codex_thread_id(&id(1)).expect("id");
    let card = store.card(&thread).expect("card");
    assert_eq!(card.engine_ref, None);
    assert_eq!(card.engine.provider_instance_id.as_str(), "claudeAgent");
    let carried = |n: u32| {
        let is = |e: &LogEvent| matches!(e, LogEvent::BranchSwitched(_));
        events(&store, n).iter().any(is)
    };
    assert_eq!((carried(1), carried(2)), (true, false));
}

#[test]
fn six_hundred_conversations_come_over_in_batches_and_the_home_stays_as_it_was() {
    let f = Fixture::new();
    for n in 1..=600 {
        f.simple(n, n % 5 == 0);
    }
    // The same conversation active and archived: the active file counts.
    f.simple(1, true);
    let before = f.snapshot();
    let store = f.store();
    let mut projects = Projects::default();
    let host = host(&f, &codex_engine);
    let list = catalog(&host, &store, &mut projects, None, None);
    assert_eq!((list.threads.len(), list.next.is_none()), (600, true));
    let ids: Vec<String> = list.threads.iter().map(|t| t.id.clone()).collect();
    let (mut imported, mut made) = (0, 0);
    for batch in ids.chunks(50) {
        let report = import(&host, &store, &mut projects, batch, &|_| {}).expect("import");
        assert!(
            report.problems.is_empty() && report.not_reached.is_empty(),
            "{report:?}"
        );
        imported += report.imported;
        made += report.projects_created;
    }
    assert_eq!((imported, made), (600, 1));
    let first = store
        .card(&codex_thread_id(&id(1)).expect("id"))
        .expect("card");
    assert!(first.archived_at.is_none());
    assert_eq!(before, f.snapshot(), "the import changed the Codex home");
}

#[cfg(unix)]
#[test]
fn links_in_the_codex_home_are_not_followed() {
    let (f, outside) = (Fixture::new(), Fixture::new());
    let target = outside.simple(1, false);
    let dir = f.codex.path().join("sessions/2026/01/02");
    fs::create_dir_all(&dir).expect("dir");
    let name = target.file_name().expect("name");
    std::os::unix::fs::symlink(&target, dir.join(name)).expect("link");
    assert!(home::session_files(f.codex.path()).is_empty());
}
