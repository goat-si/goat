use goat2_contracts::{
    HostSecret, SecretMetadataPatch, SecretScope, VaultAgentAccessPolicy as Access,
    VaultAgentAccessPolicyKnown as AccessKnown,
};

use super::super::items::{VaultItem, VaultPayload};
use super::super::*;
use super::*;

fn open(dir: &tempfile::TempDir) -> ManagedSecretsVault {
    let key = VaultBackend::EnvKey(HostSecret::new([7; 32]));
    ManagedSecretsVault::open_with_backend(dir.path(), crate::system_clock(), key).unwrap()
}

fn no_abort() -> Result<(), &'static str> {
    Ok(())
}

#[test]
fn sealed_never_share_and_unverifiable_records_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let vault = open(&dir);
    let never = vault
        .create_item(
            SecretScope::Global,
            None,
            VaultItem {
                name: "PRIVATE_KEY".into(),
                domain: Some("api.example".into()),
                access: Some(Access::NeverShare),
                payload: VaultPayload::Secret("private-canary-value".into()),
            },
        )
        .unwrap();
    let missing_file = vault
        .create(CreateManagedSecretInput {
            name: "BROKEN_KEY".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: "broken-canary-value".into(),
        })
        .unwrap();

    // Strip display metadata from managed-secrets.json and remove BROKEN_KEY's sealed record.
    let index_path = dir.path().join(INDEX_FILENAME);
    let mut index: serde_json::Value =
        serde_json::from_slice(&fs::read(&index_path).unwrap()).unwrap();
    for entry in index["entries"].as_array_mut().unwrap() {
        entry.as_object_mut().unwrap().remove("vault");
    }
    fs::write(&index_path, index.to_string()).unwrap();
    fs::remove_file(
        dir.path()
            .join(format!("{VALUE_KEY_PREFIX}{}.vault", missing_file.id)),
    )
    .unwrap();

    // NeverShare still refuses save, rotate, create, and delete.
    for mode in [
        AgentSaveMode::Set,
        AgentSaveMode::Create,
        AgentSaveMode::Rotate,
    ] {
        assert_eq!(
            vault
                .save_for_agent("PRIVATE_KEY", None, "new-value".into(), mode, no_abort)
                .err(),
            Some(AgentVaultError::NeverShared),
            "{mode:?}"
        );
    }
    assert_eq!(
        vault.delete_for_agent("PRIVATE_KEY", no_abort).err(),
        Some(AgentVaultError::NeverShared)
    );

    // Unverifiable (missing sealed file) fails closed on both rotate and delete.
    assert_eq!(
        vault
            .save_for_agent(
                "BROKEN_KEY",
                None,
                "new-value".into(),
                AgentSaveMode::Rotate,
                no_abort
            )
            .err(),
        Some(AgentVaultError::Vault(VaultError::Storage))
    );
    assert_eq!(
        vault.delete_for_agent("BROKEN_KEY", no_abort).err(),
        Some(AgentVaultError::Vault(VaultError::Storage))
    );

    // Confirm PRIVATE_KEY's original sealed value is untouched.
    vault
        .update_metadata(
            &never.id,
            SecretMetadataPatch {
                agent_access: Some(AccessKnown::AutoUse),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        vault
            .read_secret_value_by_name("PRIVATE_KEY")
            .unwrap()
            .unwrap()
            .as_str(),
        "private-canary-value"
    );
}

#[test]
fn before_commit_abort_leaves_vault_untouched_for_create_rotate_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let vault = open(&dir);
    vault
        .create(CreateManagedSecretInput {
            name: "EXISTING".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: "initial-canary-value".into(),
        })
        .unwrap();

    assert_eq!(
        vault
            .save_for_agent(
                "BRAND_NEW",
                None,
                "new-canary-value".into(),
                AgentSaveMode::Set,
                || Err("stopped")
            )
            .err(),
        Some(AgentVaultError::Aborted("stopped"))
    );
    assert!(
        vault
            .read_secret_value_by_name("BRAND_NEW")
            .unwrap()
            .is_none()
    );

    assert_eq!(
        vault
            .save_for_agent(
                "EXISTING",
                None,
                "rotated-canary-value".into(),
                AgentSaveMode::Rotate,
                || Err("archived")
            )
            .err(),
        Some(AgentVaultError::Aborted("archived"))
    );
    assert_eq!(
        vault
            .delete_for_agent("EXISTING", || Err("plan_mode"))
            .err(),
        Some(AgentVaultError::Aborted("plan_mode"))
    );
    assert_eq!(
        vault
            .read_secret_value_by_name("EXISTING")
            .unwrap()
            .unwrap()
            .as_str(),
        "initial-canary-value"
    );
}

#[test]
fn bound_site_immutability_rejects_agent_site_origin_and_url_mutations() {
    let dir = tempfile::tempdir().unwrap();
    let vault = open(&dir);
    let created = vault
        .create_login_for_agent(
            AgentCreateLoginInput {
                name: "Bank Login".into(),
                site: "https://bank.example".into(),
                username: "alice".into(),
                password: None,
                generate: Some(PasswordGenerationSpec {
                    length: Some(20),
                    ..Default::default()
                }),
                custom_fields: vec![],
            },
            no_abort,
        )
        .unwrap();

    for attempt in [
        AgentSiteBindingAttempt {
            site_present: true,
            ..Default::default()
        },
        AgentSiteBindingAttempt {
            origin_present: true,
            ..Default::default()
        },
        AgentSiteBindingAttempt {
            origins_present: true,
            ..Default::default()
        },
        AgentSiteBindingAttempt {
            url_present: true,
            ..Default::default()
        },
        AgentSiteBindingAttempt {
            urls_present: true,
            ..Default::default()
        },
        AgentSiteBindingAttempt {
            domain_present: true,
            ..Default::default()
        },
    ] {
        let err = vault
            .update_for_agent(
                AgentUpdateInput {
                    id: Some(created.entry.id.clone()),
                    generate: Some(PasswordGenerationSpec::default()),
                    site_binding_attempt: attempt.clone(),
                    ..Default::default()
                },
                no_abort,
            )
            .unwrap_err();
        assert_eq!(err, AgentVaultError::SiteBindingImmutable, "{attempt:?}");
    }

    // Confirm bound site was never altered.
    let saved = vault.read_item(&created.entry).unwrap();
    assert_eq!(saved.domain.as_deref(), Some("https://bank.example"));
}

#[test]
fn zero_knowledge_generation_previous_password_rollback_and_custom_secondary_fields() {
    let dir = tempfile::tempdir().unwrap();
    let vault = open(&dir);
    let thread = goat2_contracts::ThreadId::new("thr-agent-zk");

    // Create login with server-generated password and generated numeric PIN custom field.
    let created = vault
        .create_login_for_agent(
            AgentCreateLoginInput {
                name: "Corp SSO".into(),
                site: "https://sso.corp.example".into(),
                username: "alice@corp.example".into(),
                password: None,
                generate: Some(PasswordGenerationSpec {
                    password_rules: Some(
                        "minlength: 18; maxlength: 24; required: upper; required: lower; required: digit;"
                            .into(),
                    ),
                    length: Some(20),
                    ..Default::default()
                }),
                custom_fields: vec![AgentCustomFieldInput {
                    label: "PIN".into(),
                    value: None,
                    generate: Some(PasswordGenerationSpec {
                        length: Some(6),
                        include: Some(vec!["digit".into()]),
                        ..Default::default()
                    }),
                }],
            },
            no_abort,
        )
        .unwrap();
    assert!(created.generated);
    assert_eq!(created.generated_length, Some(20));
    assert_eq!(created.custom_field_labels, vec!["PIN".to_owned()]);

    let initial_pw = vault
        .resolve_login_field_for_agent(
            Some(&created.entry.id),
            None,
            "https://sso.corp.example",
            &AgentLoginField::Password,
            &thread,
            no_abort,
        )
        .unwrap();
    assert_eq!(initial_pw.value.len(), 20);
    let initial_pin = vault
        .resolve_login_field_for_agent(
            Some(&created.entry.id),
            None,
            "https://sso.corp.example",
            &AgentLoginField::Custom("pin".into()),
            &thread,
            no_abort,
        )
        .unwrap();
    assert_eq!(initial_pin.value.len(), 6);
    assert!(initial_pin.value.bytes().all(|b| b.is_ascii_digit()));

    // No previous password yet.
    assert_eq!(
        vault
            .resolve_login_field_for_agent(
                Some(&created.entry.id),
                None,
                "https://sso.corp.example",
                &AgentLoginField::PreviousPassword,
                &thread,
                no_abort,
            )
            .unwrap_err(),
        AgentVaultError::NoPreviousPassword
    );

    // Rotate password via declarative generate + add another custom field.
    let rotated = vault
        .update_for_agent(
            AgentUpdateInput {
                id: Some(created.entry.id.clone()),
                generate: Some(PasswordGenerationSpec {
                    length: Some(24),
                    symbols: Some("!@#".into()),
                    ..Default::default()
                }),
                custom_fields: vec![AgentCustomFieldInput {
                    label: "Recovery Code".into(),
                    value: Some("RC-9988-7766".into()),
                    generate: None,
                }],
                ..Default::default()
            },
            no_abort,
        )
        .unwrap();
    assert_eq!(rotated.outcome, AgentSaveOutcome::Rotated);
    assert!(rotated.generated);
    assert_eq!(rotated.generated_length, Some(24));
    assert!(rotated.entry.vault.as_ref().unwrap().has_previous_password);
    assert_eq!(
        rotated.custom_field_labels,
        vec!["PIN".to_owned(), "Recovery Code".to_owned()]
    );

    // Resolve rotated password before rollback so we can verify rollback swaps without data loss.
    let rotated_pw = vault
        .resolve_login_field_for_agent(
            Some(&created.entry.id),
            None,
            "https://sso.corp.example",
            &AgentLoginField::Password,
            &thread,
            no_abort,
        )
        .unwrap();
    assert_ne!(rotated_pw.value.as_str(), initial_pw.value.as_str());

    // `previous-password` field fill resolves the old password; wrong site is refused.
    let prev = vault
        .resolve_login_field_for_agent(
            Some(&created.entry.id),
            None,
            "https://sso.corp.example",
            &AgentLoginField::PreviousPassword,
            &thread,
            no_abort,
        )
        .unwrap();
    assert_eq!(prev.value.as_str(), initial_pw.value.as_str());
    assert_eq!(
        vault
            .resolve_login_field_for_agent(
                Some(&created.entry.id),
                None,
                "https://phishing.example",
                &AgentLoginField::PreviousPassword,
                &thread,
                no_abort,
            )
            .unwrap_err(),
        AgentVaultError::OtherSite
    );

    // Roll back to previous password cleanly (swaps active <-> previous so the replaced password is preserved).
    let restored = vault
        .restore_previous_password_for_agent(Some(&created.entry.id), None, no_abort)
        .unwrap();
    assert_eq!(restored.outcome, AgentSaveOutcome::Restored);
    assert!(restored.entry.vault.as_ref().unwrap().has_previous_password);
    let active_after_restore = vault
        .resolve_login_field_for_agent(
            Some(&created.entry.id),
            None,
            "https://sso.corp.example",
            &AgentLoginField::Password,
            &thread,
            no_abort,
        )
        .unwrap();
    assert_eq!(
        active_after_restore.value.as_str(),
        initial_pw.value.as_str()
    );

    // Rolling back again swaps the replaced password back into active position.
    let restored_back = vault
        .restore_previous_password_for_agent(Some(&created.entry.id), None, no_abort)
        .unwrap();
    assert_eq!(restored_back.outcome, AgentSaveOutcome::Restored);
    let active_second = vault
        .resolve_login_field_for_agent(
            Some(&created.entry.id),
            None,
            "https://sso.corp.example",
            &AgentLoginField::Password,
            &thread,
            no_abort,
        )
        .unwrap();
    assert_eq!(active_second.value.as_str(), rotated_pw.value.as_str());

    // A login with no password history still returns NoPreviousPassword.
    let fresh = vault
        .create_login_for_agent(
            AgentCreateLoginInput {
                name: "Fresh Login".into(),
                site: "https://fresh.corp.example".into(),
                username: "bob".into(),
                password: None,
                generate: Some(PasswordGenerationSpec {
                    length: Some(16),
                    ..Default::default()
                }),
                custom_fields: Vec::new(),
            },
            no_abort,
        )
        .unwrap();
    assert_eq!(
        vault
            .restore_previous_password_for_agent(Some(&fresh.entry.id), None, no_abort)
            .unwrap_err(),
        AgentVaultError::NoPreviousPassword
    );
}
