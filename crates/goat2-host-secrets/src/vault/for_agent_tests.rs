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
