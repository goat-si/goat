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
            spend: entry
                .spend
                .as_ref()
                .map(|spend| spend_diagnostics(spend, &at)),
        })
        .collect()
}

fn spend_diagnostics(
    spend: &crate::forge::host::ForgeSpend,
    at: &dyn Fn(u64) -> String,
) -> ForgeSpendDiagnostics {
    use crate::forge::host::ForgeSpend;
    let ForgeSpend::Available(report) = spend else {
        return ForgeSpendDiagnostics {
            status: "unavailable".into(),
            windows: Vec::new(),
        };
    };
    ForgeSpendDiagnostics {
        status: "available".into(),
        windows: report
            .windows
            .iter()
            .map(|window| {
                let mut operations: Vec<_> = window
                    .operations
                    .iter()
                    .map(|op| ForgeSpendOperation {
                        operation: op.operation.clone(),
                        calls: op.calls,
                        graphql_calls: op.graphql_calls,
                        graphql_points: op.graphql_points,
                        estimated_calls: op.estimated_calls,
                        estimated_points: op.estimated_points,
                        rest_calls: op.rest_calls,
                        not_modified: op.not_modified,
                        refused: op.refused,
                        held: op.held,
                        unanswered: op.unanswered,
                        routes: op
                            .routes
                            .iter()
                            .map(|route| ForgeSpendRoute {
                                route: route.route.clone(),
                                calls: route.calls,
                                not_modified: route.not_modified,
                            })
                            .collect(),
                    })
                    .collect();
                operations.sort_by(|a, b| {
                    (
                        b.graphql_points + b.estimated_points,
                        b.rest_calls,
                        &a.operation,
                    )
                        .cmp(&(
                            a.graphql_points + a.estimated_points,
                            a.rest_calls,
                            &b.operation,
                        ))
                });
                ForgeSpendWindow {
                    start: at(window.start_ms),
                    end: at(window.start_ms.saturating_add(3_600_000)),
                    graphql_points: window.graphql_points(),
                    estimated_points: window.estimated_points(),
                    rest_calls: window.rest_calls(),
                    not_modified: window.not_modified(),
                    refused: window.refused(),
                    held: window.held(),
                    operations,
                }
            })
            .collect(),
    }
}

/// A short tag that tells one credential's log lines apart within this host run without naming
/// it: the first 8 hex digits of an HMAC-SHA256 over the credential's provider, origin, account
/// and source, keyed by a random key made once per process and never stored or logged. The same
/// credential gets the same tag for as long as the host runs; nobody can recover the host or the
/// account from it, nor match it across restarts or machines.
fn credential_log_tag(entry: &ForgeQuotaDiagnostics) -> String {
    use hmac::{Hmac, Mac};
    static KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    let key = KEY.get_or_init(rand::random);
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    for part in [
        entry.provider.as_str(),
        entry.origin.as_str(),
        entry.account.as_deref().unwrap_or(""),
        entry.source.as_str(),
    ] {
        mac.update(&(part.len() as u64).to_le_bytes());
        mac.update(part.as_bytes());
    }
    mac.finalize().into_bytes()[..4]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Fields of the hourly `forge_spend` host log line for one credential: the newest complete hour
/// (else the current one) with its five highest spenders. The shared host log gets no origin,
/// host, account, URL, token, id or path: the credential is `forge`, `instance` (`github.com` or
/// `enterprise`), its `source` kind and a [credential_log_tag].
pub(crate) fn forge_spend_log_fields(entry: &ForgeQuotaDiagnostics) -> Option<serde_json::Value> {
    let spend = entry
        .spend
        .as_ref()
        .filter(|spend| spend.status == "available")?;
    let window = if spend.windows.len() == 2 {
        &spend.windows[0]
    } else {
        spend.windows.last()?
    };
    let top: Vec<_> = window
        .operations
        .iter()
        .take(5)
        .map(|op| {
            serde_json::json!({
                "operation": op.operation,
                "points": op.graphql_points + op.estimated_points,
                "estimatedPoints": op.estimated_points,
                "restCalls": op.rest_calls,
                "calls": op.calls,
            })
        })
        .collect();
    Some(serde_json::json!({
        "forge": entry.provider,
        "instance": if entry.origin.eq_ignore_ascii_case("https://github.com") {
            "github.com"
        } else {
            "enterprise"
        },
        "credential": credential_log_tag(entry),
        "source": entry.source,
        "windowStart": window.start,
        "windowEnd": window.end,
        "graphqlPoints": window.graphql_points,
        "estimatedPoints": window.estimated_points,
        "restCalls": window.rest_calls,
        "notModified": window.not_modified,
        "refused": window.refused,
        "held": window.held,
        "top": top,
    }))
}

// Tests that need the facade: a whole `Host`.
#[cfg(test)]
mod tests {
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
            spend: None,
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

    #[test]
    fn forge_quota_shows_spend_by_operation_and_unavailable_for_an_older_helper() {
        use crate::forge::helper::{SpendOperation, SpendReport, SpendRoute, SpendWindow};
        use crate::forge::host::ForgeSpend;
        let start = 1_796_734_800_000;
        let op = |name: &str, points: u64, rest: u64| SpendOperation {
            operation: name.into(),
            calls: points + rest,
            graphql_calls: points.min(1),
            graphql_points: points,
            estimated_calls: 0,
            estimated_points: 0,
            rest_calls: rest,
            not_modified: 1,
            refused: 0,
            held: 0,
            unanswered: 0,
            routes: if rest > 0 {
                vec![SpendRoute {
                    route: "GET /repos/{owner}/{repo}/actions/runs".into(),
                    calls: rest,
                    not_modified: 1,
                }]
            } else {
                vec![]
            },
        };
        let entry = |spend| crate::forge::host::ForgeQuotaEntry {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("alice".into()),
            source: "cli",
            buckets: vec![],
            observed_at_ms: None,
            pauses: vec![],
            refusals: vec![],
            spend: Some(spend),
        };
        let available = ForgeSpend::Available(SpendReport {
            windows: vec![
                SpendWindow {
                    start_ms: start - 3_600_000,
                    operations: vec![
                        op("readWorkflowRuns", 0, 4),
                        op("watchFingerprintBatch", 30, 0),
                    ],
                },
                SpendWindow {
                    start_ms: start,
                    operations: vec![op("getPullRequestDetail", 7, 0)],
                },
            ],
        });
        let diagnostics =
            forge_quota_diagnostics(&[entry(available), entry(ForgeSpend::Unavailable)]);
        let json = serde_json::to_value(&diagnostics).unwrap();
        let spend = &json[0]["spend"];
        assert_eq!(spend["status"], "available");
        let hour = &spend["windows"][0];
        assert_eq!(hour["graphqlPoints"], 30);
        assert_eq!(hour["restCalls"], 4);
        assert_eq!(hour["notModified"], 2);
        assert_eq!(hour["operations"][0]["operation"], "watchFingerprintBatch");
        assert_eq!(
            hour["operations"][1]["routes"][0]["route"],
            "GET /repos/{owner}/{repo}/actions/runs"
        );
        assert!(hour["start"].as_str().unwrap().contains('T'));
        assert_eq!(
            json[1]["spend"],
            serde_json::json!({"status": "unavailable"})
        );
        let line = forge_spend_log_fields(&diagnostics[0]).unwrap();
        assert_eq!(
            line["graphqlPoints"], 30,
            "the log names the last complete hour"
        );
        assert_eq!(line["top"][0]["operation"], "watchFingerprintBatch");
        assert_eq!(line["top"][0]["points"], 30);
        assert!(forge_spend_log_fields(&diagnostics[1]).is_none());
        let keys: Vec<_> = line.as_object().unwrap().keys().cloned().collect();
        assert!(
            keys.iter()
                .all(|key| !key.contains("token") && !key.contains("Fingerprint")),
            "{keys:?}"
        );
    }

    /// The hourly forge_spend line is an info line in the shared host log: for a GitHub Enterprise
    /// credential no value in it names the host, its port, the account, a URL, a repository, an
    /// id, a fingerprint or a token; a short tag tells credentials apart.
    #[test]
    fn forge_spend_log_line_names_no_host_account_or_url_for_an_enterprise_credential() {
        use crate::forge::helper::{SpendOperation, SpendReport, SpendRoute, SpendWindow};
        use crate::forge::host::ForgeSpend;
        let start = 1_796_734_800_000;
        let report = |points| SpendReport {
            windows: vec![SpendWindow {
                start_ms: start,
                operations: vec![SpendOperation {
                    operation: "readWorkflowRuns".into(),
                    calls: 3,
                    graphql_calls: 1,
                    graphql_points: points,
                    estimated_calls: 1,
                    estimated_points: 1,
                    rest_calls: 1,
                    not_modified: 0,
                    refused: 0,
                    held: 0,
                    unanswered: 0,
                    routes: vec![SpendRoute {
                        route: "GET /repos/{owner}/{repo}/actions/runs".into(),
                        calls: 1,
                        not_modified: 0,
                    }],
                }],
            }],
        };
        let entry = |account: &str, points| crate::forge::host::ForgeQuotaEntry {
            provider: "github".into(),
            origin: "https://ghe.acme-corp.example:8443".into(),
            account: Some(account.into()),
            source: "settings",
            buckets: vec![],
            observed_at_ms: None,
            pauses: vec![],
            refusals: vec![],
            spend: Some(ForgeSpend::Available(report(points))),
        };
        let diagnostics =
            forge_quota_diagnostics(&[entry("alice-enterprise", 9), entry("bob-enterprise", 4)]);
        let line = forge_spend_log_fields(&diagnostics[0]).unwrap();
        fn strings(value: &serde_json::Value, out: &mut Vec<String>) {
            match value {
                serde_json::Value::String(text) => out.push(text.clone()),
                serde_json::Value::Number(number) => out.push(number.to_string()),
                serde_json::Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
                serde_json::Value::Object(map) => map.iter().for_each(|(key, item)| {
                    out.push(key.clone());
                    strings(item, out);
                }),
                _ => {}
            }
        }
        let mut values = Vec::new();
        strings(&line, &mut values);
        for value in &values {
            for leak in [
                "ghe",
                "acme",
                "corp",
                "example",
                "8443",
                "alice",
                "bob",
                "://",
                "http",
                "repos",
                "owner",
                "Fingerprint",
                "token",
                "CANARY",
            ] {
                assert!(
                    !value
                        .to_ascii_lowercase()
                        .contains(&leak.to_ascii_lowercase()),
                    "{leak} in {value:?} of {line}"
                );
            }
        }
        assert_eq!(line["forge"], "github");
        assert_eq!(line["instance"], "enterprise");
        assert_eq!(line["graphqlPoints"], 9);
        let tag = line["credential"].as_str().unwrap();
        assert!(
            tag.len() == 8 && tag.bytes().all(|b| b.is_ascii_hexdigit()),
            "{tag}"
        );
        assert_eq!(
            forge_spend_log_fields(&diagnostics[0]).unwrap()["credential"],
            tag,
            "stable for one credential"
        );
        assert_ne!(
            forge_spend_log_fields(&diagnostics[1]).unwrap()["credential"],
            tag,
            "two credentials on one host are told apart"
        );
        let mut public = diagnostics[0].clone();
        public.origin = "https://github.com".into();
        assert_eq!(
            forge_spend_log_fields(&public).unwrap()["instance"],
            "github.com"
        );
        // host.diagnostics itself is the owner's local view and keeps forgeQuota's conventions:
        // origin and account as before, never a fingerprint or a token, and spend adds only
        // operation names and route templates.
        let json = serde_json::to_value(&diagnostics).unwrap();
        assert_eq!(json[0]["origin"], "https://ghe.acme-corp.example:8443");
        let spend = json[0]["spend"].to_string();
        for leak in ["ghe", "acme", "alice", "8443", "ourceFingerprint", "token"] {
            assert!(!spend.contains(leak), "{leak} in {spend}");
        }
        assert!(!json.to_string().contains("sourceFingerprint"));
    }
}
