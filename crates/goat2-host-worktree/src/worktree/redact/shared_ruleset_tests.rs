use super::*;

#[test]
fn preview_keeps_safe_lines_and_hides_credentials_and_following_lines() {
    assert_eq!(
        redact_preview("echo start\necho done"),
        "echo start\necho done"
    );
    let masked = redact_preview("echo start\nPGPASSWORD=synthetic-value psql\necho done");
    assert!(masked == "echo start\n***\n***");
    assert!(redact_preview(&"x".repeat(MAX_STRING + 1)).len() < MAX_STRING + 32);
}
#[test]
fn setup_name_preview_shows_plain_labels_and_hides_credentials_whole() {
    for name in [
        "Setup",
        "Setup Worktree",
        "Install deps (pnpm)",
        "Bootstrap: cargo fetch",
    ] {
        assert_eq!(setup_name_preview(name), name);
    }
    for (name, secret) in [
        ("Setup password=synthetic-name-5829", "synthetic-name-5829"),
        ("REDIS_AUTH=synthetic-redis-value", "synthetic-redis-value"),
        (
            "Setup glpat-abcdefghijklmnopqrst",
            "glpat-abcdefghijklmnopqrst",
        ),
        (
            "CREDENTIALS=synthetic-credential-value",
            "synthetic-credential-value",
        ),
        ("SESSION=synthetic-session-value", "synthetic-session-value"),
        (
            "Setup ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        ),
        ("Setup\nsynthetic-second-line", "synthetic-second-line"),
        ("mysql pwd synthetic-mysql-value", "synthetic-mysql-value"),
    ] {
        let shown = setup_name_preview(name);
        assert_eq!(shown, MASK, "{name:?} is hidden whole");
        assert!(!shown.contains(secret));
        // The preparation log line that carries it keeps it hidden too.
        let mut log = super::super::prep_log::PreparationLog::new();
        log.append(&format!("Running setup script \"{shown}\": ***"));
        assert!(!log.render().unwrap().contains(secret));
    }
    assert_eq!(setup_name_preview(&"x".repeat(201)), MASK);
}

#[test]
fn setup_credentials_do_not_leak_in_preview_or_trace() {
    for (command, secret) in [
        (
            "docker login -u user -p example-docker-value registry.example",
            "example-docker-value",
        ),
        (
            "docker --context test login -p example-docker-value registry.example",
            "example-docker-value",
        ),
        (
            "redis-cli -h cache -a example-redis-value ping",
            "example-redis-value",
        ),
        (
            "mysql -u root -pexample-mysql-value db",
            "example-mysql-value",
        ),
        (
            "mariadb -u root -p example-maria-value db",
            "example-maria-value",
        ),
        ("MYSQL_PWD=example-mysql-value mysql", "example-mysql-value"),
        (
            "REDISCLI_AUTH=example-redis-value redis-cli ping",
            "example-redis-value",
        ),
        (
            "npm config set //registry.example/:_auth example-npm-value",
            "example-npm-value",
        ),
        (
            "echo //registry.example/:_auth=example-npm-value >> .npmrc",
            "example-npm-value",
        ),
    ] {
        // The approval preview stays opaque.
        assert_eq!(setup_command_preview(command), MASK);
        // An echoed or traced command is hidden, and so is what follows (its value may go
        // on over later lines), as for a line naming a credential.
        let mut state = LineState::default();
        let trace = redact_log_line(&format!("+ {command}"), &mut state);
        assert!(!trace.contains(secret), "{command:?}");
        assert_eq!(redact_log_line("ordinary output", &mut state), MASK);
        let mut log = super::super::prep_log::PreparationLog::new();
        log.append(&format!("+ {command}"));
        assert!(!log.render().unwrap().contains(secret));
        assert!(!redact_preview(&format!("echo start\n{command}")).contains(secret));
    }
    // Lookalikes that carry no credential stay readable.
    for line in [
        "mysql -P 3306 -u root db",
        "docker --context test ps",
        "redis-cli ping",
        "npm config set color always",
    ] {
        let mut state = LineState::default();
        assert_eq!(redact_log_line(line, &mut state), line);
    }
}

#[test]
fn unquoted_trace_credential_fails_closed_across_lines() {
    for name in ["AWS_SECRET_ACCESS_KEY", "MYSQL_PWD", "REDISCLI_AUTH"] {
        let mut state = LineState::default();
        let mut log = super::super::prep_log::PreparationLog::new();
        for line in [
            format!("+ {name}=synthetic-first"),
            "synthetic-second".to_owned(),
            "ordinary output".to_owned(),
        ] {
            log.append(&redact_log_line(&line, &mut state));
        }
        let persisted = log.render().unwrap();
        assert!(!persisted.contains("synthetic-first"), "{name}");
        assert!(!persisted.contains("synthetic-second"), "{name}");
    }
}

#[test]
fn a_credential_name_split_by_an_escaped_newline_is_hidden() {
    for lines in [
        ["+ PGPASS\\", "WORD=synthetic-split-value psql"],
        ["MYSQL_P\\", "WD=synthetic-split-value mysql"],
        [
            "docker login -u user \\",
            "-p synthetic-split-value registry",
        ],
    ] {
        let mut state = LineState::default();
        let shown: Vec<String> = lines
            .iter()
            .map(|line| redact_log_line(line, &mut state))
            .collect();
        assert!(
            !shown.iter().any(|l| l.contains("synthetic-split-value")),
            "{lines:?}"
        );
        assert_eq!(redact_log_line("ordinary output", &mut state), MASK);
    }
    // A continued line that names nothing keeps the following output readable.
    let mut state = LineState::default();
    assert_eq!(
        redact_log_line("cargo build \\", &mut state),
        "cargo build \\"
    );
    assert_eq!(redact_log_line("  --release", &mut state), "  --release");
    assert_eq!(
        redact_log_line("ordinary output", &mut state),
        "ordinary output"
    );
}

#[test]
fn xtrace_quoted_and_other_password_flags_are_hidden() {
    // bash xtrace quotes a whole word that holds $, a space or !: the flag is inside the quote.
    for (line, secret) in [
        ("+ mysql -u root '-psynth$val' db", "synth$val"),
        ("+ mysql -u root \"-psynth val\" db", "synth val"),
        ("+ mysqldump -u root '-psynth!val' db", "synth!val"),
        (
            "+ mysqlsh -u root -psynth-mysqlsh-value",
            "synth-mysqlsh-value",
        ),
        (
            "+ mariadb -u root '-p synth-maria-value' db",
            "synth-maria-value",
        ),
        (
            "+ docker login -u user '-psynth$docker' registry",
            "synth$docker",
        ),
        (
            "+ redis-cli -h cache '-a' 'synth$redis' ping",
            "synth$redis",
        ),
        (
            "+ redis-cli -h cache --pass synth-redis-pass ping",
            "synth-redis-pass",
        ),
        (
            "+ redis-cli -h cache '--pass=synth$redis' ping",
            "synth$redis",
        ),
        ("+ npm config set _auth synth-npm-auth", "synth-npm-auth"),
        ("+ npm config set '_auth' 'synth$npm'", "synth$npm"),
    ] {
        let mut state = LineState::default();
        let shown = redact_log_line(line, &mut state);
        assert!(!shown.contains(secret), "{line:?}");
        assert_eq!(
            redact_log_line("synth-next-line", &mut state),
            MASK,
            "{line:?}"
        );
    }
    for line in [
        "+ mysql -u root -P 3306 db",
        "+ redis-cli -h cache --pipe",
        "+ npm config set authors-file x",
    ] {
        let mut state = LineState::default();
        assert_eq!(redact_log_line(line, &mut state), line);
    }
}

#[test]
fn setup_name_preview_hides_names_the_log_would_hide() {
    for name in [
        "redis-cli -a synth-name-value ping",
        "docker login -u u -p synth-name-value",
        "mysql -psynth-name-value",
    ] {
        assert_eq!(setup_name_preview(name), MASK, "{name:?}");
    }
    assert_eq!(setup_name_preview("Setup Worktree"), "Setup Worktree");
}

#[test]
fn setup_command_preview_only_shows_exact_safe_commands() {
    assert_eq!(setup_command_preview("pnpm install"), "pnpm install");
    assert_eq!(setup_command_preview("npm ci"), "npm ci");
    assert_eq!(setup_command_preview("pnpm install; echo arbitrary"), "***");
    assert_eq!(setup_command_preview("pnpm install\necho arbitrary"), "***");
}

#[test]
fn shared_ruleset_patterns_redact_with_mask_and_are_idempotent() {
    let cases = [
        (
            "daemon --auth-token=secret123456 --pty-auth-token supersecret ok",
            "daemon --auth-token=*** --pty-auth-token *** ok",
        ),
        ("aws AKIAIOSFODNN7EXAMPLE ok", "aws *** ok"),
        ("key sk-abcdefghijklmnop ok", "key *** ok"),
        ("gh ghp_0123456789abcdefghij ok", "gh *** ok"),
        ("pat github_pat_0123456789abcdefghij ok", "pat *** ok"),
        ("card 4111-1111-1111-1111 ok", "card *** ok"),
        (
            "using Bearer abcdefgh12345678 and Basic dXNlcjpwYXNz now",
            "using Bearer *** and Basic *** now",
        ),
        (
            "invalid bearer abcdefghijklmnop1234 and BEARER abcdefghijklmnop1234",
            "invalid bearer *** and BEARER ***",
        ),
        ("Bearer\nabcdefghijklmnop1234 ok", "Bearer *** ok"),
        (
            "GOAT2_PASSKEY_BRIDGE_TOKEN=passkey_secret_987654 ok",
            "GOAT2_PASSKEY_BRIDGE_TOKEN=[redacted] ok",
        ),
        (
            "\"GOAT2_PASSKEY_BRIDGE_TOKEN\":\"Bearer passkey_secret_987654\"",
            "\"GOAT2_PASSKEY_BRIDGE_TOKEN\":\"***\"",
        ),
    ];
    for (input, expected) in cases {
        let once = redact_log_text(input);
        assert_eq!(once, expected, "input: {input}");
        let twice = redact_log_text(&once);
        assert_eq!(twice, once, "idempotent redact_log_text: {input}");
    }

    for line in [
        "aws AKIAIOSFODNN7EXAMPLE ok",
        "key sk-abcdefghijklmnop ok",
        "card 4111-1111-1111-1111 ok",
    ] {
        let once = redact_log_line(line, &mut LineState::default());
        let twice = redact_log_line(&once, &mut LineState::default());
        assert_eq!(once, twice, "idempotent redact_log_line: {line}");
    }
}
