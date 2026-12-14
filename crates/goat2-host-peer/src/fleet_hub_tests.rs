use super::*;

fn admitted() -> Arc<PeerAccess> {
    let access = PeerAccess::new("here");
    access.set_members(BTreeSet::from(["there".into()]));
    assert_eq!(access.fleet_hub_mesh("there"), None);
    access.set_fleet_hub_mesh(Some("mesh"));
    assert_eq!(access.fleet_hub_mesh("there").as_deref(), Some("mesh"));
    access
}

#[test]
fn fleet_hub_denies_stale_self_unknown_revoked_and_narrow_roles() {
    let access = admitted();
    assert_eq!(access.fleet_hub_mesh("here"), None);
    assert_eq!(access.fleet_hub_mesh("unknown"), None);
    for role in [PeerRole::Worker, PeerRole::Phone, PeerRole::Voter] {
        access.set_member_role("there", role);
        assert_eq!(access.fleet_hub_mesh("there"), None);
    }
    access.set_member_role("there", PeerRole::Peer);
    access.revoke_member("there");
    assert_eq!(access.fleet_hub_mesh("there"), None);
    access.clear_revocation("there");
    let watch = access.subscribe_members();
    access.set_fleet_hub_mesh(None);
    assert!(watch.has_changed().unwrap());
    assert_eq!(access.fleet_hub_mesh("there"), None);
    assert!(access.peer_may("there", PeerCapability::RemoteDispatch));
}

#[test]
fn fleet_hub_denies_each_missing_grant_and_drained_hosts() {
    for cap in [
        PeerCapability::ControlRaft,
        PeerCapability::ManageSettings,
        PeerCapability::ControlThreads,
        PeerCapability::MemorySync,
    ] {
        let access = admitted();
        access.deny_capability_for_test("there", cap);
        assert_eq!(access.fleet_hub_mesh("there"), None);
    }
    let access = admitted();
    access.set_drain_state(DrainState::Cordoned);
    assert_eq!(access.fleet_hub_mesh("there"), None);
}
