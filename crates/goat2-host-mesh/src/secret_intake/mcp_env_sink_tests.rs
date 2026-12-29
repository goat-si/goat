use std::collections::BTreeSet;
use std::sync::Arc;

use goat2_contracts::{SecretEnvelopeReceipt, SecretRouteTrust, SecretRouteTrustKind};
use goat2_host_secrets::SecretStore;
use goat2_host_secrets::mcp_env_ref::{
    McpEnvSecretError, McpEnvSecretResolver, McpEnvSpawnContext, McpSpawnCaller,
};
use goat2_host_secrets::store::FileSecretStore;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::secret_seal::v2::{AllowedCallers, Binding, Durability, Sink};

use crate::secret_intake::bound::{Approval, BoundSender, BoundSubmission, client as bound_client};
use crate::secret_intake::{Ingress, IntakeKeys, SecretIntake};

use super::{McpEnvBoundSink, mcp_env_scope};

fn test_id(seed: u8) -> PenIdentity {
    PenIdentity::from_seeds([seed; 32], [seed.wrapping_add(100); 32]).unwrap()
}

struct TestKeys {
    host_seed: u8,
}

impl IntakeKeys for TestKeys {
    fn host_identity(&self) -> Option<PenIdentity> {
        Some(test_id(self.host_seed))
    }

    fn device_sign_pub(&self, _id: &str, _noise_pub: &str) -> Option<String> {
        None
    }
}

fn route(pen_locked: bool) -> SecretRouteTrust {
    SecretRouteTrust {
        kind: SecretRouteTrustKind::PenRelaySealed,
        target_machine: "target".into(),
        pen_lock_required: Some(true),
        pen_lock_enabled: Some(pen_locked),
        pq_negotiated: None,
        hub_name: None,
        file_ttl_seconds: None,
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "Test helper constructing a full v2 bound offer and sealed envelope in one call"
)]
fn commit_mcp_secret(
    sink: &McpEnvBoundSink,
    intake: &SecretIntake,
    peer: &PenIdentity,
    target_id: &str,
    offer_id: &str,
    durability: Durability,
    allowed_callers: AllowedCallers,
    plaintext: &str,
    now_ms: i64,
    run_id: Option<String>,
) -> (SecretEnvelopeReceipt, Option<String>, Binding) {
    let exe_hash = [0x11; 32];
    let argv_hash = [0x22; 32];
    let binding = Binding {
        offer_id: offer_id.into(),
        approval_offer_hash: [0x33; 32],
        sink: Sink::McpEnvSecret {
            server_id: "github".into(),
            env_key: "GITHUB_TOKEN".into(),
            executable_sha256: exe_hash,
            argv_sha256: argv_hash,
        },
        config_revision: 7,
        durability,
        allowed_callers,
    };
    let peer_node = peer.node_id();
    let sign_pub_b64 = crate::secret_intake::bound::wire::hash32_to_wire(*peer.sign_pub());
    let trust = route(true);
    let sender = BoundSender {
        ingress: Ingress::Peer {
            node_id: &peer_node,
            proxied_hop: 0,
            device_id: &peer_node,
            device_sign_pub: &sign_pub_b64,
        },
        route: &trust,
    };
    let offer = intake
        .open_bound(
            &Approval {
                binding: &binding,
                approved_at: now_ms - 1000,
                expires_at: Some(now_ms + 60_000),
            },
            &sender,
            now_ms,
        )
        .unwrap();
    let sealed =
        bound_client::verify_and_seal(&offer, target_id, &binding, peer, plaintext.as_bytes())
            .unwrap();
    let scope = mcp_env_scope("github", "GITHUB_TOKEN", offer_id);
    let (receipt, secret_ref) = sink.commit_envelope(
        &BoundSubmission {
            envelope: &sealed,
            current: &binding,
            scope: &scope,
        },
        &sender,
        now_ms,
        run_id,
        || Some(7),
    );
    (receipt, secret_ref, binding)
}

#[test]
fn mcp_env_bound_sink_enforces_callers_hashes_revision_durability_and_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let host_id = test_id(11);
    let peer_id = test_id(12);
    let now_ms = 1_700_000_000_000i64;
    let intake = Arc::new(SecretIntake::open_in(
        dir.path(),
        Box::new(TestKeys { host_seed: 11 }),
    ));
    let store: Arc<dyn SecretStore> =
        Arc::new(FileSecretStore::open(dir.path().join("secrets")).unwrap());
    let sink = McpEnvBoundSink::new(Arc::clone(&intake), store);

    let (receipt, secret_ref, _) = commit_mcp_secret(
        &sink,
        &intake,
        &peer_id,
        &host_id.node_id(),
        "offer_keep_1",
        Durability::Keep,
        AllowedCallers::NamedBots(vec!["bot_alpha".into()]),
        "ghp_secret_canary_999",
        now_ms,
        None,
    );
    assert_eq!(receipt, SecretEnvelopeReceipt::Accepted);
    let secret_ref = secret_ref.expect("secretRef minted");
    assert!(!secret_ref.contains("ghp_secret_canary_999"));
    assert!(!format!("{sink:?}").contains("ghp_secret_canary_999"));

    let base_ctx = McpEnvSpawnContext {
        server_id: "github".into(),
        env_key: "GITHUB_TOKEN".into(),
        executable_sha256: [0x11; 32],
        argv_sha256: [0x22; 32],
        config_revision: 7,
        caller: McpSpawnCaller::Bot("bot_alpha".into()),
        run_id: None,
    };

    // Before compare_nodes runs after boot, fail closed WITHOUT deleting the kept disk record!
    assert_eq!(
        sink.resolve_env_secret(&secret_ref, &base_ctx, now_ms),
        Err(McpEnvSecretError::Revoked)
    );

    // Once Pen snapshot confirms peer_id is a member, authorized caller resolves cleanly!
    intake.compare_nodes(&BTreeSet::from([peer_id.node_id()]), now_ms);
    let val = sink
        .resolve_env_secret(&secret_ref, &base_ctx, now_ms)
        .unwrap();
    assert_eq!(val.as_str(), "ghp_secret_canary_999");

    // Wrong caller fails closed.
    let mut wrong_bot = base_ctx.clone();
    wrong_bot.caller = McpSpawnCaller::Bot("bot_beta".into());
    assert_eq!(
        sink.resolve_env_secret(&secret_ref, &wrong_bot, now_ms),
        Err(McpEnvSecretError::CallerNotAllowed)
    );
    let mut person = base_ctx.clone();
    person.caller = McpSpawnCaller::PersonStarted;
    assert_eq!(
        sink.resolve_env_secret(&secret_ref, &person, now_ms),
        Err(McpEnvSecretError::CallerNotAllowed)
    );

    // Changed config revision fails closed.
    let mut drifted_rev = base_ctx.clone();
    drifted_rev.config_revision = 8;
    assert_eq!(
        sink.resolve_env_secret(&secret_ref, &drifted_rev, now_ms),
        Err(McpEnvSecretError::ConfigRevisionMismatch)
    );

    // Changed executable or argv digest fails closed.
    let mut drifted_exe = base_ctx.clone();
    drifted_exe.executable_sha256 = [0x99; 32];
    assert_eq!(
        sink.resolve_env_secret(&secret_ref, &drifted_exe, now_ms),
        Err(McpEnvSecretError::BinaryOrArgvMismatch)
    );

    // Cross-server / cross-key substitution fails closed.
    let mut wrong_server = base_ctx.clone();
    wrong_server.server_id = "other".into();
    assert_eq!(
        sink.resolve_env_secret(&secret_ref, &wrong_server, now_ms),
        Err(McpEnvSecretError::SinkMismatch)
    );

    // Missing ref fails closed.
    assert_eq!(
        sink.resolve_env_secret(
            "mcp-bound:00000000000000000000000000000000",
            &base_ctx,
            now_ms
        ),
        Err(McpEnvSecretError::Missing)
    );

    // Revoking peer_id denies access, deletes the kept record, and unblocks its scope.
    let scope = mcp_env_scope("github", "GITHUB_TOKEN", "offer_keep_1");
    intake.compare_nodes(&BTreeSet::new(), now_ms + 5000);
    assert!(intake.check_scope(&scope, now_ms + 5000).is_err());
    assert_eq!(
        sink.resolve_env_secret(&secret_ref, &base_ctx, now_ms + 5000),
        Err(McpEnvSecretError::Revoked)
    );
    // After confirmed revocation deleted the value, bound_value_removed unblocked the scope,
    // and any subsequent lookup sees Missing.
    assert!(intake.check_scope(&scope, now_ms + 5000).is_ok());
    assert_eq!(
        sink.resolve_env_secret(&secret_ref, &base_ctx, now_ms + 5000),
        Err(McpEnvSecretError::Missing)
    );
}

#[test]
fn mcp_env_bound_sink_enforces_once_and_run_durability_in_memory_only() {
    let dir = tempfile::tempdir().unwrap();
    let host_id = test_id(21);
    let peer_id = test_id(22);
    let now_ms = 1_700_000_000_000i64;
    let intake = Arc::new(SecretIntake::open_in(
        dir.path(),
        Box::new(TestKeys { host_seed: 21 }),
    ));
    intake.compare_nodes(&BTreeSet::from([peer_id.node_id()]), now_ms);
    let store: Arc<dyn SecretStore> =
        Arc::new(FileSecretStore::open(dir.path().join("secrets")).unwrap());
    let sink = McpEnvBoundSink::new(Arc::clone(&intake), Arc::clone(&store));

    // Durability::Once consumes on first spawn and never writes to disk.
    let (receipt, once_ref, _) = commit_mcp_secret(
        &sink,
        &intake,
        &peer_id,
        &host_id.node_id(),
        "offer_once_1",
        Durability::Once,
        AllowedCallers::PersonStarted,
        "once_secret_val",
        now_ms,
        None,
    );
    assert_eq!(receipt, SecretEnvelopeReceipt::Accepted);
    let once_ref = once_ref.unwrap();
    assert!(
        store.names().unwrap().is_empty(),
        "Once must never touch disk"
    );

    let ctx = McpEnvSpawnContext {
        server_id: "github".into(),
        env_key: "GITHUB_TOKEN".into(),
        executable_sha256: [0x11; 32],
        argv_sha256: [0x22; 32],
        config_revision: 7,
        caller: McpSpawnCaller::PersonStarted,
        run_id: None,
    };
    assert_eq!(
        sink.resolve_env_secret(&once_ref, &ctx, now_ms)
            .unwrap()
            .as_str(),
        "once_secret_val"
    );
    assert_eq!(
        sink.resolve_env_secret(&once_ref, &ctx, now_ms),
        Err(McpEnvSecretError::Missing)
    );

    // Durability::Run requires matching run_id and clears on purge_run.
    let (receipt, run_ref, _) = commit_mcp_secret(
        &sink,
        &intake,
        &peer_id,
        &host_id.node_id(),
        "offer_run_1",
        Durability::Run,
        AllowedCallers::PersonStarted,
        "run_secret_val",
        now_ms,
        Some("run_42".into()),
    );
    assert_eq!(receipt, SecretEnvelopeReceipt::Accepted);
    let run_ref = run_ref.unwrap();
    assert!(
        store.names().unwrap().is_empty(),
        "Run must never touch disk"
    );

    let mut run_ctx = ctx.clone();
    run_ctx.run_id = Some("run_99".into());
    assert_eq!(
        sink.resolve_env_secret(&run_ref, &run_ctx, now_ms),
        Err(McpEnvSecretError::RunMismatch)
    );
    run_ctx.run_id = Some("run_42".into());
    assert_eq!(
        sink.resolve_env_secret(&run_ref, &run_ctx, now_ms)
            .unwrap()
            .as_str(),
        "run_secret_val"
    );
    sink.purge_run("run_42", now_ms + 1000);
    assert_eq!(
        sink.resolve_env_secret(&run_ref, &run_ctx, now_ms + 1000),
        Err(McpEnvSecretError::Missing)
    );
}
