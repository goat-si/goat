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
            launch: Some(goat2_engine_api::LaunchSpec {
                binary: Some(self.dir.path().join("opencode")),
                args: vec!["fixture-arg".into()],
                env: env
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                    .collect(),
            }),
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
        }
        std::fs::write(self.dir.path().join("go"), "").unwrap();
        mock
    }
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
        json!({"skills": ["/user/skills", "/opt/builtin-skills/screen-code"]})
    );
    runtime.close().await;
}
