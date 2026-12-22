//! Standby copies are a person's opt-in: off by default, and off again without holding any write.
use super::tests::*;
use super::*;

/// Ordinary writes, timers, seals and the coordinator all pass at once and send nothing.
async fn works_without_copies(
    owner: &Host,
    send: &impl AsyncFn(&'static str),
    message: &'static str,
) {
    let before = state(owner).await.unwrap();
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
    assert_eq!(after.dirty.is_some(), before.dirty.is_some());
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
