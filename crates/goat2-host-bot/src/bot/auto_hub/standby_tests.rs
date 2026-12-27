//! Standby copies are a person's opt-in: off by default, and off again without holding any write.
use super::tests::*;
use super::*;

/// Ordinary writes, timers, seals and the coordinator all pass at once and send nothing.
async fn works_without_copies(
    owner: &Host,
    send: &impl AsyncFn(&'static str),
    message: &'static str,
) {
    let mut claims = 0;
    for _ in 0..3 {
        drop(transfer::begin(owner).await.expect("bot write"));
        transfer::claim_timers(owner, &mut || claims += 1, &mut |why| {
            panic!("timer released: {why}")
        })
        .await
        .expect("timer claim");
        transfer::flush(owner).await.expect("explicit seal");
        transfer::tick(owner).await.expect("coordinator pass");
    }
    assert_eq!(claims, 3);
    send(message).await;
    transfer::tick(owner).await.unwrap();
    let after = state(owner).await.unwrap();
    assert!(after.clean.is_none(), "nothing was certified");
    assert!(after.dirty.is_none(), "nothing waits for a copy");
}

pub(crate) async fn off_on_off(hosts: &BTreeMap<String, Host>, send: impl AsyncFn(&'static str)) {
    let owner = &hosts["first"];
    let locks;
    let _peers = if hosts.len() == 2 {
        locks = join_learners_default(hosts).await.0;
        connect_learner(hosts)
    } else {
        let (held, peers) = full_mesh_voters_default(hosts).await;
        locks = held;
        peers
    };
    let _locks = locks;
    assert!(!owner.settings_store().get().hub_standby_replication);
    let start = state(owner).await.unwrap().revision;
    works_without_copies(owner, &send, "bots keep answering while off").await;
    assert_eq!(state(owner).await.unwrap().revision, start);
    assert!(hosts.values().all(transfer::no_copies), "a copy was stored");

    replicate(owner, true);
    let receipt = clean(owner).await;
    assert!(
        !transfer::replica_bytes(&hosts[&receipt.replica], &receipt)
            .await
            .is_empty()
    );

    // Off again with a verified copy: it is withdrawn, never refreshed.
    replicate(owner, false);
    transfer::tick(owner).await.unwrap();
    works_without_copies(owner, &send, "bots keep answering after turning off").await;
    let off = state(owner).await.unwrap();
    assert_eq!(off.revision, receipt.revision);
    assert!(off.dirty.is_none());

    // Off again with a write still waiting for its copy.
    replicate(owner, true);
    clean(owner).await;
    drop(transfer::begin(owner).await.unwrap());
    replicate(owner, false);
    works_without_copies(owner, &send, "bots keep answering with dirty write").await;

    // And with a copy already sealed for sending.
    replicate(owner, true);
    clean(owner).await;
    drop(transfer::begin(owner).await.unwrap());
    transfer::interrupt_seal(owner).await;
    replicate(owner, false);
    works_without_copies(owner, &send, "bots keep answering after interrupted seal").await;

    replicate(owner, true);
    clean(owner).await;
}

pub(crate) async fn chosen_machine(hosts: &BTreeMap<String, Host>) {
    let (_locks, _) = join_learners(hosts).await;
    let _peers = connect_learner(hosts);
    let owner = &hosts["first"];
    owner
        .settings_store()
        .update(|s| s.hub_standby_machines = vec!["third".into()])
        .unwrap();
    drop(transfer::begin(owner).await.unwrap());
    clean(owner).await;
    let hub = state(owner).await.unwrap();
    let copies: Vec<_> = hub.clean.unwrap().receipts;
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].replica, "third");
    assert!(
        transfer::no_copies(&hosts["second"]),
        "copied to a machine nobody chose"
    );
}

async fn next_copy(owner: &Host) -> Vec<String> {
    let before = state(owner).await.unwrap().revision;
    drop(transfer::begin(owner).await.unwrap());
    let receipt = clean(owner).await;
    assert!(receipt.revision > before);
    holders(owner).await
}

/// Three voters and a learner. The person's list is followed whole, whoever leads the record.
pub(crate) async fn chosen_list(hosts: &BTreeMap<String, Host>) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    let choose = |ids: &[&str]| {
        let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
        owner
            .settings_store()
            .update(|s| s.hub_standby_machines = ids)
            .unwrap();
    };
    reach_all_but(hosts, &[]).await;
    choose(&["alpha", "third"]);
    assert_eq!(next_copy(owner).await, ["alpha", "third"]);

    // A write next to a sealed copy for the only listed machine still gets its own revision.
    choose(&["alpha"]);
    assert_eq!(next_copy(owner).await, ["alpha"]);
    drop(transfer::begin(owner).await.unwrap());
    transfer::interrupt_seal(owner).await;
    let sealed = state(owner).await.unwrap().revision;
    drop(
        transfer::begin(owner)
            .await
            .expect("a write next to a sealed copy"),
    );
    assert!(state(owner).await.unwrap().revision > sealed);
    assert_eq!(next_copy(owner).await, ["alpha"]);

    // The leader does not know the list. It may not move the copy to a voter it would prefer.
    lead_from_second(hosts).await;
    assert_eq!(next_copy(owner).await, ["alpha"]);
    let copied = state(owner).await.unwrap().revision;
    transfer::tick(&hosts["second"]).await.unwrap();
    transfer::tick(owner).await.unwrap();
    assert_eq!(state(owner).await.unwrap().revision, copied);
    assert_eq!(holders(owner).await, ["alpha"]);

    // One listed machine answers but refuses every copy. The other one still certifies.
    choose(&["alpha", "third"]);
    refuse_copies(&hosts["third"], true);
    assert_eq!(next_copy(owner).await, ["alpha"]);
    assert!(
        transfer::no_copies(&hosts["second"]),
        "copied to a machine nobody chose"
    );
}

/// #7510: copies are off, a revision from before still waits for one, and no machine takes it. The
/// owner lets the revision go, so a new bot, a message and the coordinator need no copy.
pub(crate) async fn off_releases_a_leftover_revision(
    hosts: &BTreeMap<String, Host>,
    create: impl AsyncFn(&'static str),
) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    for name in ["second", "third"] {
        refuse_copies(&hosts[name], true);
    }
    // Copies go off while a write waits for its copy.
    let leave_waiting = async || {
        replicate(owner, true);
        drop(transfer::begin(owner).await.unwrap());
        replicate(owner, false);
        let left = state(owner).await.unwrap();
        assert!(left.dirty.is_some() && left.clean.is_none());
        left
    };
    let released = async |left: HubState| {
        let now = state(owner).await.unwrap();
        assert!(now.dirty.is_none(), "still waiting for a copy: {now:?}");
        assert!(now.clean.is_none(), "claims a copy: {now:?}");
        assert_eq!(now.owner, left.owner);
        assert!(
            hosts
                .values()
                .all(|h| h.this_machine().unwrap().node_id == "first" || transfer::no_copies(h))
        );
    };

    let left = leave_waiting().await;
    create("Leftover").await;
    released(left).await;

    // A copy saved for sending does not hold a new bot either.
    let left = leave_waiting().await;
    transfer::interrupt_seal(owner).await;
    create("Sealed").await;
    released(left).await;

    let left = leave_waiting().await;
    drop(transfer::begin(owner).await.expect("bot write"));
    released(left).await;

    let left = leave_waiting().await;
    transfer::tick(owner).await.expect("coordinator pass");
    released(left).await;

    // On again: the released revision counts as no copy, and the next one is real.
    replicate(owner, true);
    for name in ["second", "third"] {
        refuse_copies(&hosts[name], false);
    }
    let receipt = clean(owner).await;
    assert!(
        !transfer::replica_bytes(&hosts[&receipt.replica], &receipt)
            .await
            .is_empty()
    );
    create("OnAgain").await;
    assert!(!state(owner).await.unwrap().copies().is_empty());
}

/// #7510: the same while a copy from before is still at machines that do not answer. A timer and
/// `create` pass, and copies turned on again make a real one of the roster as it is then.
pub(crate) async fn off_ends_a_copy_under_way(
    hosts: &BTreeMap<String, Host>,
    create: Option<impl AsyncFn(&'static str)>,
) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    let receivers = [&hosts["second"], &hosts["third"]];
    transfer::tests::off_during_copy(owner, &receivers, async {
        if let Some(create) = create {
            return create("BesideCopy").await;
        }
        let claim = async {
            let (mut claims, mut last) = (0, None);
            while claims == 0 {
                let released = &mut |why: &str| panic!("timer released: {why}");
                last = transfer::claim_timers(owner, &mut || claims += 1, released)
                    .await
                    .err();
                tokio::task::yield_now().await;
            }
            assert_eq!((claims, last), (1, None));
        };
        let claimed = tokio::time::timeout(Duration::from_secs(5), claim).await;
        claimed.expect("a timer waited for a copy nobody wants");
    })
    .await;

    replicate(owner, true);
    let receipt = clean(owner).await;
    let hub = state(owner).await.unwrap();
    assert_eq!(receipt.roster_revision, hub.roster_revision);
    let copy = transfer::replica_bytes(&hosts[&receipt.replica], &receipt).await;
    let copy = String::from_utf8_lossy(&copy);
    assert!(hub.roster.values().all(|id| copy.contains(id.as_str())));
}

pub(crate) async fn off_ends_a_claim_under_way(hosts: &BTreeMap<String, Host>) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let receivers = [&hosts["second"], &hosts["third"]];
    transfer::tests::off_during_claim(&hosts["first"], &receivers).await;
}

/// With copies on, a new bot still needs the waiting revision certified, and a refused copy keeps it.
pub(crate) async fn on_keeps_the_clean_barrier(
    hosts: &BTreeMap<String, Host>,
    create: impl AsyncFn(&'static str) -> std::result::Result<(), String>,
) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    drop(transfer::begin(owner).await.unwrap());
    for name in ["second", "third"] {
        refuse_copies(&hosts[name], true);
    }
    create("Uncertified")
        .await
        .expect_err("no machine holds the revision");
    let kept = state(owner).await.unwrap();
    assert!(kept.dirty.is_some() && kept.clean.is_none(), "{kept:?}");

    for name in ["second", "third"] {
        refuse_copies(&hosts[name], false);
    }
    create("Certified")
        .await
        .expect("the copy is certified first");
}

/// The only other machine is away, so the leftover revision names no receiver at all.
pub(crate) async fn off_releases_beside_an_absent_learner(
    hosts: &BTreeMap<String, Host>,
    create: impl AsyncFn(&'static str),
) {
    let (_locks, _) = join_learners(hosts).await;
    let _peers = connect_learner(hosts);
    let owner = &hosts["first"];
    reach_all_but(hosts, &["second"]).await;
    drop(transfer::begin(owner).await.unwrap());
    let left = state(owner).await.unwrap();
    assert!(left.dirty.unwrap().replicas.is_empty());
    replicate(owner, false);
    create("Alone").await;
    let now = state(owner).await.unwrap();
    assert!(now.dirty.is_none() && now.clean.is_none(), "{now:?}");
}

/// An archive that stopped half-way is bound to the roster revision. Releasing its revision leaves
/// that number alone, so the next edit can still finish the archive.
pub(crate) async fn off_release_keeps_an_unfinished_archive(
    hosts: &BTreeMap<String, Host>,
    archive: impl AsyncFn(),
    create: impl AsyncFn(&'static str),
) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    for name in ["second", "third"] {
        refuse_copies(&hosts[name], true);
    }
    archive().await;
    let left = state(owner).await.unwrap();
    assert!(left.dirty.is_some());
    assert!(transfer::active_roster(owner, &left).is_err());
    replicate(owner, false);
    transfer::tick(owner).await.unwrap();
    let now = state(owner).await.unwrap();
    assert!(now.dirty.is_none() && now.copies().is_empty(), "{now:?}");
    assert_eq!(now.roster_revision, left.roster_revision);
    create("After").await;
    let now = state(owner).await.unwrap();
    assert!(transfer::active_roster(owner, &now).is_ok());
    assert!(now.dirty.is_none() && now.clean.is_none(), "{now:?}");
}

/// A release that stopped before it withdrew its receipts: nobody counts them as copies, and with
/// copies on the owner makes a real one.
pub(crate) async fn released_receipts_are_no_copies(hosts: &BTreeMap<String, Host>) {
    use goat2_control::state::{HUB_NO_COPY_DIGEST, HubClean, HubReceipt};
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    drop(transfer::begin(owner).await.unwrap());
    let left = state(owner).await.unwrap();
    let dirty = left.dirty.unwrap();
    let receipts = dirty.replicas.iter().map(|replica| HubReceipt {
        generation: left.generation,
        revision: left.revision,
        roster_revision: left.roster_revision,
        operation: dirty.operation.clone(),
        fence: dirty.fence,
        digest: HUB_NO_COPY_DIGEST.into(),
        replica: replica.clone(),
    });
    let receipts = receipts.collect();
    let n = node(owner).unwrap();
    let clean_command = HubCommand::Clean {
        clean: HubClean { receipts },
    };
    propose(&n, clean_command).await.unwrap();
    let now = state(owner).await.unwrap();
    assert!(now.clean.is_some() && now.copies().is_empty());
    assert!(crate::control_plane::hub_ops::standby_copies(&n).is_empty());

    transfer::tick(owner).await.unwrap();
    let receipt = clean(owner).await;
    assert_ne!(receipt.digest, HUB_NO_COPY_DIGEST);
    assert!(
        !transfer::replica_bytes(&hosts[&receipt.replica], &receipt)
            .await
            .is_empty()
    );
    assert!(!crate::control_plane::hub_ops::standby_copies(&n).is_empty());
}
