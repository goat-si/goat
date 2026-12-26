//! Owned-process cases of `opencode2-runtime.test.ts` with a fake `opencode` shell script (Unix):
//! the script checks its arguments and environment, records what the test needs (its port, its
//! process id, the password it was given and `OPENCODE_CONFIG_CONTENT`) and announces itself only
//! once the test serves the 2.x routes on that port, so every deadline is armed after the child
//! proved it started.

use std::os::unix::fs::PermissionsExt;

use super::*;

const SCRIPT: &str = r#"#!/bin/sh
for a in "$@"; do case "$a" in --port=*) port="${a#--port=}";; esac; done
case " $* " in *" fixture-arg "*) ;; *) exit 2;; esac
case " $* " in *" serve --hostname=127.0.0.1 --port="*) ;; *) exit 2;; esac
[ -n "$OPENCODE_PASSWORD" ] && [ "$OPENCODE_PASSWORD" != "old-v2" ] || exit 2
[ -z "${OPENCODE_SERVER_PASSWORD+set}" ] || exit 2
[ -n "$FAIL_EARLY" ] && exit 3
umask 077
printf '%s' "$OPENCODE_PASSWORD" > password
printf '%s' "${OPENCODE_CONFIG_CONTENT-unset}" > config
echo $$ > pid
printf '%s' "$port" > port.tmp && mv port.tmp port
i=0
while [ ! -f go ]; do sleep 0.05; i=$((i+1)); [ $i -gt 400 ] && exit 4; done
echo "server listening on http://127.0.0.1:$port"
while [ ! -f die ]; do sleep 0.05; done
exit 0
"#;

struct Child {
    dir: tempfile::TempDir,
}

impl Child {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode");
        std::fs::write(&path, SCRIPT).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self { dir }
    }

    fn options(&self, env: &[(&str, &str)], skill_dirs: &[&str]) -> Options {
        Options {
            cwd: self.dir.path().to_path_buf(),
            launch: Some(
                goat2_engine_api::LaunchSpec {
                    binary: Some(self.dir.path().join("opencode")),
                    args: vec!["fixture-arg".into()],
                    env: env
                        .iter()
                        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                        .collect(),
                }
                .into(),
            ),
            external: None,
            skill_dirs: skill_dirs.iter().map(|dir| (*dir).to_owned()).collect(),
            session: false,
        }
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap()
    }

    /// Wait (bounded) for the child to record its port, then serve the 2.x routes there for the
    /// password it was given and let it announce itself.
    async fn serve(&self) -> Mock {
        self.serve_with_status(200).await
    }

    async fn serve_with_status(&self, status: u16) -> Mock {
        let port_file = self.dir.path().join("port");
        for _ in 0..400 {
            if port_file.exists() {
                break;
            }
            // discipline-allow: test-fixed-sleep bounded poll (10 s) for the fake child's port file before any deadline is armed
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let port: u16 = self.read("port").parse().expect("the fake child started");
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap();
        let mock = Mock::serve(listener, axum::Router::new());
        {
            let mut state = mock.state.lock().unwrap();
            state.password = Some(self.read("password"));
            state.version = "2.3.4".into();
            state.info_status = status;
        }
        std::fs::write(self.dir.path().join("go"), "").unwrap();
        mock
    }
}

#[tokio::test]
async fn cli_path_reaches_authenticated_info_once_and_stops_on_401() {
    let child = Child::new();
    let root = child.dir.path();
    let first = root.join("first");
    let last = root.join("last");
    for (dir, body) in [
        (
            &first,
            r#"if [ "$1" = --version ] && [ "$#" -eq 1 ]; then echo 2.0.3; exit 0; fi
umask 077
printf '%s\n' "$OPENCODE_PASSWORD" > first-password
echo exited >> calls
exit 1"#,
        ),
        (&last, "echo unexpected >> calls; exit 1"),
    ] {
        std::fs::create_dir(dir).unwrap();
        let file = dir.join("opencode");
        std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let script = SCRIPT.replace(" fixture-arg ", " --fixture-arg ").replacen(
        "#!/bin/sh",
        r#"#!/bin/sh
if [ "$1" = --version ] && [ "$#" -eq 1 ]; then echo checked >> calls; echo 2.3.4; exit 0; fi"#,
        1,
    );
    std::fs::write(root.join("opencode"), script).unwrap();
    let path = std::env::join_paths([
        first.as_path(),
        root,
        last.as_path(),
        std::path::Path::new("/bin"),
    ])
    .unwrap();
    let target = goat2_engine_api::ProviderTarget {
        instance_id: "opencode".into(),
        launch: Some(goat2_engine_api::LaunchSpec {
            binary: None,
            args: vec!["--fixture-arg".into()],
            env: [("PATH".into(), path.into_string().unwrap())].into(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let factory = crate::OpencodeFactory::new();
    let (answer, mock) = tokio::join!(
        factory.probe_instance_with_catalog(&target, Some(root)),
        child.serve_with_status(401)
    );
    assert_eq!(
        answer.unwrap().0.probe.status,
        goat2_contracts::ServerProviderState::Error
    );
    let state = mock.state.lock().unwrap();
    assert_eq!(state.requests, ["/api/info"]);
    let password = child.read("password");
    assert!(state.authorizations == [basic_auth_header(&password)]);
    assert!(child.read("first-password").trim() != password);
    assert_eq!(child.read("calls"), "exited\nchecked\n");
}

#[tokio::test]
async fn owns_a_real_child_and_passes_launch_arguments_and_the_v2_only_password() {
    let child = Child::new();
    let options = child.options(
        &[
            ("OPENCODE_PASSWORD", "old-v2"),
            ("OPENCODE_SERVER_PASSWORD", "old-v1"),
        ],
        &[],
    );
    let (runtime, mock) = tokio::join!(connect(options, classify), child.serve());
    let mut runtime = runtime.unwrap();
    assert_eq!(runtime.version, "2.3.4");
    let pgid = runtime.process_group_id().unwrap();
    assert_eq!(pgid.to_string(), child.read("pid").trim());
    assert!(goat2_engine_sdk::process::group_exists(pgid as u32));
    assert!(
        runtime
            .redaction_secrets()
            .contains(&child.read("password"))
    );
    runtime.close().await;
    assert!(!goat2_engine_sdk::process::group_exists(pgid as u32));
    drop(mock);
}

#[tokio::test]
async fn an_unexpected_child_exit_reaches_the_failure_channel() {
    let child = Child::new();
    let (runtime, _mock) = tokio::join!(connect(child.options(&[], &[]), classify), child.serve());
    let mut runtime = runtime.unwrap();
    let failure = runtime.failure();
    std::fs::write(child.dir.path().join("die"), "").unwrap();
    let reported = tokio::time::timeout(Duration::from_secs(10), failure.wait())
        .await
        .expect("the exit is reported");
    assert_eq!(reported, Some(EXITED));
    assert_eq!(runtime.next().await.unwrap_err(), EXITED);
    runtime.close().await;
}

#[tokio::test]
async fn a_child_that_exits_before_announcing_fails_startup() {
    let child = Child::new();
    let error = connect(child.options(&[("FAIL_EARLY", "1")], &[]), classify)
        .await
        .unwrap_err();
    assert_eq!(error, START_FAILED);
}

#[tokio::test]
async fn skill_folders_reach_the_child_as_a_v2_skills_array() {
    let child = Child::new();
    let options = child.options(
        &[("OPENCODE_CONFIG_CONTENT", r#"{"skills":["/user/skills"]}"#)],
        &["/opt/builtin-skills/screen-code", "/user/skills"],
    );
    let (runtime, _mock) = tokio::join!(connect(options, classify), child.serve());
    let mut runtime = runtime.unwrap();
    let config: serde_json::Value = serde_json::from_str(&child.read("config")).unwrap();
    assert_eq!(
        config,
        json!({"skills": ["/user/skills", "/opt/builtin-skills/screen-code"], "compaction": {"background": false}})
    );
    runtime.close().await;
}
