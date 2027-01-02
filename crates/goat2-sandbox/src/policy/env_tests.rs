use super::*;
use crate::{is_dangerous_windows_env_key, scrub_windows_environment};

#[test]
fn path_is_inherited_only_even_with_exec_checks_off() {
    for key in ["PATH", "Path", "pAtH"] {
        let mut policy = SandboxPolicy {
            block_exec_hijacking: false,
            ..Default::default()
        };
        policy.env.allow_keys.push(key.into());
        let inherited = [(key.to_owned(), "/usr/bin".into())];
        assert_eq!(
            policy.scrub_environment(&inherited).unwrap()[key],
            "/usr/bin"
        );
        policy.env.set.insert(key.into(), "/usr/bin".into());
        assert!(matches!(
            policy.validate(),
            Err(SandboxError::InvalidEnvKey { .. })
        ));
        assert!(is_dangerous_env_key(key));
        assert!(is_dangerous_windows_env_key(key));
    }
}

#[test]
fn runtime_and_loader_keys_are_forbidden_even_in_passthrough() {
    for key in [
        "GIT_SSH_COMMAND",
        "git_ssh_command",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "Ld_Debug",
        "LD_FUTURE",
        "dYlD_FUTURE",
        "OPENSSL_CONF",
        "OpenSSL_Modules",
        "OPENSSL_ENGINES",
        "NODE_OPTIONS",
        "NODE_PATH",
        "BASH_ENV",
        "BASHOPTS",
        "ShellOpts",
        "FPATH",
        "ENV",
        "IFS",
        "PYTHONSTARTUP",
        "PERL5OPT",
        "RUBYOPT",
    ] {
        assert!(is_dangerous_env_key(key), "{key}");
        assert!(is_dangerous_windows_env_key(key), "{key}");
        let mut policy = SandboxPolicy::default();
        policy.env.scrub_all = false;
        let inherited = [(key.into(), "value".into())];
        assert!(
            policy.scrub_environment(&inherited).unwrap().is_empty(),
            "{key}"
        );
        assert!(
            scrub_windows_environment(&policy, &inherited)
                .unwrap()
                .effective_env
                .is_empty(),
            "{key}"
        );
        policy.env.allow_keys.push(key.into());
        assert!(
            matches!(policy.validate(), Err(SandboxError::InvalidEnvKey { .. })),
            "{key}"
        );
        policy.env.allow_keys.clear();
        policy.env.set.insert(key.into(), String::new());
        let bytes = serde_json::to_vec(&policy).unwrap();
        assert!(
            matches!(
                SandboxPolicy::from_json_slice(&bytes),
                Err(SandboxError::InvalidEnvKey { .. })
            ),
            "{key}"
        );
    }
}

#[test]
fn extra_ca_certificates_can_still_be_inherited() {
    let mut policy = SandboxPolicy::default();
    let key = "NODE_EXTRA_CA_CERTS";
    policy.env.allow_keys.push(key.into());
    let inherited = [(key.into(), "company-ca.pem".into())];
    assert_eq!(
        policy.scrub_environment(&inherited).unwrap()[key],
        "company-ca.pem"
    );
}

#[test]
fn windows_path_keeps_last_inherited_spelling_and_safe_lookalikes() {
    let mut policy = SandboxPolicy::default();
    policy.env.allow_keys.push("PATH".into());
    for key in [
        "PATHEXT",
        "APP_PATH",
        "LD",
        "BUILD_ID",
        "GIT_SSH_COMMAND_HINT",
    ] {
        assert!(!is_dangerous_env_key(key));
        policy.env.set.insert(key.into(), "ok".into());
    }
    let inherited = [
        ("PATH".into(), "first".into()),
        ("Path".into(), "last".into()),
    ];
    let plan = scrub_windows_environment(&policy, &inherited).unwrap();
    assert_eq!(plan.effective_env["Path"], "last");
    assert!(!plan.effective_env.contains_key("PATH"));
    assert_eq!(plan.effective_env["PATHEXT"], "ok");
    policy.env.set.insert("path".into(), "override".into());
    assert!(matches!(
        scrub_windows_environment(&policy, &inherited),
        Err(SandboxError::InvalidEnvKey { .. })
    ));
}

#[test]
fn inherited_agy_and_otel_vars_are_stripped_unless_explicitly_configured() {
    let mut policy = SandboxPolicy::default();
    policy.env.scrub_all = false;
    let inherited: Vec<(String, String)> = [
        ("AGY_LLM_GATEWAY_API_KEY_HELPER", "/tmp/helper"),
        ("AGY_LLM_GATEWAY_API_KEY_HELPER_TTL_SECONDS", "60"),
        ("AGY_ADC_AUTH", "1"),
        ("AGY_ACCOUNT", "work"),
        ("AGY_CA_CERT", "/tmp/ca.pem"),
        ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1"),
        ("SAFE_VAR", "kept"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    let scrubbed = policy.scrub_environment(&inherited).unwrap();
    let win = scrub_windows_environment(&policy, &inherited).unwrap();
    assert_eq!((scrubbed.len(), win.effective_env.len()), (1, 1));
    assert_eq!(scrubbed.get("SAFE_VAR").map(String::as_str), Some("kept"));

    policy
        .env
        .allow_keys
        .extend(["AGY_ACCOUNT".into(), "OTEL_EXPORTER_OTLP_ENDPOINT".into()]);
    policy
        .env
        .set
        .insert("AGY_CA_CERT".into(), "/etc/custom.pem".into());
    let cfg = policy.scrub_environment(&inherited).unwrap();
    assert_eq!(cfg.get("AGY_ACCOUNT").map(String::as_str), Some("work"));
    assert_eq!(
        cfg.get("OTEL_EXPORTER_OTLP_ENDPOINT").map(String::as_str),
        Some("http://127.0.0.1")
    );
    assert_eq!(
        cfg.get("AGY_CA_CERT").map(String::as_str),
        Some("/etc/custom.pem")
    );
    assert!(!cfg.contains_key("AGY_ADC_AUTH"));
}
