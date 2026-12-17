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
