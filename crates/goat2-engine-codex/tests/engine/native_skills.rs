//! The skills a session reports as Codex's own, and the copy a turn that names one runs.

use super::*;

use std::path::{Path, PathBuf};

use goat2_engine_api::{NativeSkill, NativeSkillSnapshot, ProviderTarget, SkillScope};
use goat2_engine_codex::WorkspaceTrust;
use goat2_engine_codex::transport::Direction;

/// A workspace, the person's Codex home and a folder GOAT hands Codex, each with its own skills.
struct Scene {
    dir: tempfile::TempDir,
    root: PathBuf,
}

impl Scene {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for folder in ["work", "home", "host"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        Self { dir, root }
    }

    /// Writes the skill `folder/name`; its SKILL.md.
    fn skill(&self, folder: &str, name: &str) -> PathBuf {
        let folder = self.root.join(folder).join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("SKILL.md");
        std::fs::write(&file, format!("---\nname: {name}\n---\n{name}\n")).unwrap();
        file
    }

    fn work(&self) -> String {
        self.root.join("work").to_string_lossy().into_owned()
    }

    fn spec(&self) -> SessionSpec {
        let mut spec = spec(RuntimeMode::ApprovalRequired, None);
        spec.engine.cwd = self.work();
        spec
    }

    /// A Codex whose first start is the session (`session`) and whose later ones answer
    /// `skills/list` with `listed`.
    fn codex(&self, session: &Transcript, listed: Value) -> CodexEngineOptions {
        self.codex_with_session_at(1, session, listed)
    }

    /// [Self::codex] whose start number `at` is the session.
    fn codex_with_session_at(
        &self,
        at: u32,
        session: &Transcript,
        listed: Value,
    ) -> CodexEngineOptions {
        let mut list = load("codex-0.167.0/basic.json");
        list.entries.truncate(3);
        list.entries.push(Entry::ExpectOutbound {
            label: None,
            frame: json!({
                "id": 90, "method": "skills/list",
                "params": {"cwds": [self.work()], "forceReload": true}
            }),
            wildcards: vec!["/params/cwds".into()],
        });
        list.entries.push(emit(json!({
            "id": 90,
            "result": {"data": [{"cwd": self.work(), "errors": [], "skills": listed}]}
        })));
        let program = self.dir.path().join("codex");
        test_script::write_script(
            &program,
            &format!(
                "#!/bin/sh\necho >> '{starts}'\nt='{list}'\n\
                 if [ $(wc -l < '{starts}') -eq {at} ]; then t='{session}'; fi\n\
                 GOAT2_FAKE_CODEX_TRANSCRIPT=\"$t\" exec '{fake}' \"$@\"\n",
                starts = self.dir.path().join("starts").display(),
                session = write_temp(session).display(),
                list = write_temp(&list).display(),
                fake = env!("CARGO_BIN_EXE_goat2-fake-codex"),
            ),
        );
        CodexEngineOptions {
            program,
            kill_grace: Duration::from_millis(500),
            client_version: "0.0.0".into(),
            workspace_trust: trusting(true),
            ..CodexEngineOptions::default()
        }
    }

    /// Starts `spec`, asks it for its skills and ends it.
    async fn snapshot(
        &self,
        spec: SessionSpec,
        listed: Value,
        trust: Option<WorkspaceTrust>,
    ) -> Vec<(String, PathBuf)> {
        let mut options = self.codex(&load("codex-0.167.0/basic.json"), listed);
        options.workspace_trust = trust;
        let handle = CodexEngineFactory::new(options).start(spec).await.unwrap();
        let snapshot = handle.session.native_skill_snapshot().await.unwrap();
        finish(handle).await;
        named(&snapshot.expect("Codex reports its own skills"))
    }
}

fn named(snapshot: &NativeSkillSnapshot) -> Vec<(String, PathBuf)> {
    let skills = snapshot.0.iter();
    skills.map(|s| (s.name.clone(), s.path.clone())).collect()
}

fn row(name: &str, path: &Path, scope: &str, enabled: bool) -> Value {
    json!({"name": name, "description": name, "path": path, "scope": scope, "enabled": enabled})
}

fn trusting(trusted: bool) -> Option<WorkspaceTrust> {
    Some(WorkspaceTrust::new(move |_| trusted))
}

/// The host hands Codex its own folders as extra roots, so the session's own Codex lists the host's
/// `review` too, and measured with Codex 0.180.0 a plain `$review` then runs neither copy.
#[tokio::test]
async fn a_name_shared_with_the_host_runs_the_copy_codex_lists_as_its_own() {
    let scene = Scene::new();
    let own = scene.skill("home/skills", "review");
    let host = scene.skill("host", "review");
    let mut session = load("codex-0.167.0/basic.json");
    let roots = scene.root.join("host");
    session.entries.splice(
        3..3,
        [
            expect(json!({
                "id": 70, "method": "skills/extraRoots/set", "params": {"extraRoots": [roots]}
            })),
            emit(json!({"id": 70, "result": {}})),
        ],
    );
    let input_sent = json!([
        {"type": "text", "text": "Use $review", "text_elements": []},
        {"type": "skill", "name": "review", "path": own},
    ]);
    for entry in &mut session.entries {
        if let Entry::ExpectOutbound { frame, .. } = entry
            && frame["method"] == "turn/start"
        {
            frame["params"]["input"] = input_sent.clone();
        }
    }
    let mut options = scene.codex(&session, json!([row("review", &own, "user", true)]));
    let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&sent);
    options.tap = Some(Arc::new(move |direction, frame| {
        if direction == Direction::Outbound && frame["method"] == "turn/start" {
            seen.lock().unwrap().push(frame["params"]["input"].clone());
        }
    }));
    let mut spec = scene.spec();
    spec.skills.skill_dirs = vec![roots];
    let mut handle = CodexEngineFactory::new(options).start(spec).await.unwrap();

    let snapshot = handle.session.native_skill_snapshot().await.unwrap();
    let skills = named(snapshot.as_ref().expect("Codex reports its own skills"));
    assert_eq!(skills, [("review".to_owned(), own)]);
    assert!(!skills.iter().any(|(_, path)| *path == host));

    let mut inputs = input("goat-input-1", "Use $review");
    inputs[0].authored_text = Some("Use $review".into());
    inputs[0].authored_range = Some(0.."Use $review".len());
    inputs[0].native_skills = snapshot;
    let settings = settings(RuntimeMode::ApprovalRequired);
    accepted(handle.session.start_turn(inputs, &settings).await);
    assert_eq!(*sent.lock().unwrap(), [input_sent]);
    until(&mut handle, is_finished).await;
    finish(handle).await;
}

#[tokio::test]
async fn the_first_enabled_skill_of_a_name_is_reported() {
    let scene = Scene::new();
    let repo = scene.skill("work/.agents/skills", "review");
    let user = scene.skill("home/skills", "review");
    let off = scene.skill("home/skills", "off");
    let goat = scene.skill("home/skills", "goat");
    let gone = scene.root.join("home/skills/gone/SKILL.md");
    let listed = json!([
        row("review", &user, "user", false),
        row("review", &repo, "repo", true),
        row("review", &user, "user", true),
        row("off", &off, "user", false),
        row("goat:reserved", &goat, "user", true),
        row("gone", &gone, "user", true),
    ]);
    assert_eq!(
        scene.snapshot(scene.spec(), listed, trusting(true)).await,
        [("review".to_owned(), repo)]
    );
}

/// Codex 0.180.0 lists a workspace's skills also where it is marked untrusted, so GOAT keeps them out.
#[tokio::test]
async fn an_untrusted_workspace_gives_the_session_none_of_its_skills() {
    for host_answers in [true, false] {
        let scene = Scene::new();
        let theirs = scene.skill("work/.agents/skills", "review");
        let own = scene.skill("home/skills", "review");
        let only_theirs = scene.skill("work/.codex/skills", "deploy");
        let listed = json!([
            row("deploy", &only_theirs, "repo", true),
            row("review", &theirs, "repo", true),
            row("review", &own, "user", true),
        ]);
        let work = scene.root.join("work");
        // Without the host's answer a workspace is not trusted either.
        let trust = host_answers.then(|| WorkspaceTrust::new(move |p| !p.starts_with(&work)));
        assert_eq!(
            scene.snapshot(scene.spec(), listed, trust).await,
            [("review".to_owned(), own)],
            "host answers: {host_answers}"
        );
    }
}

#[tokio::test]
async fn a_link_into_an_untrusted_workspace_is_not_the_persons_skill() {
    let scene = Scene::new();
    let theirs = scene.skill("theirs", "linked");
    let own = scene.skill("home/skills", "own");
    let link = scene.root.join("home/skills/linked");
    std::os::unix::fs::symlink(theirs.parent().unwrap(), &link).unwrap();
    let untrusted = scene.root.join("theirs");
    let trust = WorkspaceTrust::new(move |p| !p.starts_with(&untrusted));
    let listed = json!([
        row("linked", &link.join("SKILL.md"), "user", true),
        row("own", &own, "user", true),
    ]);
    assert_eq!(
        scene.snapshot(scene.spec(), listed, Some(trust)).await,
        [("own".to_owned(), own)]
    );
}

/// Without the host's answer the session's own project is not trusted, whichever folder of it the session
/// runs in and however Codex names what it found there.
#[tokio::test]
async fn a_link_into_the_project_needs_the_hosts_answer() {
    let scene = Scene::new();
    std::fs::create_dir_all(scene.root.join("work/.git")).unwrap();
    std::fs::create_dir_all(scene.root.join("work/app")).unwrap();
    let theirs = scene.skill("work/tools", "linked");
    let own = scene.skill("home/skills", "own");
    let link = scene.root.join("home/skills/linked");
    std::os::unix::fs::symlink(theirs.parent().unwrap(), &link).unwrap();
    let listed = json!([
        row("linked", &link.join("SKILL.md"), "user", true),
        row("resolved", &theirs, "user", true),
        row("own", &own, "user", true),
    ]);
    let mut spec = scene.spec();
    spec.engine.cwd = scene.root.join("work/app").to_string_lossy().into_owned();
    let mut options = scene.codex(&load("codex-0.167.0/basic.json"), listed);
    options.workspace_trust = None;
    let handle = CodexEngineFactory::new(options).start(spec).await.unwrap();
    let snapshot = handle.session.native_skill_snapshot().await.unwrap();
    finish(handle).await;
    assert_eq!(named(&snapshot.unwrap()), [("own".to_owned(), own)]);
}

/// The row and the session read the same list under the same trust.
#[tokio::test]
async fn the_provider_row_leaves_out_what_the_session_does() {
    let scene = Scene::new();
    let theirs = scene.skill("work/.agents/skills", "review");
    let own = scene.skill("home/skills", "review");
    let listed = json!([
        row("review", &theirs, "repo", true),
        row("review", &own, "user", true)
    ]);
    // No start is a session here.
    let mut options = scene.codex_with_session_at(0, &load("codex-0.167.0/basic.json"), listed);
    let work = scene.root.join("work");
    options.workspace_trust = Some(WorkspaceTrust::new(move |p| !p.starts_with(&work)));
    let target = ProviderTarget {
        instance_id: "codex".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let probed = goat2_engine_codex::probe::probe_workspace(&options, &target, &scene.work()).await;
    let skills = probed.unwrap().skills.unwrap();
    let paths: Vec<_> = skills.iter().map(|s| PathBuf::from(&s.path)).collect();
    assert_eq!(paths, [own]);
}

/// A bot's skill limits hold for the skills its session reports, also when Codex lists one it was told
/// to keep off.
#[tokio::test]
async fn a_skill_the_session_may_not_load_is_not_reported() {
    let scene = Scene::new();
    let allowed = scene.skill("home/skills", "allowed");
    let denied = scene.skill("home/skills", "denied");
    let listed = |denied_on: bool| {
        json!([
            row("allowed", &allowed, "user", true),
            row("denied", &denied, "user", denied_on),
        ])
    };
    let mut session = load("codex-0.167.0/basic.json");
    let work = scene.work();
    session.entries.splice(
        3..3,
        [
            expect(json!({
                "id": 71, "method": "skills/list", "params": {"cwds": [work], "forceReload": true}
            })),
            emit(json!({
                "id": 71,
                "result": {"data": [{"cwd": work, "errors": [], "skills": listed(false)}]}
            })),
        ],
    );
    // The first start tells GOAT which skills to turn off.
    let options = scene.codex_with_session_at(2, &session, listed(true));
    let mut spec = scene.spec();
    spec.skills.skill_scope = SkillScope::Only(["allowed".to_owned()].into());
    let handle = CodexEngineFactory::new(options).start(spec).await.unwrap();
    let snapshot = handle.session.native_skill_snapshot().await.unwrap();
    finish(handle).await;
    assert_eq!(
        named(&snapshot.unwrap()),
        [("allowed".to_owned(), allowed.clone())]
    );
}

#[tokio::test]
async fn a_message_sent_into_a_running_turn_runs_the_named_copy_too() {
    let text = "After that, use $review";
    let path = PathBuf::from("/home/me/.codex/skills/review/SKILL.md");
    let mut recording = load("codex-0.167.0/steer.json");
    for entry in &mut recording.entries {
        if let Entry::ExpectOutbound { frame, .. } = entry
            && frame["method"] == "turn/steer"
        {
            frame["params"]["input"] = json!([
                {"type": "text", "text": text, "text_elements": []},
                {"type": "skill", "name": "review", "path": path},
            ]);
        }
    }
    let mode = RuntimeMode::AutoAcceptEdits;
    let mut handle = start(&recording, mode.clone(), None, |_| {}).await;
    let first = "Run the shell command `sleep 6` exactly once, then reply with exactly: DONE";
    let settings = settings(mode);
    let started = handle
        .session
        .start_turn(input("goat-input-1", first), &settings);
    let turn = accepted(started.await);
    let mut inputs = input("goat-input-2", text);
    inputs[0].authored_text = Some(text.into());
    inputs[0].authored_range = Some(0..text.len());
    inputs[0].native_skills = Some(Arc::new(NativeSkillSnapshot(vec![NativeSkill {
        name: "review".into(),
        path,
        user_invocation_only: false,
    }])));
    let steered = handle.session.steer(&turn, inputs).await;
    assert_eq!(steered, SteerResult::Accepted);
    until(&mut handle, is_finished).await;
    finish(handle).await;
}

/// Answers every request to a model with "ok" and keeps what was asked.
fn model_server() -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut length, mut is_turn, mut line) = (0, false, String::new());
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                is_turn |= line.starts_with("POST ") && line.contains("/responses");
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let events = if is_turn {
                kept.lock().unwrap().push(String::from_utf8(body).unwrap());
                [
                    json!({"type": "response.created", "response": {"id": "r"}}),
                    json!({"type": "response.output_item.done", "item": {
                        "type": "message", "role": "assistant", "id": "m",
                        "content": [{"type": "output_text", "text": "ok"}]
                    }}),
                    json!({"type": "response.completed", "response": {"id": "r", "usage": {
                        "input_tokens": 0, "input_tokens_details": null, "output_tokens": 0,
                        "output_tokens_details": null, "total_tokens": 0
                    }}}),
                ]
                .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
                .concat()
            } else {
                String::new()
            };
            let status = if is_turn { "200 OK" } else { "404 Not Found" };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: text/event-stream\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{events}",
                events.len()
            );
        }
    });
    (port, asked)
}

/// Live: the installed `codex` with a scratch home, asked through the driver, with no account and a
/// model server of this test. The host's folder holds a skill of the same name. Run with
/// `cargo test -p goat2-engine-codex --test engine live_codex_runs_its_own_copy -- --ignored`.
#[tokio::test]
#[ignore = "needs an installed codex"]
async fn live_codex_runs_its_own_copy_of_a_name_the_host_has_too() {
    let scene = Scene::new();
    let body = |file: &Path, text: &str| {
        let head = "---\nname: review\ndescription: review\n---\n";
        std::fs::write(file, format!("{head}{text}\n")).unwrap();
    };
    let own = scene.skill("home/skills", "review");
    body(&own, "COPY-OF-CODEX");
    body(&scene.skill("host", "review"), "COPY-OF-THE-HOST");
    body(
        &scene.skill("work/.agents/skills", "review"),
        "COPY-OF-THE-WORKSPACE",
    );
    let (port, asked) = model_server();
    let config = format!(
        "model_provider = \"local\"\n[model_providers.local]\nname = \"local\"\n\
         base_url = \"http://127.0.0.1:{port}/v1\"\nwire_api = \"responses\"\n\
         request_max_retries = 0\nstream_max_retries = 0\nsupports_websockets = false\n"
    );
    std::fs::write(scene.root.join("home/config.toml"), config).unwrap();
    let work = scene.root.join("work");
    let options = CodexEngineOptions {
        env_set: vec![
            ("CODEX_HOME".into(), scene.root.join("home").into()),
            ("HOME".into(), scene.root.clone().into()),
        ],
        workspace_trust: Some(WorkspaceTrust::new(move |p| !p.starts_with(&work))),
        ..CodexEngineOptions::default()
    };
    let mut spec = scene.spec();
    spec.skills.skill_dirs = vec![scene.root.join("host"), scene.root.join("home/skills")];
    let mut handle = CodexEngineFactory::new(options).start(spec).await.unwrap();
    let snapshot = handle.session.native_skill_snapshot().await.unwrap();
    let skills = named(snapshot.as_ref().unwrap());
    let review: Vec<_> = skills.iter().filter(|(name, _)| name == "review").collect();
    assert_eq!(review, [&("review".to_owned(), own)]);

    let mut inputs = input("goat-input-1", "Use $review");
    inputs[0].authored_text = Some("Use $review".into());
    inputs[0].authored_range = Some(0.."Use $review".len());
    inputs[0].native_skills = snapshot;
    let settings = settings(RuntimeMode::ApprovalRequired);
    accepted(handle.session.start_turn(inputs, &settings).await);
    until(&mut handle, is_finished).await;
    finish(handle).await;
    let asked = asked.lock().unwrap().join("\n");
    assert!(asked.contains("COPY-OF-CODEX"), "{asked}");
    assert!(!asked.contains("COPY-OF-THE-HOST"), "{asked}");
    assert!(!asked.contains("COPY-OF-THE-WORKSPACE"), "{asked}");
}
