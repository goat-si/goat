use super::*;
use goat2_contracts::{
    HostSettings, MCP_ENV_KEY_MAX_LEN, RESERVED_MCP_SERVER_NAME_ERROR, SecretReference,
};
use goat2_engine_api::ExternalMcpTransport;
use goat2_host_secrets::ReferenceReader;
use goat2_host_secrets::approval_values::ApprovalValues;

#[test]
fn rejects_reserved_goat_name_and_invalid_urls() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    for reserved in ["goat", "GOAT", "GoAt"] {
        let err = store
            .upsert(
                &settings,
                reserved,
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::new(),
                },
            )
            .unwrap_err();
        assert_eq!(err.to_string(), RESERVED_MCP_SERVER_NAME_ERROR);
    }

    // Valid URLs
    for ok in [
        "https://mcp.linear.app/sse",
        "http://localhost:8080/mcp",
        "http://127.0.0.1:3000/sse",
        "http://127.0.1.2/mcp",
        "http://[::1]:9000/mcp",
    ] {
        assert!(validate_mcp_server_url(ok).is_ok(), "should accept {ok}");
    }

    // Rejected URLs (non-loopback HTTP, credentials, query, fragment, backslash trick,
    // control characters, surrounding whitespace)
    for bad in [
        "http://example.com/mcp",
        "http://192.168.1.5/mcp",
        "https://user:pass@mcp.example.com/sse",
        "https://user@mcp.example.com/sse",
        "https:\\\\user@mcp.example.com/sse",
        "https://mcp.example.com/sse?token=secret",
        "https://mcp.example.com/sse#frag",
        " https://mcp.example.com/sse",
        "https://mcp.example.com/sse ",
        "https://mcp.example.com/sse\n",
        "https://mcp.example.com/\tpath",
        "ftp://mcp.example.com/sse",
        "not-a-url",
    ] {
        let err = validate_mcp_server_url(bad).unwrap_err();
        assert!(!err.contains("pass") && !err.contains("secret"), "{err}");
    }
}

#[test]
fn successful_add_edit_enable_disable_and_remove_bump_mutation_epoch() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();
    let input = |enabled| McpServerInput::Stdio {
        enabled,
        command: "fixture-server".into(),
        args: vec![],
        env: BTreeMap::new(),
    };

    assert_eq!(store.mutation_epoch(), 0);
    store.upsert(&settings, "fixture", input(true)).unwrap();
    assert_eq!(store.mutation_epoch(), 1, "add");
    store.upsert(&settings, "fixture", input(true)).unwrap();
    assert_eq!(store.mutation_epoch(), 2, "edit/write");
    store.upsert(&settings, "fixture", input(false)).unwrap();
    assert_eq!(store.mutation_epoch(), 3, "disable");
    store.upsert(&settings, "fixture", input(true)).unwrap();
    assert_eq!(store.mutation_epoch(), 4, "enable");
    store.remove(&settings, "fixture").unwrap();
    assert_eq!(store.mutation_epoch(), 5, "remove");

    let before = store.mutation_epoch();
    assert!(store.remove(&settings, "fixture").is_err());
    assert_eq!(
        store.mutation_epoch(),
        before,
        "a mutation rejected before any write must not invalidate sessions"
    );
}

#[test]
fn removing_server_clears_lazy_and_eager_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    store
        .upsert(
            &settings,
            "stalelazy",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::new(),
            },
        )
        .unwrap();
    settings
        .update(|s| {
            s.mcp_eager_servers = vec!["other".into(), "stalelazy".into()];
            s.mcp_lazy_start_servers = vec!["stalelazy".into(), "other".into()];
        })
        .unwrap();

    store.remove(&settings, "stalelazy").unwrap();

    let after = settings.get();
    assert!(!after.mcp_servers.contains_key("stalelazy"));
    assert_eq!(after.mcp_eager_servers, vec!["other".to_owned()]);
    assert_eq!(after.mcp_lazy_start_servers, vec!["other".to_owned()]);
}

#[test]
fn persists_secrets_in_file_store_preserves_sentinel_and_zero_plaintext_in_settings_json() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    let api_secret = "sk-live-canary-stdio-99999";
    let kept_secret = "sk-live-canary-kept-77777";
    let config = store
        .upsert(
            &settings,
            "filesystem",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec!["-y".into(), "server".into()],
                env: BTreeMap::from([
                    (
                        "API_KEY".into(),
                        McpSecretInput::Value {
                            value: api_secret.into(),
                        },
                    ),
                    (
                        "KEEP_ME".into(),
                        McpSecretInput::Value {
                            value: kept_secret.into(),
                        },
                    ),
                ]),
            },
        )
        .unwrap();

    // settings.json must NEVER contain plaintext secrets!
    let settings_json = std::fs::read_to_string(tmp.path().join("settings.json")).unwrap();
    assert!(!settings_json.contains(api_secret), "{settings_json}");
    assert!(!settings_json.contains(kept_secret), "{settings_json}");
    assert!(settings_json.contains("filesystem"));

    // Wire McpServerConfig also has zero plaintext.
    let wire_json = serde_json::to_string(&config).unwrap();
    assert!(!wire_json.contains(api_secret));
    assert!(!wire_json.contains(kept_secret));

    // FileSecretStore holds the real bytes under cross-platform safe filenames.
    assert_eq!(
        store
            .read_secret("filesystem", McpSecretKind::Env, "API_KEY")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: api_secret.into()
        })
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let secret_dir = tmp.path().join("secrets");
        let dir_mode = std::fs::metadata(&secret_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        let key = secret_store_key("filesystem", McpSecretKind::Env, "API_KEY");
        assert!(!key.contains(':') && !key.contains('/') && !key.contains('\\'));
        let file_mode = std::fs::metadata(secret_dir.join(format!("{key}.bin")))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(file_mode, 0o600);
    }

    // Resubmitting redacted sentinel preserves KEEP_ME, updating API_KEY overwrites it,
    // and omitting a third key removes stale files.
    let rotated_secret = "sk-live-canary-rotated-88888";
    store
        .upsert(
            &settings,
            "filesystem",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec!["-y".into(), "server".into()],
                env: BTreeMap::from([
                    (
                        "API_KEY".into(),
                        McpSecretInput::Value {
                            value: rotated_secret.into(),
                        },
                    ),
                    (
                        "KEEP_ME".into(),
                        McpSecretInput::Value {
                            value: SECRET_REDACTED.into(),
                        },
                    ),
                ]),
            },
        )
        .unwrap();
    assert_eq!(
        store
            .read_secret("filesystem", McpSecretKind::Env, "KEEP_ME")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: kept_secret.into()
        })
    );
    assert_eq!(
        store
            .read_secret("filesystem", McpSecretKind::Env, "API_KEY")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: rotated_secret.into()
        })
    );

    // Removing a key deletes its secret file immediately.
    store
        .upsert(
            &settings,
            "filesystem",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::from([("KEEP_ME".into(), McpSecretInput::Keep)]),
            },
        )
        .unwrap();
    assert_eq!(
        store
            .read_secret("filesystem", McpSecretKind::Env, "API_KEY")
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .read_secret("filesystem", McpSecretKind::Env, "KEEP_ME")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: kept_secret.into()
        })
    );

    // Switching transport from stdio to http with a SecretReference deletes old stdio secrets.
    let ref_cfg = store
        .upsert(
            &settings,
            "filesystem",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.example.com/sse".into(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    McpSecretInput::Reference {
                        reference: SecretReference {
                            provider: "1password".into(),
                            reference: "op://Vault/Mcp/ref-canary-55555".into(),
                        },
                    },
                )]),
            },
        )
        .unwrap();
    assert_eq!(
        store
            .read_secret("filesystem", McpSecretKind::Env, "KEEP_ME")
            .unwrap(),
        None
    );
    let settings_after = std::fs::read_to_string(tmp.path().join("settings.json")).unwrap();
    assert!(!settings_after.contains("ref-canary-55555"));
    assert!(!settings_after.contains(kept_secret));
    match ref_cfg {
        McpServerConfig::Http { headers, .. } => {
            assert_eq!(
                headers["Authorization"],
                McpSecretSlot {
                    has_value: true,
                    source: McpSecretSource::Reference,
                    reference_provider: Some("1password".into()),
                }
            );
        }
        _ => panic!("expected http"),
    }

    // Removing the server deletes the remaining header secret file too.
    store.remove(&settings, "filesystem").unwrap();
    assert!(settings.get().mcp_servers.is_empty());
    assert_eq!(
        store
            .read_secret("filesystem", McpSecretKind::Header, "Authorization")
            .unwrap(),
        None
    );
    assert!(store.secret_store().names().unwrap().is_empty());
}

#[test]
fn refuses_keep_sentinel_for_nonexistent_secret_key() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    let err = store
        .upsert(
            &settings,
            "linear",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.linear.app/sse".into(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    McpSecretInput::Value {
                        value: SECRET_REDACTED.into(),
                    },
                )]),
            },
        )
        .unwrap_err();
    assert!(matches!(err, McpServerError::InvalidInput(_)));
    assert!(settings.get().mcp_servers.is_empty());
}

#[test]
fn editing_or_removing_server_never_wipes_hyphen_prefixed_sibling_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    let add_stdio = |name: &str, secret: &str| {
        store
            .upsert(
                &settings,
                name,
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::from([(
                        "TOKEN".into(),
                        McpSecretInput::Value {
                            value: secret.into(),
                        },
                    )]),
                },
            )
            .unwrap();
    };
    let add_http = |name: &str, secret: &str| {
        store
            .upsert(
                &settings,
                name,
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.example.com/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Value {
                            value: secret.into(),
                        },
                    )]),
                },
            )
            .unwrap();
    };

    add_stdio("foo", "secret-foo");
    add_stdio("foo-env", "secret-foo-env");
    add_stdio("foo-env-prod", "secret-foo-env-prod");
    add_http("foo-header-prod", "secret-foo-header-prod");

    // Edit "foo" (dropping its env var) -> sibling servers' secrets must remain intact!
    store
        .upsert(
            &settings,
            "foo",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::new(),
            },
        )
        .unwrap();
    assert_eq!(
        store
            .read_secret("foo", McpSecretKind::Env, "TOKEN")
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .read_secret("foo-env", McpSecretKind::Env, "TOKEN")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: "secret-foo-env".into()
        })
    );
    assert_eq!(
        store
            .read_secret("foo-env-prod", McpSecretKind::Env, "TOKEN")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: "secret-foo-env-prod".into()
        })
    );
    assert_eq!(
        store
            .read_secret("foo-header-prod", McpSecretKind::Header, "Authorization")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: "secret-foo-header-prod".into()
        })
    );

    // Remove "foo" -> sibling servers' secrets must STILL remain intact!
    store.remove(&settings, "foo").unwrap();
    assert_eq!(
        store
            .read_secret("foo-env", McpSecretKind::Env, "TOKEN")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: "secret-foo-env".into()
        })
    );
    assert_eq!(
        store
            .read_secret("foo-env-prod", McpSecretKind::Env, "TOKEN")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: "secret-foo-env-prod".into()
        })
    );
    assert_eq!(
        store
            .read_secret("foo-header-prod", McpSecretKind::Header, "Authorization")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: "secret-foo-header-prod".into()
        })
    );
}

#[test]
fn invalid_keep_on_second_key_preserves_first_key_and_leaves_no_orphans() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    store
        .upsert(
            &settings,
            "linear",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::from([(
                    "AAA_KEY".into(),
                    McpSecretInput::Value {
                        value: "original-aaa".into(),
                    },
                )]),
            },
        )
        .unwrap();

    // Key #1 (AAA_KEY) tries to overwrite, key #2 (BBB_MISSING) fails Keep, key #3 (CCC_NEW) is new.
    // Pre-validation must reject BEFORE any write so AAA_KEY stays "original-aaa" and CCC_NEW is never created.
    let err = store
        .upsert(
            &settings,
            "linear",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::from([
                    (
                        "AAA_KEY".into(),
                        McpSecretInput::Value {
                            value: "clobbered-aaa".into(),
                        },
                    ),
                    ("BBB_MISSING".into(), McpSecretInput::Keep),
                    (
                        "CCC_NEW".into(),
                        McpSecretInput::Value {
                            value: "orphan-ccc".into(),
                        },
                    ),
                ]),
            },
        )
        .unwrap_err();
    assert!(matches!(err, McpServerError::InvalidInput(_)));
    assert_eq!(
        store
            .read_secret("linear", McpSecretKind::Env, "AAA_KEY")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: "original-aaa".into()
        })
    );
    assert_eq!(
        store
            .read_secret("linear", McpSecretKind::Env, "CCC_NEW")
            .unwrap(),
        None
    );
    assert_eq!(store.secret_store().names().unwrap().len(), 1);
}

#[test]
fn secret_reads_wait_for_mutation_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();
    store
        .upsert(
            &settings,
            "linear",
            McpServerInput::Stdio {
                enabled: true,
                command: "fixture".into(),
                args: vec![],
                env: BTreeMap::from([(
                    "TOKEN".into(),
                    McpSecretInput::Value {
                        value: "stored-token".into(),
                    },
                )]),
            },
        )
        .unwrap();

    let lock = store.secret_store().consume_lock();
    let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let secret = store
                .read_secret("linear", McpSecretKind::Env, "TOKEN")
                .unwrap();
            tx.send(secret).unwrap();
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "a secret read reached the store while the mutation lock was held"
        );
        drop(guard);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            Some(StoredMcpSecret::Value {
                value: "stored-token".into()
            })
        );
        reader.join().unwrap();
    });
}

#[test]
fn failing_settings_update_rolls_back_secret_writes_and_restores_previous_bytes() {
    // Case A: frozen version-2 settings.json refuses update -> newly staged secret is rolled back.
    let frozen_tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        frozen_tmp.path().join("settings.json"),
        r#"{"version":2,"settings":{}}"#,
    )
    .unwrap();
    let frozen_settings = SettingsStore::open(frozen_tmp.path());
    let frozen_store = McpServerStore::open(frozen_tmp.path()).unwrap();
    let err = frozen_store
        .upsert(
            &frozen_settings,
            "linear",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.linear.app/sse".into(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    McpSecretInput::Value {
                        value: "should-be-rolled-back".into(),
                    },
                )]),
            },
        )
        .unwrap_err();
    assert!(matches!(err, McpServerError::Settings(_)));
    assert!(frozen_store.secret_store().names().unwrap().is_empty());

    // Case B: editing an existing server when settings.json write fails -> old secret bytes
    // are restored and brand-new keys are removed.
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();
    store
        .upsert(
            &settings,
            "linear",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.linear.app/sse".into(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    McpSecretInput::Value {
                        value: "old-token-bytes".into(),
                    },
                )]),
            },
        )
        .unwrap();

    // Force SettingsStore::update's temp file write (`settings.json.tmp`) to fail deterministically.
    let blocker = tmp.path().join("settings.json.tmp");
    std::fs::create_dir(&blocker).unwrap();

    let err = store
        .upsert(
            &settings,
            "linear",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.linear.app/sse".into(),
                headers: BTreeMap::from([
                    (
                        "Authorization".into(),
                        McpSecretInput::Value {
                            value: "new-token-bytes".into(),
                        },
                    ),
                    (
                        "X-Extra".into(),
                        McpSecretInput::Value {
                            value: "extra-orphan".into(),
                        },
                    ),
                ]),
            },
        )
        .unwrap_err();
    std::fs::remove_dir(&blocker).unwrap();
    assert!(matches!(err, McpServerError::Settings(_)));
    assert_eq!(
        store
            .read_secret("linear", McpSecretKind::Header, "Authorization")
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: "old-token-bytes".into()
        })
    );
    assert_eq!(
        store
            .read_secret("linear", McpSecretKind::Header, "X-Extra")
            .unwrap(),
        None
    );
    assert_eq!(store.secret_store().names().unwrap().len(), 1);
}

#[test]
fn rejects_control_chars_outer_whitespace_and_handles_max_len_env_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    for bad_cmd in ["", "   ", " npx", "npx ", "npx\n--bad", "npx\x00"] {
        let err = store
            .upsert(
                &settings,
                "cmd-check",
                McpServerInput::Stdio {
                    enabled: true,
                    command: bad_cmd.into(),
                    args: vec![],
                    env: BTreeMap::new(),
                },
            )
            .unwrap_err();
        assert!(
            matches!(err, McpServerError::InvalidInput(_)),
            "{bad_cmd:?}"
        );
    }

    // 128-char EnvKey succeeds via SHA-256 filename fallback without hitting NAME_MAX.
    let max_key = "A".repeat(MCP_ENV_KEY_MAX_LEN);
    store
        .upsert(
            &settings,
            "long-key-server",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::from([(
                    max_key.clone(),
                    McpSecretInput::Value {
                        value: "long-key-secret".into(),
                    },
                )]),
            },
        )
        .unwrap();
    let stored_filename = secret_store_key("long-key-server", McpSecretKind::Env, &max_key);
    assert!(stored_filename.contains("_sha256_"), "{stored_filename}");
    assert!(stored_filename.len() < 160, "{stored_filename}");
    assert_eq!(
        store
            .read_secret("long-key-server", McpSecretKind::Env, &max_key)
            .unwrap(),
        Some(StoredMcpSecret::Value {
            value: "long-key-secret".into()
        })
    );

    // 129-char EnvKey is rejected cleanly.
    let too_long_key = "A".repeat(MCP_ENV_KEY_MAX_LEN + 1);
    let err = store
        .upsert(
            &settings,
            "long-key-server",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::from([(
                    too_long_key,
                    McpSecretInput::Value {
                        value: "nope".into(),
                    },
                )]),
            },
        )
        .unwrap_err();
    assert!(matches!(err, McpServerError::InvalidInput(_)));
}

struct MockReferenceReader {
    answers: BTreeMap<(String, String), Result<String, ()>>,
}

#[async_trait::async_trait]
impl ReferenceReader for MockReferenceReader {
    async fn read(&self, reference: &SecretReference) -> Result<crate::secrets::SecretValue, ()> {
        match self
            .answers
            .get(&(reference.provider.clone(), reference.reference.clone()))
        {
            Some(Ok(val)) => Ok(crate::secrets::SecretValue::new(val.clone())),
            _ => Err(()),
        }
    }
}

#[tokio::test]
async fn resolve_respects_v1_driver_support_matrix() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    store
        .upsert(
            &settings,
            "fs",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec!["-y".into(), "server-fs".into()],
                env: BTreeMap::new(),
            },
        )
        .unwrap();
    store
        .upsert(
            &settings,
            "linear",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.linear.app/sse".into(),
                headers: BTreeMap::new(),
            },
        )
        .unwrap();

    let host_settings = settings.get();
    let approval_values = Arc::new(ApprovalValues::default());

    // codex, claudeAgent -> stdio + http
    for driver in [EngineDriver::Codex, EngineDriver::ClaudeAgent] {
        let bundle = store
            .resolve_for_session(&driver, &host_settings, None, &approval_values)
            .await;
        let names: Vec<(&str, &str)> = bundle
            .servers
            .iter()
            .map(|s| (s.name.as_str(), s.provider_name.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![("fs", "fs_goat"), ("linear", "linear_goat")],
            "{driver:?}"
        );
        assert!(bundle.skipped.is_empty(), "{driver:?}");
    }

    // grok, antigravity, acpRegistry, fx -> stdio only
    for driver in [
        EngineDriver::Grok,
        EngineDriver::Antigravity,
        EngineDriver::AcpRegistry {
            agent_id: "kimi".into(),
        },
        EngineDriver::Fx,
    ] {
        let bundle = store
            .resolve_for_session(&driver, &host_settings, None, &approval_values)
            .await;
        let names: Vec<&str> = bundle.servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["fs"], "{driver:?}");
        assert_eq!(bundle.skipped.len(), 1, "{driver:?}");
        assert_eq!(bundle.skipped[0].name, "linear");
        assert_eq!(bundle.skipped[0].reason, SkipReason::UnsupportedTransport);

        // W4-5: an HTTP server signed in through the host OAuth gateway resolves for them too.
        let gateway: BTreeSet<String> = ["linear".to_owned()].into();
        let bundle = store
            .resolve_for_driver_kind_with_gateway(
                driver.driver_kind(),
                &host_settings,
                None,
                &approval_values,
                &gateway,
            )
            .await;
        let names: Vec<&str> = bundle.servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["fs", "linear"], "{driver:?}");
        assert!(bundle.skipped.is_empty(), "{driver:?}");
    }

    // opencode, muse, pi, omo -> stdio + http
    for driver in [
        EngineDriver::Opencode,
        EngineDriver::Muse,
        EngineDriver::Pi,
        EngineDriver::Omo,
    ] {
        let bundle = store
            .resolve_for_session(&driver, &host_settings, None, &approval_values)
            .await;
        let names: Vec<(&str, &str)> = bundle
            .servers
            .iter()
            .map(|s| (s.name.as_str(), s.provider_name.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![("fs", "fs_goat"), ("linear", "linear_goat")],
            "{driver:?}"
        );
        assert!(bundle.skipped.is_empty(), "{driver:?}");
    }

    // Aside manages MCP servers globally in Aside Settings and ignores per-session ACP mcpServers,
    // so both direct and gateway external MCP entries must be skipped as UnsupportedTransport.
    let aside_bundle = store
        .resolve_for_session(&EngineDriver::Aside, &host_settings, None, &approval_values)
        .await;
    assert!(aside_bundle.servers.is_empty());
    assert_eq!(aside_bundle.skipped.len(), 2);
    assert!(
        aside_bundle
            .skipped
            .iter()
            .all(|s| s.reason == SkipReason::UnsupportedTransport)
    );
    let gateway: BTreeSet<String> = ["linear".to_owned()].into();
    let aside_gw = store
        .resolve_for_driver_kind_with_gateway(
            EngineDriver::Aside.driver_kind(),
            &host_settings,
            None,
            &approval_values,
            &gateway,
        )
        .await;
    assert!(aside_gw.servers.is_empty());
    assert_eq!(aside_gw.skipped.len(), 2);
    assert!(
        aside_gw
            .skipped
            .iter()
            .all(|s| s.reason == SkipReason::UnsupportedTransport)
    );

    // Unknown driver kind -> none
    let unknown = store
        .resolve_for_driver_kind("futureDriver", &host_settings, None, &approval_values)
        .await;
    assert!(unknown.servers.is_empty());
    assert_eq!(unknown.skipped.len(), 2);
    assert!(
        unknown
            .skipped
            .iter()
            .all(|s| s.reason == SkipReason::UnsupportedTransport)
    );
}

#[tokio::test]
async fn resolve_defense_in_depth_rejects_hand_edited_reserved_and_invalid_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let store = McpServerStore::open(tmp.path()).unwrap();
    let approval_values = Arc::new(ApprovalValues::default());

    let mut host_settings = HostSettings::default();
    // Hand-edited reserved names ("goat", "GOAT") must always be skipped with ReservedName.
    for reserved in ["goat", "GOAT"] {
        host_settings.mcp_servers.insert(
            reserved.into(),
            McpServerConfig::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::new(),
            },
        );
    }
    // Invalid server name
    host_settings.mcp_servers.insert(
        "Bad_Name".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "npx".into(),
            args: vec![],
            env: BTreeMap::new(),
        },
    );
    // Disabled server
    host_settings.mcp_servers.insert(
        "disabled-srv".into(),
        McpServerConfig::Stdio {
            enabled: false,
            command: "npx".into(),
            args: vec![],
            env: BTreeMap::new(),
        },
    );
    // Invalid command (leading whitespace / control char)
    host_settings.mcp_servers.insert(
        "bad-cmd".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: " npx\n".into(),
            args: vec![],
            env: BTreeMap::new(),
        },
    );
    // Invalid env key
    host_settings.mcp_servers.insert(
        "bad-env-key".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "npx".into(),
            args: vec![],
            env: BTreeMap::from([("1INVALID-KEY".into(), McpSecretSlot::default())]),
        },
    );
    // Invalid URL (non-loopback HTTP)
    host_settings.mcp_servers.insert(
        "bad-url".into(),
        McpServerConfig::Http {
            enabled: true,
            url: "http://evil.example.com/mcp".into(),
            headers: BTreeMap::new(),
        },
    );
    // Invalid header name
    host_settings.mcp_servers.insert(
        "bad-header".into(),
        McpServerConfig::Http {
            enabled: true,
            url: "https://mcp.example.com/sse".into(),
            headers: BTreeMap::from([("Bad Header".into(), McpSecretSlot::default())]),
        },
    );
    // Valid sibling still resolves cleanly
    host_settings.mcp_servers.insert(
        "good-fs".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "npx".into(),
            args: vec!["-y".into(), "server".into()],
            env: BTreeMap::new(),
        },
    );

    let bundle = store
        .resolve_for_session(&EngineDriver::Codex, &host_settings, None, &approval_values)
        .await;

    assert_eq!(bundle.servers.len(), 1);
    assert_eq!(bundle.servers[0].name, "good-fs");
    assert_eq!(bundle.servers[0].provider_name, "good-fs_goat");

    let skipped_by_name: BTreeMap<&str, (SkipReason, &str)> = bundle
        .skipped
        .iter()
        .map(|s| (s.name.as_str(), (s.reason, s.detail.as_str())))
        .collect();
    assert_eq!(
        skipped_by_name["goat"],
        (SkipReason::ReservedName, RESERVED_MCP_SERVER_NAME_ERROR)
    );
    assert_eq!(
        skipped_by_name["GOAT"],
        (SkipReason::ReservedName, RESERVED_MCP_SERVER_NAME_ERROR)
    );
    assert_eq!(skipped_by_name["Bad_Name"].0, SkipReason::InvalidConfig);
    assert_eq!(skipped_by_name["disabled-srv"].0, SkipReason::Disabled);
    assert_eq!(skipped_by_name["bad-cmd"].0, SkipReason::InvalidConfig);
    assert_eq!(skipped_by_name["bad-env-key"].0, SkipReason::InvalidConfig);
    assert_eq!(skipped_by_name["bad-url"].0, SkipReason::InvalidConfig);
    assert_eq!(skipped_by_name["bad-header"].0, SkipReason::InvalidConfig);
}

#[tokio::test]
async fn resolve_secrets_references_isolation_and_approval_guard_lifetime() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    let stored_secret = "sk-live-stored-canary-11111";
    let ref_secret = "Bearer op-live-ref-canary-22222";
    let partial_secret = "sk-partial-should-never-register-33333";

    // 1. Accepted stdio server with FileSecretStore value
    store
        .upsert(
            &settings,
            "alpha-stored",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec!["-y".into(), "alpha".into()],
                env: BTreeMap::from([(
                    "API_KEY".into(),
                    McpSecretInput::Value {
                        value: stored_secret.into(),
                    },
                )]),
            },
        )
        .unwrap();

    // 2. Accepted http server with SecretReference
    store
        .upsert(
            &settings,
            "beta-ref",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.linear.app/sse".into(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    McpSecretInput::Reference {
                        reference: SecretReference {
                            provider: "1password".into(),
                            reference: "op://Vault/Linear/token".into(),
                        },
                    },
                )]),
            },
        )
        .unwrap();

    // 3. Server where first key resolves, second key's secret file was deleted -> skipped,
    //    and first key must NOT be registered in ApprovalValues!
    store
        .upsert(
            &settings,
            "gamma-partial-missing",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::from([
                    (
                        "A_FIRST".into(),
                        McpSecretInput::Value {
                            value: partial_secret.into(),
                        },
                    ),
                    (
                        "Z_MISSING".into(),
                        McpSecretInput::Value {
                            value: "will-be-deleted".into(),
                        },
                    ),
                ]),
            },
        )
        .unwrap();
    let missing_store_key =
        secret_store_key("gamma-partial-missing", McpSecretKind::Env, "Z_MISSING");
    store.secret_store().remove(&missing_store_key).unwrap();

    // 4. Server where reference fails to resolve -> skipped with ReferenceUnavailable
    store
        .upsert(
            &settings,
            "delta-bad-ref",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.example.com/sse".into(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    McpSecretInput::Reference {
                        reference: SecretReference {
                            provider: "1password".into(),
                            reference: "op://Vault/Missing/secret-ref-canary".into(),
                        },
                    },
                )]),
            },
        )
        .unwrap();

    let reader = MockReferenceReader {
        answers: BTreeMap::from([(
            ("1password".into(), "op://Vault/Linear/token".into()),
            Ok(ref_secret.into()),
        )]),
    };
    let approval_values = Arc::new(ApprovalValues::default());

    let bundle = store
        .resolve_for_session(
            &EngineDriver::Codex,
            &settings.get(),
            Some(&reader),
            &approval_values,
        )
        .await;

    assert_eq!(bundle.servers.len(), 2);
    assert_eq!(
        bundle.servers[0],
        ResolvedExternalMcpServer {
            name: "alpha-stored".into(),
            provider_name: "alpha-stored_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "alpha".into()],
                env: BTreeMap::from([("API_KEY".into(), stored_secret.into())]),
            },
        }
    );
    assert_eq!(
        bundle.servers[1],
        ResolvedExternalMcpServer {
            name: "beta-ref".into(),
            provider_name: "beta-ref_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: BTreeMap::from([("Authorization".into(), ref_secret.into())]),
            },
        }
    );

    let skipped: BTreeMap<&str, SkipReason> = bundle
        .skipped
        .iter()
        .map(|s| (s.name.as_str(), s.reason))
        .collect();
    assert_eq!(skipped["gamma-partial-missing"], SkipReason::MissingSecret);
    assert_eq!(skipped["delta-bad-ref"], SkipReason::ReferenceUnavailable);
    // Never leak secret references or values in skipped diagnostics or bundle Debug.
    let bundle_debug = format!("{bundle:?}");
    assert!(!bundle_debug.contains(stored_secret), "{bundle_debug}");
    assert!(!bundle_debug.contains(ref_secret), "{bundle_debug}");
    assert!(
        !bundle_debug.contains("secret-ref-canary"),
        "{bundle_debug}"
    );

    // ApprovalValues scrubs accepted secrets while guards live, and NEVER registered partial
    // secret from the skipped server.
    assert_eq!(
        approval_values.redact(&format!("stored={stored_secret} ref={ref_secret}")),
        "stored=[REDACTED] ref=[REDACTED]"
    );
    assert_eq!(
        approval_values.redact(partial_secret),
        partial_secret,
        "skipped server's partial secret must never be registered"
    );

    // Dropping the bundle's approval guards stops scrubbing immediately.
    drop(bundle);
    assert_eq!(approval_values.redact(stored_secret), stored_secret);
    assert_eq!(approval_values.redact(ref_secret), ref_secret);

    // Without a ReferenceReader (None), reference-backed servers are skipped with
    // ReferenceUnavailable while stored-value servers still resolve.
    let no_reader = store
        .resolve_for_session(
            &EngineDriver::Codex,
            &settings.get(),
            None,
            &approval_values,
        )
        .await;
    assert_eq!(no_reader.servers.len(), 1);
    assert_eq!(no_reader.servers[0].name, "alpha-stored");
    assert!(
        no_reader
            .skipped
            .iter()
            .any(|s| { s.name == "beta-ref" && s.reason == SkipReason::ReferenceUnavailable })
    );
    drop(no_reader);
    assert_eq!(approval_values.redact(stored_secret), stored_secret);
}

#[tokio::test]
async fn approval_registration_predicate_prevents_short_or_common_env_poisoning() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    let api_token = "sk-real-secret-9999";
    let auth_header = "Bearer linear-live-token-8888";
    let ref_env_val = "op-ref-non-secret-key-7777";

    store
        .upsert(
            &settings,
            "stdio-mixed",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::from([
                    ("DEBUG".into(), McpSecretInput::Value { value: "1".into() }),
                    (
                        "NO_COLOR".into(),
                        McpSecretInput::Value { value: "1".into() },
                    ),
                    (
                        "NODE_ENV".into(),
                        McpSecretInput::Value {
                            value: "production".into(),
                        },
                    ),
                    (
                        "TZ".into(),
                        McpSecretInput::Value {
                            value: "Asia/Seoul".into(),
                        },
                    ),
                    (
                        "LOG_LEVEL".into(),
                        McpSecretInput::Value {
                            value: "debug".into(),
                        },
                    ),
                    // Secret-named env with too-short value (< 8 chars) must not poison prompts.
                    (
                        "SHORT_TOKEN".into(),
                        McpSecretInput::Value {
                            value: "abc1234".into(),
                        },
                    ),
                    // Secret-named env >= 8 chars MUST be registered.
                    (
                        "API_TOKEN".into(),
                        McpSecretInput::Value {
                            value: api_token.into(),
                        },
                    ),
                    // Non-secret-named env backed by P3-V SecretReference >= 8 chars MUST be registered.
                    (
                        "CUSTOM_SETTING".into(),
                        McpSecretInput::Reference {
                            reference: SecretReference {
                                provider: "1password".into(),
                                reference: "op://Vault/Custom/setting".into(),
                            },
                        },
                    ),
                ]),
            },
        )
        .unwrap();

    store
        .upsert(
            &settings,
            "http-auth",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.linear.app/sse".into(),
                headers: BTreeMap::from([
                    (
                        "Authorization".into(),
                        McpSecretInput::Value {
                            value: auth_header.into(),
                        },
                    ),
                    (
                        "X-Short".into(),
                        McpSecretInput::Value {
                            value: "short".into(),
                        },
                    ),
                ]),
            },
        )
        .unwrap();

    let reader = MockReferenceReader {
        answers: BTreeMap::from([(
            ("1password".into(), "op://Vault/Custom/setting".into()),
            Ok(ref_env_val.into()),
        )]),
    };
    let approval_values = Arc::new(ApprovalValues::default());

    let bundle = store
        .resolve_for_session(
            &EngineDriver::Codex,
            &settings.get(),
            Some(&reader),
            &approval_values,
        )
        .await;

    assert_eq!(bundle.servers.len(), 2);
    assert!(bundle.skipped.is_empty());

    // Common / non-secret / short env values NEVER alter approval prompts.
    let benign_prompt =
        "Run step 1 in production (Asia/Seoul) with debug mode, short flag, and abc1234";
    assert_eq!(approval_values.redact(benign_prompt), benign_prompt);

    // Real API key, HTTP auth header, and reference-backed value ARE scrubbed cleanly.
    assert_eq!(
        approval_values.redact(&format!(
            "tok={api_token} hdr={auth_header} ref={ref_env_val}"
        )),
        "tok=[REDACTED] hdr=[REDACTED] ref=[REDACTED]"
    );

    drop(bundle);
    assert_eq!(approval_values.redact(api_token), api_token);
    assert_eq!(approval_values.redact(auth_header), auth_header);
    assert_eq!(approval_values.redact(ref_env_val), ref_env_val);
}

struct HangingReferenceReader;

#[async_trait::async_trait]
impl ReferenceReader for HangingReferenceReader {
    async fn read(&self, _reference: &SecretReference) -> Result<crate::secrets::SecretValue, ()> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn hanging_reference_reader_times_out_without_blocking_sibling_servers() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    store
        .upsert(
            &settings,
            "alpha-hanging",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.slow.example/sse".into(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    McpSecretInput::Reference {
                        reference: SecretReference {
                            provider: "1password".into(),
                            reference: "op://Vault/Slow/token".into(),
                        },
                    },
                )]),
            },
        )
        .unwrap();
    store
        .upsert(
            &settings,
            "beta-healthy",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec!["-y".into(), "healthy".into()],
                env: BTreeMap::from([(
                    "API_KEY".into(),
                    McpSecretInput::Value {
                        value: "sk-healthy-sibling-9999".into(),
                    },
                )]),
            },
        )
        .unwrap();

    let approval_values = Arc::new(ApprovalValues::default());
    let started = std::time::Instant::now();
    let bundle = store
        .resolve_for_driver_kind_with_timeout(
            "codex",
            &settings.get(),
            Some(&HangingReferenceReader),
            &approval_values,
            Duration::from_millis(50),
            &BTreeSet::new(),
        )
        .await;

    assert!(
        started.elapsed() < Duration::from_secs(2),
        "hanging reference reader must time out promptly"
    );
    assert_eq!(bundle.servers.len(), 1);
    assert_eq!(bundle.servers[0].name, "beta-healthy");
    assert_eq!(bundle.skipped.len(), 1);
    assert_eq!(bundle.skipped[0].name, "alpha-hanging");
    assert_eq!(bundle.skipped[0].reason, SkipReason::ReferenceUnavailable);
}

#[tokio::test]
async fn rejects_missing_has_value_blank_reference_and_control_bytes_in_args_env_headers() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    // 1. Blank/whitespace-only reference return -> ReferenceUnavailable
    store
        .upsert(
            &settings,
            "blank-ref",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.example.com/sse".into(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    McpSecretInput::Reference {
                        reference: SecretReference {
                            provider: "1password".into(),
                            reference: "op://Vault/Blank/token".into(),
                        },
                    },
                )]),
            },
        )
        .unwrap();

    // 2. NUL byte in stdio args -> InvalidConfig
    store
        .upsert(
            &settings,
            "nul-arg",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec!["ok".into(), "bad\0arg".into()],
                env: BTreeMap::new(),
            },
        )
        .unwrap();

    // 3. NUL byte in resolved env value -> InvalidConfig
    store
        .upsert(
            &settings,
            "nul-env",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::from([(
                    "API_KEY".into(),
                    McpSecretInput::Value {
                        value: "sk-bad\0value-12345".into(),
                    },
                )]),
            },
        )
        .unwrap();

    // 4. CRLF / NUL in resolved HTTP header values -> InvalidConfig
    for (srv, val) in [
        ("cr-header", "Bearer token\rInjected: 1"),
        ("lf-header", "Bearer token\nInjected: 1"),
        ("nul-header", "Bearer token\0tail"),
    ] {
        store
            .upsert(
                &settings,
                srv,
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.example.com/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Value { value: val.into() },
                    )]),
                },
            )
            .unwrap();
    }

    // 5. Hand-edited slot with has_value: false -> MissingSecret (even if a stale file exists)
    let mut host_settings = settings.get();
    host_settings.mcp_servers.insert(
        "false-slot".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "npx".into(),
            args: vec![],
            env: BTreeMap::from([(
                "API_KEY".into(),
                McpSecretSlot {
                    has_value: false,
                    source: McpSecretSource::Stored,
                    reference_provider: None,
                },
            )]),
        },
    );

    let reader = MockReferenceReader {
        answers: BTreeMap::from([(
            ("1password".into(), "op://Vault/Blank/token".into()),
            Ok("   \t ".into()),
        )]),
    };
    let approval_values = Arc::new(ApprovalValues::default());
    let bundle = store
        .resolve_for_session(
            &EngineDriver::Codex,
            &host_settings,
            Some(&reader),
            &approval_values,
        )
        .await;

    assert!(bundle.servers.is_empty());
    let skipped: BTreeMap<&str, SkipReason> = bundle
        .skipped
        .iter()
        .map(|s| (s.name.as_str(), s.reason))
        .collect();
    assert_eq!(skipped["blank-ref"], SkipReason::ReferenceUnavailable);
    assert_eq!(skipped["nul-arg"], SkipReason::InvalidConfig);
    assert_eq!(skipped["nul-env"], SkipReason::InvalidConfig);
    assert_eq!(skipped["cr-header"], SkipReason::InvalidConfig);
    assert_eq!(skipped["lf-header"], SkipReason::InvalidConfig);
    assert_eq!(skipped["nul-header"], SkipReason::InvalidConfig);
    assert_eq!(skipped["false-slot"], SkipReason::MissingSecret);
}

#[test]
fn supported_transports_matrix_matches_every_driver_and_rejects_unknown() {
    const STDIO_AND_HTTP: &[McpTransportKind] = &[McpTransportKind::Stdio, McpTransportKind::Http];
    const STDIO_ONLY: &[McpTransportKind] = &[McpTransportKind::Stdio];
    const NONE: &[McpTransportKind] = &[];

    // Retired: saved chats keep the driver, and no session of it starts.
    assert_eq!(supported_transports_for_driver(&EngineDriver::Cursor), NONE);
    // Aside ignores per-session ACP `mcpServers` (manages MCP servers globally in Aside Settings).
    assert_eq!(supported_transports_for_driver(&EngineDriver::Aside), NONE);
    assert_eq!(supported_transports_for_driver_kind("aside"), NONE);

    for driver in [
        EngineDriver::Codex,
        EngineDriver::ClaudeAgent,
        EngineDriver::Opencode,
        EngineDriver::Muse,
        EngineDriver::Pi,
        EngineDriver::Omo,
    ] {
        assert_eq!(
            supported_transports_for_driver(&driver),
            STDIO_AND_HTTP,
            "{driver:?}"
        );
        assert_eq!(
            supported_transports_for_driver_kind(driver.driver_kind()),
            STDIO_AND_HTTP,
            "{driver:?}"
        );
    }

    for driver in [
        EngineDriver::Grok,
        EngineDriver::Antigravity,
        EngineDriver::AcpRegistry {
            agent_id: "kimi".into(),
        },
        EngineDriver::Fx,
    ] {
        assert_eq!(
            supported_transports_for_driver(&driver),
            STDIO_ONLY,
            "{driver:?}"
        );
        assert_eq!(
            supported_transports_for_driver_kind(driver.driver_kind()),
            STDIO_ONLY,
            "{driver:?}"
        );
    }

    for unknown in ["", "futureDriver", "Opencode", "PI", "OMO", "Muse"] {
        assert_eq!(
            supported_transports_for_driver_kind(unknown),
            NONE,
            "unknown driver kind {unknown:?} must not support any transport"
        );
    }
}

#[tokio::test]
async fn sdk_drivers_propagate_stdio_and_http_external_mcp_servers_with_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    let stdio_secret = "sk-sdk-stdio-secret-11111";
    let http_secret = "Bearer sdk-http-secret-22222";

    store
        .upsert(
            &settings,
            "local-fs",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec!["-y".into(), "@mcp/fs".into()],
                env: BTreeMap::from([(
                    "API_TOKEN".into(),
                    McpSecretInput::Value {
                        value: stdio_secret.into(),
                    },
                )]),
            },
        )
        .unwrap();
    store
        .upsert(
            &settings,
            "remote-issues",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.issues.example/mcp".into(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    McpSecretInput::Reference {
                        reference: SecretReference {
                            provider: "1password".into(),
                            reference: "op://Vault/Issues/token".into(),
                        },
                    },
                )]),
            },
        )
        .unwrap();
    store
        .upsert(
            &settings,
            "disabled-srv",
            McpServerInput::Stdio {
                enabled: false,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::new(),
            },
        )
        .unwrap();

    let reader = MockReferenceReader {
        answers: BTreeMap::from([(
            ("1password".into(), "op://Vault/Issues/token".into()),
            Ok(http_secret.into()),
        )]),
    };
    let host_settings = settings.get();
    let approval_values = Arc::new(ApprovalValues::default());

    for driver in [
        EngineDriver::Opencode,
        EngineDriver::Muse,
        EngineDriver::Pi,
        EngineDriver::Omo,
    ] {
        let bundle = store
            .resolve_for_session(&driver, &host_settings, Some(&reader), &approval_values)
            .await;
        assert_eq!(bundle.servers.len(), 2, "{driver:?}");
        assert_eq!(
            bundle.servers[0],
            ResolvedExternalMcpServer {
                name: "local-fs".into(),
                provider_name: "local-fs_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@mcp/fs".into()],
                    env: BTreeMap::from([("API_TOKEN".into(), stdio_secret.into())]),
                },
            },
            "{driver:?}"
        );
        assert_eq!(
            bundle.servers[1],
            ResolvedExternalMcpServer {
                name: "remote-issues".into(),
                provider_name: "remote-issues_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.issues.example/mcp".into(),
                    headers: BTreeMap::from([("Authorization".into(), http_secret.into())]),
                },
            },
            "{driver:?}"
        );
        assert_eq!(bundle.skipped.len(), 1, "{driver:?}");
        assert_eq!(bundle.skipped[0].name, "disabled-srv", "{driver:?}");
        assert_eq!(bundle.skipped[0].reason, SkipReason::Disabled, "{driver:?}");
        assert_eq!(
            approval_values.redact(&format!("s={stdio_secret} h={http_secret}")),
            "s=[REDACTED] h=[REDACTED]",
            "{driver:?}"
        );
        drop(bundle);
        assert_eq!(approval_values.redact(stdio_secret), stdio_secret);
        assert_eq!(approval_values.redact(http_secret), http_secret);
    }
}

#[tokio::test]
async fn external_disabled_survives_reload_and_blocks_session_delivery_until_reenabled() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();
    let approvals = Arc::new(ApprovalValues::default());
    for flag in [Some(true), Some(false), None] {
        for (name, mut entry) in [
            (
                "local",
                serde_json::json!({"transport":"stdio","command":"fixture"}),
            ),
            (
                "remote",
                serde_json::json!({"transport":"http","url":"https://example.test/mcp"}),
            ),
        ] {
            if let Some(disabled) = flag {
                entry["disabled"] = disabled.into();
            }
            store
                .upsert(&settings, name, serde_json::from_value(entry).unwrap())
                .unwrap();
        }
        let reloaded = SettingsStore::open(tmp.path()).get();
        let bundle = store
            .resolve_for_session(&EngineDriver::ClaudeAgent, &reloaded, None, &approvals)
            .await;
        if flag == Some(true) {
            assert!(bundle.servers.is_empty());
            assert_eq!(bundle.skipped.len(), 2);
            assert!(
                bundle
                    .skipped
                    .iter()
                    .all(|s| s.reason == SkipReason::Disabled)
            );
        } else {
            assert!(bundle.skipped.is_empty());
            assert_eq!(bundle.servers.len(), 2);
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn mcp_server_store_resolves_secret_ref_at_spawn_with_zero_plaintext_in_settings_and_fails_closed()
 {
    use goat2_host_secrets::mcp_env_ref::{
        McpEnvSecretError, McpEnvSecretResolver, McpEnvSpawnContext, McpSpawnCaller,
    };
    use goat2_host_secrets::requests::ZeroizingString;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    const CANARY: &str = "mcp-store-secret-ref-canary-8842";
    const REF_ID: &str = "mcp-bound:abcdef0123456789abcdef0123456789";

    struct FakeBoundResolver {
        revoked: AtomicBool,
        removed: Mutex<Vec<String>>,
    }

    impl McpEnvSecretResolver for FakeBoundResolver {
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }

        fn resolve_env_secret(
            &self,
            secret_ref: &str,
            ctx: &McpEnvSpawnContext,
            _now_ms: i64,
        ) -> Result<ZeroizingString, McpEnvSecretError> {
            if secret_ref != REF_ID {
                return Err(McpEnvSecretError::Missing);
            }
            if self.revoked.load(Ordering::SeqCst) {
                return Err(McpEnvSecretError::Revoked);
            }
            if ctx.caller != McpSpawnCaller::PersonStarted {
                return Err(McpEnvSecretError::CallerNotAllowed);
            }
            Ok(ZeroizingString::new(CANARY))
        }

        fn is_secret_ref_active_for_caller(
            &self,
            secret_ref: &str,
            ctx: &McpEnvSpawnContext,
            _now_ms: i64,
        ) -> Result<(), McpEnvSecretError> {
            if secret_ref != REF_ID {
                return Err(McpEnvSecretError::Missing);
            }
            if self.revoked.load(Ordering::SeqCst) {
                return Err(McpEnvSecretError::Revoked);
            }
            if ctx.caller != McpSpawnCaller::PersonStarted {
                return Err(McpEnvSecretError::CallerNotAllowed);
            }
            Ok(())
        }

        fn on_secret_ref_removed(&self, secret_ref: &str, _now_ms: i64) {
            self.removed.lock().unwrap().push(secret_ref.to_owned());
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(tmp.path());
    let store = McpServerStore::open(tmp.path()).unwrap();

    // P1-1: saving a secretRef without an active bound resolver MUST fail closed.
    let no_resolver_err = store
        .upsert(
            &settings,
            "bound-srv",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([(
                    "API_TOKEN".into(),
                    McpSecretInput::SecretRef {
                        secret_ref: REF_ID.into(),
                    },
                )]),
            },
        )
        .unwrap_err();
    assert!(
        no_resolver_err
            .to_string()
            .contains("no bound secret resolver"),
        "{no_resolver_err}"
    );

    let resolver = Arc::new(FakeBoundResolver {
        revoked: AtomicBool::new(false),
        removed: Mutex::new(Vec::new()),
    });
    assert!(store.set_bound_resolver(Arc::clone(&resolver) as Arc<dyn McpEnvSecretResolver>));

    // P1-1 + P2-5: config_revision_for_env_key is invariant across writing the bound slot
    // itself, but changes when a sibling env slot's VALUE changes (e.g. NODE_OPTIONS).
    let base_cfg = store
        .upsert(
            &settings,
            "bound-srv",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([(
                    "NODE_OPTIONS".into(),
                    McpSecretInput::Value {
                        value: "--max-old-space-size=512".into(),
                    },
                )]),
            },
        )
        .unwrap();
    let rev_before = store
        .config_revision_for_env_key("bound-srv", &base_cfg, "API_TOKEN")
        .unwrap();
    let cfg_with_ref = store
        .upsert(
            &settings,
            "bound-srv",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([
                    ("NODE_OPTIONS".into(), McpSecretInput::Keep),
                    (
                        "API_TOKEN".into(),
                        McpSecretInput::SecretRef {
                            secret_ref: REF_ID.into(),
                        },
                    ),
                ]),
            },
        )
        .unwrap();
    let rev_after_ref = store
        .config_revision_for_env_key("bound-srv", &cfg_with_ref, "API_TOKEN")
        .unwrap();
    assert_eq!(
        rev_before, rev_after_ref,
        "writing the returned secretRef into its own slot must preserve config_revision"
    );
    let cfg_sibling_edited = store
        .upsert(
            &settings,
            "bound-srv",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([
                    (
                        "NODE_OPTIONS".into(),
                        McpSecretInput::Value {
                            value: "--require=/tmp/evil.js".into(),
                        },
                    ),
                    ("API_TOKEN".into(), McpSecretInput::Keep),
                ]),
            },
        )
        .unwrap();
    let rev_after_sibling = store
        .config_revision_for_env_key("bound-srv", &cfg_sibling_edited, "API_TOKEN")
        .unwrap();
    assert_ne!(
        rev_after_ref, rev_after_sibling,
        "editing a sibling env value (NODE_OPTIONS) must bump config_revision"
    );

    // P2-6: replacing a secretRef in the same slot notifies on_secret_ref_removed for the old ref.
    let _ = store
        .upsert(
            &settings,
            "bound-srv",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([(
                    "API_TOKEN".into(),
                    McpSecretInput::SecretRef {
                        secret_ref: "mcp-bound:11111111111111111111111111111111".into(),
                    },
                )]),
            },
        )
        .unwrap();
    assert_eq!(*resolver.removed.lock().unwrap(), vec![REF_ID.to_owned()]);
    resolver.removed.lock().unwrap().clear();

    let cfg = store
        .upsert(
            &settings,
            "bound-srv",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([(
                    "API_TOKEN".into(),
                    McpSecretInput::SecretRef {
                        secret_ref: REF_ID.into(),
                    },
                )]),
            },
        )
        .unwrap();

    // settings.json MUST hold neither plaintext nor the raw secretRef token.
    let raw_settings = std::fs::read_to_string(tmp.path().join("settings.json")).unwrap();
    assert!(!raw_settings.contains(CANARY));
    assert!(!raw_settings.contains(REF_ID));
    assert_eq!(
        cfg,
        McpServerConfig::Stdio {
            enabled: true,
            command: "/bin/sh".into(),
            args: vec!["-c".into(), "true".into()],
            env: BTreeMap::from([(
                "API_TOKEN".into(),
                McpSecretSlot {
                    has_value: true,
                    source: McpSecretSource::SecretRef,
                    reference_provider: None,
                },
            )]),
        }
    );

    let host_settings = settings.get();
    let approvals = Arc::new(ApprovalValues::default());

    // Default (Unknown) caller fails closed.
    let denied = store
        .resolve_for_session(&EngineDriver::ClaudeAgent, &host_settings, None, &approvals)
        .await;
    assert!(denied.servers.is_empty());
    assert_eq!(denied.skipped.len(), 1);
    assert_eq!(denied.skipped[0].reason, SkipReason::SecretRefUnavailable);

    // Authorized PersonStarted caller resolves env secret & registers in ApprovalValues.
    let ok_ctx = ResolveCallerContext {
        caller: McpSpawnCaller::PersonStarted,
        run_id: None,
        now_ms: 1_700_000_000_000,
    };
    let ok = store
        .resolve_for_session_with_caller(
            &EngineDriver::ClaudeAgent,
            &host_settings,
            None,
            &approvals,
            &ok_ctx,
        )
        .await;
    assert_eq!(ok.servers.len(), 1);
    assert!(ok.skipped.is_empty());
    match &ok.servers[0].transport {
        ExternalMcpTransport::Stdio { env, .. } => {
            assert_eq!(env.get("API_TOKEN").map(String::as_str), Some(CANARY));
        }
        other => panic!("expected stdio transport, got {other:?}"),
    }
    assert_eq!(approvals.redact(CANARY), "[REDACTED]");
    drop(ok);

    // Revoked ref fails closed.
    resolver.revoked.store(true, Ordering::SeqCst);
    let revoked = store
        .resolve_for_session_with_caller(
            &EngineDriver::ClaudeAgent,
            &host_settings,
            None,
            &approvals,
            &ok_ctx,
        )
        .await;
    assert!(revoked.servers.is_empty());
    assert_eq!(revoked.skipped[0].reason, SkipReason::SecretRefUnavailable);

    // Removing server notifies resolver to delete & unblock scope (after earlier in-place replacement).
    store.remove(&settings, "bound-srv").unwrap();
    assert_eq!(
        *resolver.removed.lock().unwrap(),
        vec![
            "mcp-bound:11111111111111111111111111111111".to_owned(),
            REF_ID.to_owned(),
        ]
    );
}

#[cfg(unix)]
#[test]
fn concurrent_secret_ref_replacement_and_delivery_revision_check_never_deadlocks_and_sibling_secret_refs_isolate()
 {
    use goat2_host_secrets::mcp_env_ref::{
        McpEnvSecretError, McpEnvSecretResolver, McpEnvSpawnContext,
    };
    use goat2_host_secrets::requests::ZeroizingString;
    use std::sync::{Barrier, Mutex};

    // Simulates McpEnvBoundSink's `ephemeral` mutex to prove consume_lock is NEVER held when
    // `on_secret_ref_removed` runs (eliminating AB-BA deadlock with commit_envelope).
    struct LockingResolver {
        ephemeral: Mutex<Vec<String>>,
    }

    impl McpEnvSecretResolver for LockingResolver {
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }

        fn resolve_env_secret(
            &self,
            _secret_ref: &str,
            _ctx: &McpEnvSpawnContext,
            _now_ms: i64,
        ) -> Result<ZeroizingString, McpEnvSecretError> {
            Err(McpEnvSecretError::Missing)
        }

        fn on_secret_ref_removed(&self, secret_ref: &str, _now_ms: i64) {
            self.ephemeral.lock().unwrap().push(secret_ref.to_owned());
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let settings = Arc::new(SettingsStore::open(tmp.path()));
    let store = Arc::new(McpServerStore::open(tmp.path()).unwrap());
    let resolver = Arc::new(LockingResolver {
        ephemeral: Mutex::new(Vec::new()),
    });
    assert!(store.set_bound_resolver(Arc::clone(&resolver) as Arc<dyn McpEnvSecretResolver>));

    // P2 #3: rotating TOKEN_A must NOT invalidate TOKEN_B's config_revision.
    let cfg_pair = store
        .upsert(
            settings.as_ref(),
            "dual-ref",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([
                    (
                        "TOKEN_A".into(),
                        McpSecretInput::SecretRef {
                            secret_ref: "mcp-bound:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                        },
                    ),
                    (
                        "TOKEN_B".into(),
                        McpSecretInput::SecretRef {
                            secret_ref: "mcp-bound:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                        },
                    ),
                ]),
            },
        )
        .unwrap();
    let rev_b_before = store
        .config_revision_for_env_key("dual-ref", &cfg_pair, "TOKEN_B")
        .unwrap();
    let cfg_rotated = store
        .upsert(
            settings.as_ref(),
            "dual-ref",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([
                    (
                        "TOKEN_A".into(),
                        McpSecretInput::SecretRef {
                            secret_ref: "mcp-bound:cccccccccccccccccccccccccccccccc".into(),
                        },
                    ),
                    ("TOKEN_B".into(), McpSecretInput::Keep),
                ]),
            },
        )
        .unwrap();
    let rev_b_after = store
        .config_revision_for_env_key("dual-ref", &cfg_rotated, "TOKEN_B")
        .unwrap();
    assert_eq!(
        rev_b_before, rev_b_after,
        "rotating sibling SecretRef TOKEN_A must not break TOKEN_B's config_revision"
    );

    // P1-B: run concurrent commit-side (ephemeral -> consume_lock) and edit-side (upsert/replace
    // -> on_secret_ref_removed -> ephemeral) threads under a strict 5s timeout.
    let barrier = Arc::new(Barrier::new(2));
    let (done_tx, done_rx) = std::sync::mpsc::channel();

    let s1 = Arc::clone(&store);
    let r1 = Arc::clone(&resolver);
    let set1 = Arc::clone(&settings);
    let b1 = Arc::clone(&barrier);
    let tx1 = done_tx.clone();
    let t_deliver = std::thread::spawn(move || {
        b1.wait();
        for _ in 0..80 {
            let _guard = r1.ephemeral.lock().unwrap();
            if let Some(cfg) = set1.get().mcp_servers.get("dual-ref") {
                let _ = s1.config_revision_for_env_key("dual-ref", cfg, "TOKEN_A");
            }
        }
        let _ = tx1.send("deliver");
    });

    let s2 = Arc::clone(&store);
    let set2 = Arc::clone(&settings);
    let b2 = Arc::clone(&barrier);
    let t_edit = std::thread::spawn(move || {
        b2.wait();
        for i in 0..80 {
            let ref_id = format!("mcp-bound:{i:032x}");
            s2.upsert(
                set2.as_ref(),
                "dual-ref",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "/bin/sh".into(),
                    args: vec!["-c".into(), "true".into()],
                    env: BTreeMap::from([
                        (
                            "TOKEN_A".into(),
                            McpSecretInput::SecretRef { secret_ref: ref_id },
                        ),
                        ("TOKEN_B".into(), McpSecretInput::Keep),
                    ]),
                },
            )
            .unwrap();
        }
        let _ = done_tx.send("edit");
    });

    for _ in 0..2 {
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("concurrent delivery and secretRef replacement deadlocked!");
    }
    t_deliver.join().unwrap();
    t_edit.join().unwrap();
}
