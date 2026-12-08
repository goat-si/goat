//! Host health, diagnostics, stray process cleanup, structured `host.jsonl` logging,
//! and storage usage/compaction consent guard (CORE-P6-H1).
//!
//! host_log, storage and strays (PART_HOT Wave 1a) and `HostDiagnostics` (Wave 2 W2-boot; its
//! snapshot reads the version from goat2-host-kit's build info) live in `goat2-host-diagnostics`;
//! this module re-exports them and keeps the test that needs a whole `Host`.

pub use goat2_host_diagnostics::*;

/// The forge's quota and pause state per credential for the host diagnostics snapshot.
pub(crate) fn forge_quota_diagnostics(
    entries: &[crate::forge::host::ForgeQuotaEntry],
) -> Vec<ForgeQuotaDiagnostics> {
    let at = |ms: u64| {
        i64::try_from(ms)
            .ok()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map_or_else(String::new, |time| time.to_rfc3339())
    };
    entries
        .iter()
        .map(|entry| ForgeQuotaDiagnostics {
            provider: entry.provider.clone(),
            origin: entry.origin.clone(),
            account: entry.account.clone(),
            source: entry.source.to_owned(),
            buckets: entry
                .buckets
                .iter()
                .map(|bucket| ForgeQuotaBucket {
                    resource: bucket.resource.clone(),
                    limit: bucket.limit,
                    remaining: bucket.remaining,
                    reset_at: at(bucket.reset_at_ms),
                    restored: bucket.restored,
                })
                .collect(),
            observed_at: entry.observed_at_ms.map(at),
            refusals: entry
                .refusals
                .iter()
                .map(|event| ForgeQuotaRefusal {
                    operation: event.operation.clone(),
                    status: event.status,
                    resource: event.resource.clone(),
                    has_retry_after: event.has_retry_after,
                    has_reset: event.has_reset,
                    kind: event.kind.clone(),
                    attempt: event.attempt,
                    until: at(event.until),
                })
                .collect(),
            pauses: entry
                .pauses
                .iter()
                .map(|(mechanism, until)| ForgeQuotaPause {
                    mechanism: (*mechanism).to_owned(),
                    until: at(*until),
                })
                .collect(),
        })
        .collect()
}

// Tests that need the facade: a whole `Host`.
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use goat2_host_diagnostics::test_support::seed_data_dir;

    use super::*;

    #[test]
    fn forge_quota_includes_value_free_rate_limit_refusals() {
        let entry = crate::forge::host::ForgeQuotaEntry {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("alice".into()),
            source: "settings",
            buckets: vec![],
            observed_at_ms: None,
            pauses: vec![],
            refusals: vec![crate::forge::helper::Refusal {
                sequence: 1,
                operation: "getIssue".into(),
                status: 403,
                resource: "core".into(),
                has_retry_after: false,
                has_reset: true,
                kind: "secondary".into(),
                attempt: 2,
                until: 1_800_000_000_000,
            }],
        };
        let json = serde_json::to_value(forge_quota_diagnostics(&[entry])).unwrap();
        let event = &json[0]["refusals"][0];
        assert_eq!(event["operation"], "getIssue");
        assert_eq!(event["status"], 403);
        assert_eq!(event["resource"], "core");
        assert_eq!(event["hasRetryAfter"], false);
        assert_eq!(event["hasReset"], true);
        assert_eq!(event["kind"], "secondary");
        assert_eq!(event["attempt"], 2);
        assert!(event["until"].as_str().unwrap().contains('T'));
        assert!(!json.to_string().contains("sourceFingerprint"));
    }

    #[tokio::test]
    async fn host_storage_consent_ticket_survives_restart_across_host_generations() {
        let dir = tempfile::tempdir().unwrap();
        seed_data_dir(dir.path());

        // Generation 1: open host, scan storage, issue and approve a consent ticket.
        let store1: Arc<dyn crate::store::ThreadStore> =
            Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
        let opts1 = crate::core::HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "secret".into(),
            dir.path().display().to_string(),
        );
        let host1 = crate::core::Host::open_with_factories(
            opts1,
            store1,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let guard1 = host1
            .diagnostics()
            .expect("host1 diagnostics must initialize")
            .storage()
            .clone();
        let report1 = guard1.scan();
        let rotated = report1
            .items
            .iter()
            .find(|i| i.id == "rotated_logs:logs/host.jsonl.1")
            .expect("seeded rotated log must be found")
            .clone();
        let selection = vec![StorageCleanSelection {
            id: rotated.id.clone(),
            token: rotated.token.clone(),
        }];
        let ticket =
            match guard1.request_or_execute(false, Some(selection.clone()), None, "agent", None) {
                StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
                other => panic!("expected NeedsConsent, got {other:?}"),
            };
        assert!(
            !ticket.environment_id.starts_with("local-gen-"),
            "diagnostics environment_id must be persistent, not generation-ephemeral: {}",
            ticket.environment_id
        );
        let persisted_env_id = goat2_fleet::identity::device_id(dir.path(), || {
            panic!("environment-id must already exist")
        })
        .unwrap();
        assert_eq!(ticket.environment_id, persisted_env_id);
        guard1.approve_ticket(&ticket.approval_id).unwrap();

        // Shutdown & drop generation 1.
        drop(guard1);
        host1.shutdown().await;
        drop(host1);

        // Generation 2: reopen host on the same data_dir with a different host_generation.
        let store2: Arc<dyn crate::store::ThreadStore> =
            Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
        let opts2 = crate::core::HostOptions::new(
            dir.path().to_path_buf(),
            2,
            "secret".into(),
            dir.path().display().to_string(),
        );
        let host2 = crate::core::Host::open_with_factories(
            opts2,
            store2,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let guard2 = host2
            .diagnostics()
            .expect("host2 diagnostics must initialize")
            .storage()
            .clone();

        // Persisted approved ticket from generation 1 must validate and execute in generation 2.
        let outcome = guard2.request_or_execute(
            false,
            Some(selection),
            Some(&ticket.approval_id),
            "agent",
            None,
        );
        assert!(
            matches!(outcome, StorageCompactionOutcome::Executed { .. }),
            "persisted ticket must succeed after host restart across generations, got: {outcome:?}"
        );
        assert!(
            !dir.path().join("logs/host.jsonl.1").exists(),
            "approved rotated log should be deleted after execution"
        );

        drop(guard2);
        host2.shutdown().await;
    }
}
