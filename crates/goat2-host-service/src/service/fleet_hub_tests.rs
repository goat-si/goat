//! Drive the real fleet check, cache, ordering and apply with an in-memory Pen link.
use super::test_support::*;
use super::*;
use crate::service::fleet_member::{FleetRole, MemberApply, MemberReader, MemberReport};
use FleetApplyItemStatus::{AlreadyCurrent, Failed, Skipped, Updated};
use OpenCodexRole::{Child, Home};

fn machine(id: &str) -> FleetTarget {
    let host = if id == "local" {
        id.into()
    } else {
        format!("box-{id}")
    };
    mk_target(id, &host, id, id == "local", &[&format!("node-{id}")])
}
fn server() -> ServerProbeSnapshot {
    mk_server(FleetServerKind::HostServer, "1.0.0", "1.1.0")
}
fn ocx(role: OpenCodexRole) -> RuntimeProbeSnapshot {
    RuntimeProbeSnapshot {
        kind: FleetRuntimeKind::Opencodex,
        open_codex_role: Some(RoleRead::Role(role)),
        ..mk_cli("opencodex", "1.0.0", "1.1.0")
    }
}
fn view(role: OpenCodexRole) -> MemberReport {
    let local = machine("local");
    MemberReport::Answered(FleetUpdateCheckResult {
        app_and_servers: ["local", "a", "b"]
            .map(|id| build_server_entry(&machine(id), server()))
            .into(),
        runtimes: vec![
            build_runtime_entry(&local, ocx(role)),
            build_runtime_entry(&machine("a"), mk_cli("codex", "1.0.0", "1.1.0")),
        ],
        ..empty_snapshot().check_result
    })
}
fn child() -> FleetRole {
    FleetRole::Child {
        hub_device_id: Some("hub".into()),
        hub_node_id: "node-hub".into(),
    }
}
struct Link {
    role: FleetRole,
    answer: MemberReport,
    status: FleetApplyItemStatus,
    /// The version the Hub reports for every row it ran (its own feed may be older than this machine's).
    to_version: &'static str,
    backend: Arc<MockFleetBackend>,
}
#[async_trait]
impl MemberReader for Link {
    fn fleet_role(&self) -> FleetRole {
        self.role.clone()
    }
    fn platform(&self, _: &FleetTarget) -> Option<String> {
        None
    }
    async fn report(&self, t: &FleetTarget, _: bool, _: Duration) -> MemberReport {
        self.backend.record_trace(format!("direct:{}", t.id));
        MemberReport::NotMember
    }
    async fn hub_report(&self, t: &FleetTarget, _: bool, force: bool, _: Duration) -> MemberReport {
        self.backend.record_trace(format!("ask:{}:{force}", t.id));
        self.answer.clone()
    }
    async fn hub_apply(
        &self,
        t: &FleetTarget,
        s: Vec<String>,
        r: Vec<String>,
        _: Duration,
        force: bool,
    ) -> MemberApply {
        self.backend.record_trace(format!(
            "send:{}:{}:{}:{force}",
            t.id,
            s.join(","),
            r.join(",")
        ));
        let mut result = refused_apply(&s, &r, "test failure");
        for item in result.servers.iter_mut().chain(&mut result.runtimes) {
            item.status = self.status;
            if self.status != Failed {
                item.error = None;
                item.to_version = Some(self.to_version.into());
            }
        }
        MemberApply::Applied(result)
    }
}
fn setup(
    role: FleetRole,
    answer: MemberReport,
    status: FleetApplyItemStatus,
    local: OpenCodexRole,
) -> (FleetUpdater, Arc<MockFleetBackend>) {
    setup_on(role, answer, status, local, "1.1.0")
}
fn setup_on(
    role: FleetRole,
    answer: MemberReport,
    status: FleetApplyItemStatus,
    local: OpenCodexRole,
    to_version: &'static str,
) -> (FleetUpdater, Arc<MockFleetBackend>) {
    let backend = Arc::new(MockFleetBackend::new(
        ["local", "hub", "a", "b"]
            .map(|id| MockTargetBehavior {
                target: machine(id),
                servers: Ok(vec![server()]),
                runtimes: Ok(if id == "local" {
                    vec![ocx(local)]
                } else if role == FleetRole::Hub && id == "a" {
                    vec![RuntimeProbeSnapshot {
                        current_version: Some("1.1.0".into()),
                        ..ocx(Home)
                    }]
                } else {
                    vec![]
                }),
                probe_delay: None,
                hang_probe: false,
            })
            .into(),
    ));
    let updater = FleetUpdater::new(backend.clone());
    updater.set_member_reader(Arc::new(Link {
        role,
        answer,
        status,
        to_version,
        backend: backend.clone(),
    }));
    (updater, backend)
}
#[tokio::test(start_paused = true)]
async fn child_checks_only_here_and_the_hub_and_preserves_sibling_keys() {
    let (u, b) = setup(child(), view(Home), Updated, Child);
    let here = u.check(true, Some(vec!["local".into()])).await;
    assert_eq!(here.app_and_servers.len(), 1);
    assert!(b.trace().is_empty());
    let all = u.check(true, None).await;
    assert_eq!(b.trace(), ["ask:hub:false"]);
    assert_eq!(b.probe_count("local"), 1);
    for id in ["hub", "a", "b"] {
        assert_eq!(b.probe_count(id), 0);
    }
    assert_eq!(all.app_and_servers.iter().filter(|e| e.is_local).count(), 1);
    assert_eq!(all.app_and_servers.len(), 4);
    let hub = all.app_and_servers.iter().find(|e| e.is_home).unwrap();
    assert_eq!(hub.id, "hub:server");
    assert_eq!(hub.host, "box-hub");
    assert!(
        all.app_and_servers
            .contains(&build_server_entry(&machine("a"), server()))
    );
    assert!(
        all.runtimes
            .iter()
            .any(|e| e.id == "hub:opencodex" && e.host == "box-hub")
    );
    let retry = u
        .check_with_force(true, Some(vec!["box-a".into()]), true)
        .await;
    assert_eq!(retry.app_and_servers.len(), 1);
    assert_eq!(retry.app_and_servers[0].id, "a:server");
    assert_eq!(retry.runtimes.len(), 1);
    let result = u
        .apply_with(
            vec!["hub:server".into(), "b:server".into()],
            vec!["a:codex".into()],
            true,
        )
        .await;
    assert_eq!(
        b.trace(),
        [
            "ask:hub:false",
            "ask:hub:true",
            "send:hub:local:server,b:server:a:codex:true"
        ]
    );
    assert_eq!(result.succeeded, 3);
    assert_eq!(result.servers[0].id, "hub:server");
    assert_eq!(result.servers[1].id, "b:server");
}
#[tokio::test(start_paused = true)]
async fn one_hub_notice_even_when_multiple_siblings_are_known() {
    use FleetHostErrorReasonKnown::{HubTooOld, HubUnreachable};
    for (role, answer, reason) in [
        (
            child(),
            MemberReport::NoAnswer { relayed: true },
            HubUnreachable,
        ),
        (
            child(),
            MemberReport::Unreachable("offline".into()),
            HubUnreachable,
        ),
        (child(), MemberReport::TooOld, HubTooOld),
        (
            FleetRole::Child {
                hub_device_id: None,
                hub_node_id: "pending".into(),
            },
            view(Home),
            HubUnreachable,
        ),
    ] {
        let (u, b) = setup(role, answer, Updated, Child);
        let all = u.check(true, None).await;
        assert_eq!(all.app_and_servers.len(), 1);
        assert!(all.app_and_servers[0].is_local);
        assert_eq!(all.errors.len(), 1);
        assert_eq!(all.errors[0].reason, Some(reason.into()));
        assert!(b.trace().len() <= 1);
        let retry = u.check_with_force(true, Some(vec!["a".into()]), true).await;
        assert_eq!(retry.errors.len(), 1);
    }
}
#[tokio::test(start_paused = true)]
async fn hub_must_be_running_its_new_server_before_this_child_updates() {
    for status in [Updated, Failed, AlreadyCurrent] {
        let (u, b) = setup(child(), view(Home), status, Child);
        let result = u
            .apply(vec!["hub:server".into(), "local:server".into()], vec![])
            .await;
        let local = result
            .servers
            .iter()
            .find(|s| s.id == "local:server")
            .unwrap();
        if status == AlreadyCurrent {
            assert_eq!(local.status, Updated);
        } else {
            assert_eq!(local.status, Skipped);
            assert!(
                local
                    .error
                    .as_ref()
                    .unwrap()
                    .contains(if status == Updated {
                        "restarts onto"
                    } else {
                        "Hub `box-hub`"
                    })
            );
            assert_eq!(b.trace().len(), 2);
        }
    }
    let (u, _) = setup(child(), view(Home), Updated, Child);
    assert_eq!(
        u.apply(vec!["local:server".into()], vec![]).await.skipped,
        1
    );
}
#[tokio::test(start_paused = true)]
async fn a_hub_current_on_an_older_release_holds_this_childs_newer_server() {
    // The Hub's feed still names 1.0.5 and it answers AlreadyCurrent; this machine offers 1.1.0.
    let (u, _) = setup_on(child(), view(Home), AlreadyCurrent, Child, "1.0.5");
    let result = u
        .apply(vec!["hub:server".into(), "local:server".into()], vec![])
        .await;
    let local = result
        .servers
        .iter()
        .find(|s| s.id == "local:server")
        .unwrap();
    assert_eq!(local.status, Skipped);
    assert!(
        local
            .error
            .as_ref()
            .unwrap()
            .contains("is on 1.0.5 and must reach 1.1.0")
    );
}
#[tokio::test(start_paused = true)]
async fn members_linked_here_but_missing_from_the_hub_view_are_named() {
    let (u, _) = setup(child(), view(Home), Updated, Child);
    let all = u.check(true, None).await;
    assert!(u.members_outside_hub_view(&all).await.is_empty());
    // The Hub has not bound `b` yet: its view leaves it out.
    let MemberReport::Answered(mut partial) = view(Home) else {
        unreachable!()
    };
    partial.app_and_servers.retain(|e| e.host != "box-b");
    let (u, _) = setup(child(), MemberReport::Answered(partial), Updated, Child);
    let all = u.check(true, None).await;
    assert_eq!(u.members_outside_hub_view(&all).await, ["b"]);
    let (u, _) = setup(FleetRole::Hub, view(Home), Updated, Child);
    let all = u.check(true, None).await;
    assert!(u.members_outside_hub_view(&all).await.is_empty());
}
#[tokio::test(start_paused = true)]
async fn local_home_finishes_before_hub_batch_and_failure_stops_remote_children() {
    for fail in [false, true] {
        let (u, b) = setup(child(), view(Child), Updated, Home);
        if fail {
            b.set_runtime_outcome("local:opencodex", Err("broken".into()));
        }
        let result = u
            .apply(
                vec![],
                vec!["hub:opencodex".into(), "local:opencodex".into()],
            )
            .await;
        let mut expected = vec![
            "ask:hub:false",
            "start:local:opencodex",
            "finish:local:opencodex",
        ];
        if !fail {
            expected.push("send:hub::local:opencodex:false");
        }
        assert_eq!(b.trace(), expected);
        assert_eq!(result.skipped, u32::from(fail));
        assert_eq!(result.failed, u32::from(fail));
    }
}
#[tokio::test(start_paused = true)]
async fn hub_home_result_gates_this_child() {
    for status in [Updated, Failed] {
        let (u, b) = setup(child(), view(Home), status, Child);
        let result = u
            .apply(
                vec![],
                vec!["local:opencodex".into(), "hub:opencodex".into()],
            )
            .await;
        assert_eq!(result.skipped, u32::from(status == Failed), "{result:?}");
        assert_eq!(
            b.trace().contains(&"start:local:opencodex".to_owned()),
            status == Updated
        );
    }
}
#[tokio::test(start_paused = true)]
async fn only_hub_serves_and_excludes_asker_and_named_ssh() {
    for role in [FleetRole::Standalone, FleetRole::Hub, child()] {
        let (u, b) = setup(role.clone(), view(Home), Updated, Child);
        let report = u.hub_report(true, false, "node-a").await;
        if role != FleetRole::Hub {
            assert!(report.is_err());
            assert!(u.hub_apply(vec![], vec![], false, "node-a").await.is_err());
            if role == FleetRole::Standalone {
                u.check(true, None).await;
                assert_eq!(b.probe_count("a"), 1);
            }
            continue;
        }
        let report = report.unwrap();
        assert_eq!(b.probe_count("a"), 1);
        assert_eq!(report.app_and_servers.len(), 3);
        assert!(!report.app_and_servers.iter().any(|e| e.host == "box-a"));
        let mut snap = u.read_cache().unwrap();
        let ssh = machine("ssh");
        let row = build_server_entry(&ssh, server());
        snap.server_targets.insert(row.id.clone(), ssh);
        snap.check_result.app_and_servers.push(row);
        u.write_cache(snap);
        let result = u
            .hub_apply(
                vec![
                    "a:server".into(),
                    "ssh:server".into(),
                    "local:server".into(),
                    "box-b".into(),
                ],
                vec![],
                false,
                "node-a",
            )
            .await
            .unwrap();
        assert_eq!((result.failed, result.succeeded), (3, 1), "{result:?}");
        assert!(
            b.trace()
                .iter()
                .all(|s| !s.starts_with("ask:") && !s.starts_with("send:"))
        );
    }
}
#[test]
fn ssh_config_must_supply_a_route() {
    for (config, expected) in [
        ("", false),
        ("hostname BOX\nproxyjump none\nproxycommand none", false),
        ("hostname other", true),
        ("proxycommand pen nc %h %p", true),
        ("proxyjump bastion", true),
        ("proxyjump", false),
    ] {
        assert_eq!(ssh_has_route("box", config), expected, "{config}");
    }
}

/// The asking Child just finished updating its local OpenCodex Home. The Hub's check
/// still contains the pre-apply Home version. Re-read it before running a Child here.
#[tokio::test(start_paused = true)]
async fn hub_confirms_a_home_just_updated_by_the_asker() {
    let (u, backend) = setup(FleetRole::Hub, view(Home), Updated, Child);
    u.hub_report(true, false, "node-a").await.unwrap();
    let mut snap = u.read_cache().unwrap();
    let asker = machine("a");
    let stale = build_runtime_entry(&asker, ocx(Home));
    snap.runtime_targets.insert(stale.id.clone(), asker);
    snap.check_result.runtimes.push(stale);
    u.write_cache(snap);
    let result = u
        .hub_apply(vec![], vec!["local:opencodex".into()], false, "node-a")
        .await
        .unwrap();
    assert_eq!(result.succeeded, 1, "{result:?}");
    assert!(backend.trace().contains(&"start:local:opencodex".into()));
}

#[tokio::test(start_paused = true)]
async fn retry_preserves_hub_errors_and_sibling_keys_only_for_named_hosts() {
    let MemberReport::Answered(mut report) = view(Home) else {
        unreachable!()
    };
    report.timed_out_hosts = vec!["box-a".into()];
    report.errors = ["local", "box-a", "box-b"]
        .map(|host| FleetHostError {
            host: host.into(),
            reason: None,
            error: "test".into(),
        })
        .into();
    let (u, _) = setup(child(), MemberReport::Answered(report), Updated, Child);
    let result = u
        .check_with_force(true, Some(vec!["box-hub".into(), "box-b".into()]), true)
        .await;
    assert_eq!(
        result
            .errors
            .iter()
            .map(|e| e.host.as_str())
            .collect::<Vec<_>>(),
        ["box-b", "box-hub"]
    );
    assert!(result.timed_out_hosts.is_empty());
    assert_eq!(result.app_and_servers.len(), 2);
    assert_eq!(result.runtimes.len(), 1);
    assert_eq!(result.runtimes[0].id, "hub:opencodex");
    let alias = u.apply(vec!["box-hub".into()], vec![]).await;
    assert_eq!(alias.failed, 1);
    assert!(
        alias.servers[0]
            .error
            .as_ref()
            .unwrap()
            .contains("unknown update target")
    );
}
