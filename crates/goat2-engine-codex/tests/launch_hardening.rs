//! Launch settings, project trust, damaged local databases and MCP progress, driven through the
//! factory against a small shell script that stands in for the codex CLI and records what it got.
#![cfg(unix)]

#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, InputId, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId, TurnItem,
    TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, LaunchSpec, McpEndpoint,
    ProviderTarget, SessionSpec, TurnSettings, TurnStartResult,
};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};

/// Answers every request. `--version` prints the fake version. A `damaged` file in the folder makes a
/// start print it as stderr and exit 1 while the named database is still in place (always, with
/// `always-damaged`). `notes` is written after the turn/start answer. Every start makes the files that
/// `logs` lists, readable by everyone, and every turn the one `turn-log` names.
const FAKE: &str = r#"#!/bin/sh
DIR='@DIR@'
if [ "$1" = "--version" ]; then
  echo version >> "$DIR/versions"
  echo "codex-cli @VERSION@"
  exit 0
fi
echo start >> "$DIR/starts"
{ for a in "$@"; do printf '%s\n' "$a"; done; echo '--end--'; } >> "$DIR/argv"
if [ -f "$DIR/damaged" ]; then
  db=$(cat "$DIR/damaged-db")
  if [ -e "$db" ] || [ -f "$DIR/always-damaged" ]; then
    cat "$DIR/damaged" >&2
    [ -f "$DIR/damage-is-a-warning" ] || exit 1
  fi
fi
if [ -f "$DIR/logs" ]; then
  while IFS= read -r log; do echo entry > "$log"; chmod 644 "$log"; done < "$DIR/logs"
fi
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$DIR/stdin"
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  [ -n "$id" ] || continue
  case "$line" in
    *'"method":"initialize"'*) r='{"userAgent":"codex/@VERSION@"}' ;;
    *'"method":"config/read"'*) r='{"config":{}}' ;;
    *'"method":"thread/start"'*) r='{"thread":{"id":"codex-thr-1","status":{"type":"idle"}}}' ;;
    *'"method":"turn/start"'*) r='{"turn":{"id":"turn-1","status":"inProgress"}}' ;;
    *'"method":"skills/list"'*)
      [ -f "$DIR/skills" ] || { printf '{"id":%s,"error":{"code":-32603,"message":"no skills"}}\n' "$id"; continue; }
      r=$(cat "$DIR/skills") ;;
    *) r='{}' ;;
  esac
  printf '{"id":%s,"result":%s}\n' "$id" "$r"
  case "$line" in
    *'"method":"turn/start"'*)
      [ -f "$DIR/turn-log" ] && { log=$(cat "$DIR/turn-log"); echo entry > "$log"; chmod 644 "$log"; }
      [ -f "$DIR/notes" ] && cat "$DIR/notes" ;;
  esac
done
"#;

/// A scratch folder of one test, removed with it.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("goat2-launch-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Fake {
    dir: Scratch,
}

impl Fake {
    fn new(version: &str) -> Self {
        let dir = Scratch::new();
        std::fs::create_dir(dir.0.join("home")).unwrap();
        std::fs::create_dir(dir.0.join("work")).unwrap();
        let script = FAKE
            .replace("@DIR@", &dir.0.to_string_lossy())
            .replace("@VERSION@", version);
        test_script::write_script(&dir.0.join("codex"), &script);
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.0.join(name)
    }

    fn home(&self) -> PathBuf {
        self.path("home")
    }

    fn lines(&self, name: &str) -> Vec<String> {
        std::fs::read_to_string(self.path(name))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The arguments of each app-server start.
    fn argv(&self) -> Vec<Vec<String>> {
        self.lines("argv")
            .split(|word| word == "--end--")
            .filter(|words| !words.is_empty())
            .map(<[String]>::to_vec)
            .collect()
    }

    fn request(&self, method: &str) -> Value {
        self.lines("stdin")
            .iter()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|frame| frame["method"] == method)
            .unwrap_or_else(|| panic!("no {method} request"))
    }

    fn factory(&self) -> CodexEngineFactory {
        CodexEngineFactory::new(CodexEngineOptions {
            program: self.path("codex"),
            env_set: vec![("CODEX_HOME".into(), self.home().into_os_string())],
            kill_grace: Duration::from_millis(500),
            // Longer than progress waits (250 ms), shorter than the tests' event deadline.
            goal_continuation_grace: Duration::from_secs(1),
            ..CodexEngineOptions::default()
        })
    }

    fn spec(&self, args: &[&str]) -> SessionSpec {
        SessionSpec {
            instance: Some(ProviderTarget {
                instance_id: ProviderInstanceId::new("codex"),
                launch: Some(LaunchSpec {
                    binary: Some(self.path("codex")),
                    args: args.iter().map(|a| (*a).to_owned()).collect(),
                    env: Default::default(),
                }),
                home: None,
                shared_home: None,
                server_url: None,
                server_password: None,
            }),
            ..SessionSpec::new(
                ThreadId::new("goat-thread-1"),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: ProviderInstanceId::new("codex"),
                    model_selection: selection(),
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: self.path("work").to_string_lossy().into_owned(),
                },
                McpEndpoint {
                    url: "http://127.0.0.1:3873/mcp".into(),
                    bearer_token: "test-token-0123456789abcdef".into(),
                },
            )
        }
    }

    async fn start(&self, args: &[&str]) -> Result<EngineHandle, EngineError> {
        self.factory().start(self.spec(args)).await
    }

    /// Makes starts fail on `db` with Codex 0.180.0's words, while the file is in place.
    fn damage(&self, db: &Path) {
        std::fs::write(db, b"garbage!garbage!").unwrap();
        std::fs::write(self.path("damaged-db"), db.to_string_lossy().as_bytes()).unwrap();
        let home = db.parent().unwrap().display();
        std::fs::write(
            self.path("damaged"),
            format!(
                "Codex local database at {db} appears damaged. Moving it into a backup folder so the app server can rebuild it from saved data.\nError: failed to initialize sqlite state runtime under {home}: failed to move damaged sqlite state database files into a backup folder: File exists (os error 17): failed to initialize state runtime at {home}: failed to open state DB at {db}: error returned from database: (code: 26) file is not a database\n",
                db = db.display()
            ),
        )
        .unwrap();
    }

    /// Every file below `goat-db-backups` of the home, by name.
    fn backups(&self) -> Vec<String> {
        let mut names = Vec::new();
        let root = self.home().join("goat-db-backups");
        for run in std::fs::read_dir(root).into_iter().flatten().flatten() {
            for file in std::fs::read_dir(run.path()).unwrap().flatten() {
                names.push(file.file_name().to_string_lossy().into_owned());
            }
        }
        names.sort();
        names
    }
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: "gpt-6-luna".into(),
        options: None,
    }
}

fn has_pair(args: &[String], a: &str, b: &str) -> bool {
    args.windows(2).any(|w| w[0] == a && w[1] == b)
}

const FLAGS: [&str; 6] = [
    "--model-provider",
    "gateway",
    "--model-catalog-file=models.json",
    "--auth-credentials-store",
    "keyring",
    "--strict-config",
];

/// Codex 0.180.0 exits on the dedicated flags, so it gets the same settings as `-c`. A relative
/// catalog path keeps the flag's meaning: relative to the launch folder.
#[tokio::test]
async fn an_older_codex_gets_the_launch_settings_as_config() {
    let fake = Fake::new("0.180.0");
    let handle = fake.start(&FLAGS).await.expect("start");
    let args = fake.argv().remove(0);
    let catalog = fake.path("work").join("models.json");
    assert!(
        has_pair(&args, "-c", "model_provider=\"gateway\""),
        "{args:?}"
    );
    assert!(
        has_pair(
            &args,
            "-c",
            &format!("model_catalog_json=\"{}\"", catalog.display())
        ),
        "{args:?}"
    );
    assert!(
        has_pair(&args, "-c", "cli_auth_credentials_store=\"keyring\""),
        "{args:?}"
    );
    assert!(args.iter().any(|a| a == "--strict-config"), "{args:?}");
    for flag in [
        "--model-provider",
        "--model-catalog-file",
        "--auth-credentials-store",
    ] {
        assert!(
            !args.iter().any(|a| a.starts_with(flag)),
            "{flag}: {args:?}"
        );
    }
    handle.session.shutdown().await;
}

/// Codex 0.181.0 has the flags (each at most once). A person's own `-c` stays as it is.
#[tokio::test]
async fn codex_0_181_gets_the_dedicated_flags_once() {
    let fake = Fake::new("0.181.0");
    let mut flags = vec!["-c", "model_provider=\"own\"", "--model-provider", "first"];
    flags.extend(FLAGS);
    let handle = fake.start(&flags).await.expect("start");
    let args = fake.argv().remove(0);
    let catalog = fake.path("work").join("models.json");
    assert!(has_pair(&args, "--model-provider", "gateway"), "{args:?}");
    assert_eq!(
        args.iter().filter(|a| *a == "--model-provider").count(),
        1,
        "{args:?}"
    );
    assert!(
        has_pair(&args, "--model-catalog-file", &catalog.to_string_lossy()),
        "{args:?}"
    );
    assert!(
        has_pair(&args, "--auth-credentials-store", "keyring"),
        "{args:?}"
    );
    assert!(has_pair(&args, "-c", "model_provider=\"own\""), "{args:?}");
    assert!(!args.iter().any(|a| a == "model_provider=\"gateway\""));
    handle.session.shutdown().await;
}

/// Without the settings nothing changes: no version check, no extra argument.
#[tokio::test]
async fn a_start_without_the_settings_checks_no_version() {
    let fake = Fake::new("0.181.0");
    let handle = fake.start(&[]).await.expect("start");
    assert!(fake.lines("versions").is_empty());
    assert_eq!(
        fake.argv().remove(0),
        ["app-server", "-c", "thread_unload_delay_secs=0"]
    );
    handle.session.shutdown().await;
}

/// A normal thread leaves Codex's own trust rule alone: 0.181 would refuse a writable start in
/// every new folder.
#[tokio::test]
async fn a_normal_thread_does_not_opt_out_of_project_trust() {
    let fake = Fake::new("0.181.0");
    let handle = fake.start(&[]).await.expect("start");
    let params = fake.request("thread/start")["params"].clone();
    assert!(
        params.get("disableImplicitProjectTrust").is_none(),
        "{params}"
    );
    assert!(params.get("sandbox").is_none(), "{params}");
    handle.session.shutdown().await;
}

/// A strict MCP session never makes Codex trust the folder, and stays startable when the person's
/// own config has a writable sandbox.
#[tokio::test]
async fn a_strict_mcp_thread_never_trusts_the_project() {
    let fake = Fake::new("0.181.0");
    let handle = fake
        .factory()
        .start_strict_mcp_session(fake.spec(&[]), vec!["memory_read".into()])
        .await
        .expect("start");
    let params = fake.request("thread/start")["params"].clone();
    assert_eq!(params["disableImplicitProjectTrust"], true, "{params}");
    assert_eq!(params["sandbox"], "read-only", "{params}");
    handle.session.shutdown().await;
}

/// Codex could not repair its damaged database and exited: GOAT moves the files to a backup and
/// starts the same Codex once more.
#[tokio::test]
async fn a_damaged_database_is_backed_up_and_codex_starts_again() {
    let fake = Fake::new("0.180.0");
    let db = fake.home().join("state_5.sqlite");
    std::fs::write(fake.home().join("state_5.sqlite-wal"), b"wal").unwrap();
    std::fs::write(fake.home().join("state_5.sqlite-shm"), b"shm").unwrap();
    fake.damage(&db);
    let handle = fake.start(&[]).await.expect("starts after the repair");
    assert_eq!(fake.lines("starts").len(), 2);
    assert_eq!(
        fake.backups(),
        ["state_5.sqlite", "state_5.sqlite-shm", "state_5.sqlite-wal"]
    );
    assert!(!db.exists());
    handle.session.shutdown().await;
}

/// Still damaged after the repair: two starts, one backup, then the error.
#[tokio::test]
async fn a_repair_that_does_not_help_never_loops() {
    let fake = Fake::new("0.180.0");
    fake.damage(&fake.home().join("state_5.sqlite"));
    std::fs::write(fake.path("always-damaged"), b"").unwrap();
    let error = fake.start(&[]).await.map(|_| ()).unwrap_err().to_string();
    assert_eq!(fake.lines("starts").len(), 2, "{error}");
    assert_eq!(fake.backups(), ["state_5.sqlite"]);
    // The next start finds nothing to move and does not try twice.
    let _ = fake.start(&[]).await.map(|_| ()).unwrap_err();
    assert_eq!(fake.lines("starts").len(), 3);
}

/// Codex makes its log files readable by everyone. The ones a start makes are for the owner only as soon
/// as the session is there; files that were there before, and files that are no logs, keep their mode.
#[tokio::test]
async fn new_codex_log_files_are_for_the_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let fake = Fake::new("0.180.0");
    let databases = fake.path("databases");
    std::fs::create_dir(&databases).unwrap();
    std::fs::create_dir(fake.home().join("log")).unwrap();
    let config = format!("sqlite_home = \"{}\"\n", databases.display());
    std::fs::write(fake.home().join("config.toml"), config).unwrap();
    let earlier = databases.join("logs_1.sqlite");
    let target = fake.path("target.log");
    for path in [&earlier, &target] {
        std::fs::write(path, b"earlier").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    std::os::unix::fs::symlink(&target, fake.home().join("log/linked.log")).unwrap();
    // File times come from a coarser clock than the start's.
    // discipline-allow: test-fixed-sleep the earlier files only need a different time, nothing races it
    tokio::time::sleep(Duration::from_millis(300)).await;

    let logs = [
        databases.join("logs_2.sqlite"),
        databases.join("logs_2.sqlite-wal"),
        databases.join("logs_2.sqlite-shm"),
        fake.home().join("logs_2.sqlite"),
        fake.home().join("log/codex-login.log"),
    ];
    let other = databases.join("state_5.sqlite");
    let list: Vec<_> = logs.iter().chain([&other]).collect();
    let list: String = list.iter().map(|p| format!("{}\n", p.display())).collect();
    std::fs::write(fake.path("logs"), list).unwrap();

    let handle = fake.start(&[]).await.expect("starts");
    for log in &logs {
        assert_eq!(mode(log), 0o600, "{}", log.display());
    }
    for kept in [&earlier, &target, &other] {
        assert_eq!(mode(kept), 0o644, "{}", kept.display());
    }
    handle.session.shutdown().await;
}

/// A log file that Codex makes while a session runs is closed with the turn, long before the stop.
#[tokio::test]
async fn a_log_file_made_during_a_turn_is_for_the_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let fake = Fake::new("0.180.0");
    let log = fake.home().join("logs_3.sqlite");
    std::fs::write(fake.path("turn-log"), log.display().to_string()).unwrap();
    let turn = |status: &str| json!({"turn": {"id": "turn-1", "status": status}});
    let notes = [
        note("turn/started", turn("inProgress")),
        note("turn/completed", turn("completed")),
    ];
    std::fs::write(fake.path("notes"), notes.join("\n") + "\n").unwrap();
    let handle = fake.start(&[]).await.expect("starts");
    start_a_turn(&handle).await;
    let mode = || {
        std::fs::metadata(&log)
            .map(|m| m.permissions().mode() & 0o777)
            .ok()
    };
    for _ in 0..200 {
        if mode() == Some(0o600) {
            break;
        }
        // discipline-allow: test-fixed-sleep one step of a bounded wait for the mode to change
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(mode(), Some(0o600));
    handle.session.shutdown().await;
}

/// The app-server that reads a bot's skill limits comes first, so it repairs too, but only when
/// Codex ended before it answered: a later failure says nothing about the database.
#[tokio::test]
async fn reading_a_bots_skill_limits_repairs_only_a_codex_that_did_not_start() {
    let narrowed = |fake: &Fake| {
        let mut spec = fake.spec(&[]);
        spec.skills.skill_scope = goat2_engine_api::SkillScope::Only(Default::default());
        spec
    };
    let fake = Fake::new("0.180.0");
    fake.damage(&fake.home().join("state_5.sqlite"));
    std::fs::write(fake.path("skills"), r#"{"data":[]}"#).unwrap();
    let handle = (fake.factory().start(narrowed(&fake)).await).expect("start");
    assert_eq!(fake.backups(), ["state_5.sqlite"]);
    // Damaged, repaired, then the session's own app-server.
    assert_eq!(fake.lines("starts").len(), 3);
    handle.session.shutdown().await;

    let fake = Fake::new("0.180.0");
    fake.damage(&fake.home().join("state_5.sqlite"));
    std::fs::write(fake.path("damage-is-a-warning"), "").unwrap();
    assert!(fake.factory().start(narrowed(&fake)).await.is_err());
    assert!(fake.backups().is_empty());
    assert_eq!(fake.lines("starts").len(), 1);
}

/// Only a database of this launch's own home is ever moved.
#[tokio::test]
async fn a_damaged_file_outside_the_codex_home_is_left_alone() {
    let fake = Fake::new("0.180.0");
    let db = fake.path("work").join("state_5.sqlite");
    fake.damage(&db);
    assert!(fake.start(&[]).await.is_err());
    assert_eq!(fake.lines("starts").len(), 1);
    assert!(db.exists());
}

/// Another process has the database open (SQLite's shared lock): it is left alone.
#[tokio::test]
async fn a_database_another_process_has_open_is_left_alone() {
    let fake = Fake::new("0.180.0");
    let db = fake.home().join("state_5.sqlite");
    fake.damage(&db);
    let ready = fake.path("ready");
    // Holds the lock as SQLite does and says so; ends when its stdin closes.
    let mut holder = std::process::Command::new("python3")
        .arg("-c")
        .arg(
            "import fcntl,sys\nf=open(sys.argv[1],'r+b')\nfcntl.lockf(f,fcntl.LOCK_SH|fcntl.LOCK_NB,510,0x40000002)\nopen(sys.argv[2],'w').close()\nsys.stdin.read()",
        )
        .arg(&db)
        .arg(&ready)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("python3");
    let since = std::time::Instant::now();
    while !ready.exists() {
        assert!(since.elapsed() < Duration::from_secs(10), "no lock holder");
        // discipline-allow: test-fixed-sleep poll tick of a bounded (10 s) wait for the lock holder
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let refused = fake.start(&[]).await.is_err();
    drop(holder.stdin.take());
    holder.wait().unwrap();
    assert!(refused);
    assert!(db.exists());
    assert_eq!(fake.lines("starts").len(), 1);
    // A refusal is not the one repair: with the other process gone the next start repairs.
    let handle = fake.start(&[]).await.expect("repairs once it is free");
    assert_eq!(fake.backups(), ["state_5.sqlite"]);
    handle.session.shutdown().await;
}

fn note(method: &str, params: Value) -> String {
    let mut params = params;
    params["threadId"] = json!("codex-thr-1");
    params["turnId"] = json!("turn-1");
    json!({"method": method, "params": params}).to_string()
}

fn mcp_item(server: &str, id: &str, status: &str) -> Value {
    json!({"item": {"type": "mcpToolCall", "id": id, "server": server, "tool": "build", "arguments": {}, "status": status}})
}

async fn start_a_turn(handle: &EngineHandle) {
    let started = handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: InputId::new("i-1"),
                text: "build it".into(),
                attachments: Vec::new(),
            }],
            &TurnSettings::new(selection(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
}

/// The running rows of one turn whose notifications are `notes`, in order.
async fn running_rows(notes: &[String]) -> Vec<TurnItem> {
    let fake = Fake::new("0.180.0");
    std::fs::write(fake.path("notes"), notes.join("\n") + "\n").unwrap();
    let mut handle = fake.start(&[]).await.expect("start");
    start_a_turn(&handle).await;
    let mut rows = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("an event in time")
            .expect("events open");
        match event {
            EngineEvent::ItemStarted { item, .. } => rows.push(*item),
            EngineEvent::TurnFinished { .. } => break,
            _ => {}
        }
    }
    handle.session.shutdown().await;
    rows
}

fn summary(item: &TurnItem) -> Option<&str> {
    match &item.body {
        TurnItemBody::DynamicTool { tool_summary, .. } => tool_summary.as_deref(),
        other => panic!("{other:?}"),
    }
}

/// `item/mcpToolCall/progress` refreshes the running row in place, secrets replaced before the cut.
#[tokio::test]
async fn mcp_progress_updates_the_running_row() {
    let long = format!("{} test-token-0123456789abcdef", "x".repeat(185));
    let rows = running_rows(&[
        note("item/started", mcp_item("ci", "call-1", "inProgress")),
        note(
            "item/mcpToolCall/progress",
            json!({"itemId": "call-1", "message": long}),
        ),
        note(
            "item/mcpToolCall/progress",
            json!({"itemId": "other", "message": "not a known item"}),
        ),
        note("item/completed", mcp_item("ci", "call-1", "completed")),
        note(
            "item/mcpToolCall/progress",
            json!({"itemId": "call-1", "message": "too late"}),
        ),
        note(
            "turn/completed",
            json!({"turn": {"id": "turn-1", "status": "completed"}}),
        ),
    ])
    .await;
    assert_eq!(rows.len(), 2, "{rows:#?}");
    assert_eq!(rows[0].id, rows[1].id);
    assert_eq!(rows[0].ordinal, rows[1].ordinal);
    assert_eq!(rows[1].status, TurnItemStatus::Running);
    assert_eq!(summary(&rows[0]), None);
    let shown = summary(&rows[1]).expect("progress text");
    assert!(shown.starts_with("xxx"), "{shown}");
    assert!(!shown.contains("test-tok"), "{shown}");
}

/// A turn that ended with a call still open: its waiting progress never shows it running again
/// while the run waits for the goal's next turn.
#[tokio::test]
async fn progress_ends_with_its_turn() {
    let say = |text: &str| {
        note(
            "item/mcpToolCall/progress",
            json!({"itemId": "call-1", "message": text}),
        )
    };
    let rows = running_rows(&[
        note(
            "thread/goal/updated",
            json!({"goal": {"status": "active", "objective": "x"}}),
        ),
        note("item/started", mcp_item("ci", "call-1", "inProgress")),
        say("step 1"),
        say("step 2"),
        note(
            "turn/completed",
            json!({"turn": {"id": "turn-1", "status": "completed"}}),
        ),
    ])
    .await;
    let shown: Vec<_> = rows.iter().map(summary).collect();
    assert_eq!(shown, [None, Some("step 1")]);
}

/// GOAT's own servers have their progress from the host.
#[tokio::test]
async fn goat_server_progress_is_left_to_the_host() {
    let rows = running_rows(&[
        note("item/started", mcp_item("goat", "call-1", "inProgress")),
        note(
            "item/mcpToolCall/progress",
            json!({"itemId": "call-1", "message": "step 1"}),
        ),
        note(
            "turn/completed",
            json!({"turn": {"id": "turn-1", "status": "completed"}}),
        ),
    ])
    .await;
    assert_eq!(rows.len(), 1, "{rows:#?}");
}

/// Live: the real CLI named by `GOAT2_LIVE_CODEX` in an empty home whose database is damaged and
/// whose own backup folder cannot be made. Codex exits, GOAT repairs, and the thread opens. No
/// prompt is sent. Run with `-- --ignored live_codex`.
#[tokio::test]
#[ignore = "needs a Codex CLI (GOAT2_LIVE_CODEX=<path>)"]
async fn live_codex_starts_after_goat_repairs_its_database() {
    let codex = PathBuf::from(std::env::var_os("GOAT2_LIVE_CODEX").expect("GOAT2_LIVE_CODEX"));
    let fake = Fake::new("unused");
    let db = fake.home().join("state_5.sqlite");
    std::fs::write(&db, [0xa5; 8192]).unwrap();
    std::fs::write(fake.home().join("db-backups"), b"in the way").unwrap();
    let mut spec = fake.spec(&["--auth-credentials-store", "file"]);
    let target = spec.instance.as_mut().unwrap();
    target.launch.as_mut().unwrap().binary = Some(codex);
    let handle = fake.factory().start(spec).await.expect("start");
    assert_eq!(fake.backups(), ["state_5.sqlite"]);
    let rebuilt = std::fs::read(&db).unwrap();
    assert!(rebuilt.starts_with(b"SQLite format 3"));
    handle.session.shutdown().await;
}

/// Live: the log database the real CLI makes in an empty home is the owner's only once the thread opened,
/// and after the stop. No prompt is sent.
#[tokio::test]
#[ignore = "needs a Codex CLI (GOAT2_LIVE_CODEX=<path>)"]
async fn live_codex_logs_are_for_the_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let codex = PathBuf::from(std::env::var_os("GOAT2_LIVE_CODEX").expect("GOAT2_LIVE_CODEX"));
    let fake = Fake::new("unused");
    let mut spec = fake.spec(&["--auth-credentials-store", "file"]);
    let target = spec.instance.as_mut().unwrap();
    target.launch.as_mut().unwrap().binary = Some(codex);
    let logs = || {
        let files = std::fs::read_dir(fake.home()).unwrap().flatten();
        let logs = files.filter(|f| f.file_name().to_string_lossy().starts_with("logs_"));
        logs.map(|f| {
            let mode = f.metadata().unwrap().permissions().mode() & 0o777;
            (f.file_name(), mode)
        })
        .collect::<Vec<_>>()
    };
    let handle = fake.factory().start(spec).await.expect("start");
    let open = logs();
    assert!(!open.is_empty(), "Codex made no log database");
    assert!(open.iter().all(|(_, mode)| *mode == 0o600), "{open:?}");
    handle.session.shutdown().await;
    let stopped = logs();
    assert!(
        stopped.iter().all(|(_, mode)| *mode == 0o600),
        "{stopped:?}"
    );
}
