use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{ProviderInstallPhase, ProviderInstallState};
use tokio::sync::mpsc;

use super::*;
use crate::providers::install_recipes::{RecipeInstalls, recipe_for};

const DRIVERS: &[&str] = &[
    "codex",
    "claudeAgent",
    "opencode",
    "antigravity",
    "grok",
    "pi",
    "omo",
    "muse",
    "fx",
];

/// Every warning a test's thread logs, with its fields as text.
struct Warnings(Arc<Mutex<Vec<String>>>);

fn capture_warnings() -> (Arc<Mutex<Vec<String>>>, tracing::subscriber::DefaultGuard) {
    // Two captures registered for the whole process: another test that logs the same line first cannot switch it
    // off for this one (as goat2_host_testkit::keep_tracing_callsites_live, which this crate does not link).
    static KEEP: std::sync::OnceLock<[tracing::Dispatch; 2]> = std::sync::OnceLock::new();
    KEEP.get_or_init(|| [(); 2].map(|()| tracing::Dispatch::new(Warnings(Arc::default()))));
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let guard = tracing::subscriber::set_default(Warnings(warnings.clone()));
    (warnings, guard)
}

impl tracing::Subscriber for Warnings {
    fn enabled(&self, meta: &tracing::Metadata<'_>) -> bool {
        *meta.level() <= tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Text(String);
        impl tracing::field::Visit for Text {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0.push_str(&format!("{}={value:?} ", field.name()));
            }
        }
        let mut text = Text(String::new());
        event.record(&mut text);
        self.0.lock().unwrap().push(text.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Runs `body` as `driver`'s installer and returns how it ended.
async fn install(driver: &str, body: &str) -> ProviderInstallState {
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
    let (tx, mut rx) = mpsc::unbounded_channel();
    installs
        .start(
            recipe_for(driver).unwrap(),
            PathBuf::from("/bin/sh"),
            vec!["-c".into(), body.into()],
            None,
            tx,
            Duration::from_secs(60),
        )
        .expect("installer starts");
    loop {
        let state = tokio::time::timeout(Duration::from_secs(30), rx.recv())
            .await
            .expect("install update in time")
            .expect("install update");
        if !matches!(
            state.phase,
            ProviderInstallPhase::Downloading | ProviderInstallPhase::Verifying
        ) {
            return state;
        }
    }
}

/// #7237: the reported failure was "Codex's installer exited with code 1." and nothing else, also in the host log.
#[tokio::test]
async fn every_failed_installer_says_why_in_its_result_and_in_the_host_log() {
    let (warnings, _guard) = capture_warnings();
    for driver in DRIVERS {
        warnings.lock().unwrap().clear();
        let state = install(
            driver,
            "echo 'npm error code EINTEGRITY'; echo 'npm error integrity checksum failed' >&2; exit 1",
        )
        .await;
        assert_eq!(state.phase, ProviderInstallPhase::Failed, "{driver}");
        let message = state.message.unwrap_or_default();
        assert!(
            message.contains("exited with code 1"),
            "{driver}: {message}"
        );
        assert!(
            message.contains("npm error code EINTEGRITY"),
            "{driver}: {message}"
        );
        assert!(
            message.contains("integrity checksum failed"),
            "{driver}: {message}"
        );
        let logged = warnings.lock().unwrap().join("\n");
        assert!(logged.contains(driver), "{driver}: {logged}");
        assert!(
            logged.contains("integrity checksum failed"),
            "{driver}: {logged}"
        );
    }
}

/// A sentence that names the likely cause keeps the output it was read from.
#[tokio::test]
async fn a_classified_failure_keeps_the_output_too() {
    let state = install(
        "codex",
        "echo 'npm error code EACCES' >&2; echo \"npm error path /opt/node/lib\" >&2; exit 243",
    )
    .await;
    let message = state.message.unwrap_or_default();
    assert!(message.contains("permissions"), "{message}");
    assert!(
        message.contains("npm error path /opt/node/lib"),
        "{message}"
    );
}

#[tokio::test]
async fn secrets_an_installer_prints_reach_neither_the_result_nor_the_log() {
    let (warnings, _guard) = capture_warnings();
    let npm = "npm_0123456789abcdefghijklmnopqrstuvwxyz";
    let github = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";
    let body = format!(
        "echo '//registry.example/:_authToken={npm}'; echo '//registry.example/:_auth=dXNlcjpodW50ZXIy'; \
         echo 'Authorization: Bearer {github}' >&2; echo 'fetch https://bob:hunter22@registry.example/x' >&2; \
         printf 'token \\033[31mghp_0123456789abcdef\\033[0mghijklmnopqrstuvwxyzAB\\n'; echo 'npm error code E401' >&2; exit 1"
    );
    let state = install("codex", &body).await;
    let message = state.message.unwrap_or_default();
    let logged = warnings.lock().unwrap().join("\n");
    for text in [&message, &logged] {
        assert!(text.contains("npm error code E401"), "{text}");
        for secret in [npm, github, "dXNlcjpodW50ZXIy", "hunter22", "ghp_0123"] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
    }
}

/// A run past its deadline shows where it hung, and one whose cause the sentence already names adds nothing.
#[test]
fn a_report_adds_the_output_unless_the_sentence_is_the_whole_cause() {
    let failed = |exit| Failed {
        driver: "codex",
        operation: None,
        action: "install",
        exit,
    };
    let mut output = Output::default();
    output.stdout.push(b"fetching the package\n");
    output.stderr.push(b"waiting for the registry\n");
    assert_eq!(
        report(&failed(None), "Too slow.".into(), &output),
        "Too slow. Last output:\nfetching the package\nwaiting for the registry"
    );
    assert_eq!(
        report(&failed(Some(1)), "Failed.".into(), &Output::default()),
        "Failed."
    );
    output.stdout.push(b"GOAT2_MISSING\tnpm\n");
    assert_eq!(
        report(&failed(Some(90)), "No npm.".into(), &output),
        "No npm."
    );
    assert!(report(&failed(Some(92)), "Odd.".into(), &output).contains("the registry"));
}

/// What was cut from the front can be the part a rule needs to know a secret by.
#[test]
fn a_cut_front_leaves_no_half_secret_behind() {
    let mut tail = StderrTail::with_max_bytes(120);
    tail.push(format!("token=ghp_{}\nnpm error code E401\n", "a1B2".repeat(40)).as_bytes());
    let text = readable(&tail.text(), tail.is_truncated(), &[], None);
    assert_eq!(text.trim(), "npm error code E401");

    let key = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj";
    let ended = format!("{key}\n{key}\n-----END PRIVATE KEY-----\nnpm error bad key");
    assert_eq!(readable(&ended, true, &[], None), "npm error bad key");
    assert_eq!(readable(&format!("{key}\n{key}"), true, &[], None), "");
    let whole = format!("npm error key\n-----BEGIN PRIVATE KEY-----\n{ended}");
    let text = readable(&whole, false, &[], None);
    assert!(
        !text.contains("MIIEvQ") && text.contains("npm error bad key"),
        "{text}"
    );
}

#[test]
fn values_of_credential_variables_and_the_home_folder_are_removed() {
    let vars = [
        ("CORP_REGISTRY_TOKEN", "plain words here"),
        ("SIGNING_KEY", "correct-horse"),
        ("API_KEY", "short"),
        ("NPM_CONFIG__AUTH", "dXNlcjpwYXNz"),
        ("PATH", "/usr/bin:/bin"),
    ]
    .map(|(name, value)| (name.into(), value.into()));
    let secrets = env_secrets(vars);
    assert_eq!(
        secrets,
        ["plain words here", "correct-horse", "dXNlcjpwYXNz"]
    );
    let text = readable(
        "sent plain words here and correct-horse from /home/ada/.npmrc via /usr/bin:/bin",
        false,
        &secrets,
        Some("/home/ada"),
    );
    assert!(
        !text.contains("plain words") && !text.contains("correct-horse"),
        "{text}"
    );
    assert!(text.ends_with("from ~/.npmrc via /usr/bin:/bin"), "{text}");
}

#[test]
fn the_tail_is_short_and_shows_a_progress_line_once() {
    let text = readable("10%\r50%\r100% done\r\n\u{7}ok\n", false, &[], None);
    assert_eq!(text, "100% done\nok\n");

    let many: String = (0..200).map(|n| format!("line {n}\n\n")).collect();
    let shown = last_lines(&many, MESSAGE_MAX_LINES, MESSAGE_MAX_BYTES);
    assert_eq!(shown.lines().count(), MESSAGE_MAX_LINES);
    assert!(shown.ends_with("line 199"), "{shown}");

    let long = format!("cause {}\n", "가".repeat(5000)).repeat(40);
    let logged = last_lines(&long, LOG_MAX_LINES, LOG_MAX_BYTES);
    assert!(
        logged.starts_with("cause 가") && logged.len() <= LOG_MAX_BYTES,
        "{}",
        logged.len()
    );
    let log_file = "npm error code E1\nnpm error A complete log of this run can be found in: x";
    assert_eq!(last_lines(log_file, 12, 1000), "npm error code E1");
}

/// Credentials npm and git print in shapes the shared rules do not name.
#[test]
fn npm_config_and_url_credentials_without_a_known_shape_are_removed() {
    let clean = |text: &str| readable(text, false, &[], None);
    for (text, secret) in [
        ("//r.example/:_auth=dXNlcjpodW50ZXIy", "dXNlcjpodW50ZXIy"),
        ("_auth = \"dXNlcjpodW50ZXIy\"", "dXNlcjpodW50ZXIy"),
        ("NPM_CONFIG__AUTH=dXNlcjpodW50ZXIy", "dXNlcjpodW50ZXIy"),
        (
            "{ '//r.example/:_authToken': '1b9d6bcd-bbfd-4b2d' }",
            "1b9d6bcd",
        ),
        ("_authToken: 1b9d6bcd-bbfd-4b2d", "1b9d6bcd"),
        (
            "GET https://corpToken8f3kQz@registry.corp.example/pkg",
            "corpToken8f3kQz",
        ),
        ("GET https://a:b@c:d@registry.corp.example/pkg", "b@c:d"),
        (
            "GET https://tok1@tok2:part@registry.corp.example/pkg",
            "tok1",
        ),
        (
            "git clone https://opaqueTok9f3kQz:x-oauth-basic@github.com/o/r",
            "opaqueTok9f3kQz",
        ),
        (
            "git clone https://opaqueTok9f3kQz:x@github.com/o/r",
            "opaqueTok9f3kQz",
        ),
        (
            "git clone https://git:s3cr3tpass@github.com/org/repo.git",
            "s3cr3tpass",
        ),
    ] {
        let cleaned = clean(text);
        assert!(!cleaned.contains(secret), "{cleaned}");
    }
    let url = clean("GET https://corpToken8f3kQz@registry.corp.example/pkg failed");
    assert!(url.ends_with("@registry.corp.example/pkg failed"), "{url}");
    for plain in [
        "git+ssh://git@github.com/openai/codex.git",
        "npm error 404 https://registry.npmjs.org/@openai%2fcodex",
        "npm error need auth: _auth is not set",
        "가 _author 나",
    ] {
        assert_eq!(clean(plain), plain);
    }
}
