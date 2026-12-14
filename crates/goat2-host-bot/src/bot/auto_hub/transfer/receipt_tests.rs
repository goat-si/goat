use super::*;

fn manifest() -> Manifest {
    Manifest {
        cluster: "cluster".into(),
        owner: "A".into(),
        rank: rank::Rank::default(),
        revision: 2,
        dirty: HubDirty {
            generation: 3,
            previous_revision: 1,
            roster_revision: 2,
            operation: "snapshot".into(),
            fence: 9,
            replicas: ["B".into(), "C".into()].into(),
        },
        bytes: 3,
        body_hash: hash(b"abc"),
    }
}

#[test]
fn replacement_needs_a_new_durable_receipt_even_with_identical_bytes() {
    let m = manifest();
    let old = m.receipt("C").unwrap();
    let only_c = BTreeSet::from(["C".into()]);
    assert!(replacement(&m.dirty, 1, only_c.clone()).is_err());
    assert!(replacement(&m.dirty, 2, m.dirty.replicas.clone()).is_err());
    let retry = Manifest {
        dirty: replacement(&m.dirty, 2, only_c).unwrap(),
        revision: 3,
        ..m.clone()
    };
    assert!(retry.receipt("B").is_err());
    let expected = retry.receipt("C").unwrap();
    assert_ne!(old.digest, expected.digest);
    assert!(validate_receipt(&expected, "C", old).is_err());
    assert!(validate_receipt(&expected, "C", retry.receipt("C").unwrap()).is_ok());
    let offline = Manifest {
        dirty: replacement(&m.dirty, 2, BTreeSet::new()).unwrap(),
        revision: 3,
        ..m
    };
    assert!(offline.receipt("C").is_err());
}

#[test]
fn manifest_hash_commits_to_source_and_every_receipt_dimension() {
    let m = manifest();
    let a = m.receipt("B").unwrap();
    let b = m.receipt("C").unwrap();
    assert_eq!(a.digest, b.digest);
    assert_ne!(a.replica, b.replica);
    assert!(m.receipt("D").is_err());
    for change in 0..12 {
        let mut stale = m.clone();
        match change {
            0 => stale.cluster.push('x'),
            1 => stale.owner.push('x'),
            2 => stale.revision += 1,
            3 => stale.dirty.generation += 1,
            4 => stale.dirty.previous_revision += 1,
            5 => stale.dirty.roster_revision += 1,
            6 => stale.dirty.operation.push('x'),
            7 => stale.dirty.fence += 1,
            8 => {
                stale.dirty.replicas.remove("C");
            }
            9 => stale.bytes += 1,
            10 => stale.body_hash = hash(b"abd"),
            _ => stale.rank.latest += 1,
        }
        assert_ne!(stale.digest().unwrap(), a.digest);
    }
}

#[test]
fn durable_receipt_drives_control_through_prepare_commit_and_install() {
    use goat2_control::state::{HubClean, HubCommand, HubTransfer};
    use goat2_control::{Command, ControlEntry, ControlState, Response};
    let mut state = ControlState::default();
    state.lineage.n = 1;
    state.lineage.id = "00367b68-60ef-4499-831b-c9af71b92617".into();
    let apply = |state: &mut ControlState, index, cmd: Command| {
        state.apply(
            index,
            &ControlEntry::new(index, &cmd).from_lineage(state.lineage.clone()),
        )
    };
    let accept = |s: &mut ControlState, i, cmd: HubCommand| {
        let result = apply(s, i, cmd.into());
        assert!(matches!(result, Response::HubApplied { .. }), "{result:?}");
    };
    apply(
        &mut state,
        1,
        Command::SetHome {
            machine: "A".into(),
        },
    );
    apply(
        &mut state,
        2,
        Command::PoolMainClaim {
            machine: "A".into(),
            node: 1,
            bot_id: "goat".into(),
        },
    );
    accept(
        &mut state,
        3,
        HubCommand::Initialize {
            owner: "A".into(),
            node: 1,
            roster: [("A/goat".into(), "goat".into())].into(),
        },
    );
    accept(
        &mut state,
        4,
        HubCommand::Assign {
            generation: 1,
            digest: hash(b"assignment"),
        },
    );
    accept(
        &mut state,
        5,
        HubCommand::Reserve {
            generation: 1,
            machine: "B".into(),
            candidate: 2,
        },
    );
    let Response::PoolBrain {
        granted: true,
        lease,
    } = apply(
        &mut state,
        6,
        Command::PoolBrainAcquire {
            machine: "A".into(),
            node: 1,
            ttl_ms: 100,
            wall_ms: 6,
            waited_ms: 0,
        },
    )
    else {
        panic!("missing Hub lease")
    };
    let bytes = vec![7; CHUNK * 2 + 5];
    let manifest = Manifest {
        cluster: state.lineage.id.clone(),
        owner: "A".into(),
        rank: rank::Rank::default(),
        revision: 1,
        dirty: HubDirty {
            generation: 1,
            previous_revision: 0,
            roster_revision: 1,
            operation: "copy".into(),
            fence: lease.fence,
            replicas: ["B".into()].into(),
        },
        bytes: bytes.len(),
        body_hash: hash(&bytes),
    };
    accept(
        &mut state,
        7,
        HubCommand::Dirty {
            dirty: manifest.dirty.clone(),
        },
    );
    let dir = tempfile::tempdir().unwrap();
    {
        let mut db = Store::open(dir.path()).unwrap();
        db.start(
            COPY,
            "stream",
            &encode(&manifest).unwrap(),
            &manifest.body_hash,
            bytes.len(),
        )
        .unwrap();
        for (i, chunk) in bytes.chunks(CHUNK).enumerate() {
            db.append(COPY, "stream", i, chunk, &hash(chunk)).unwrap();
        }
    }
    let (meta, reopened) = Store::open(dir.path())
        .unwrap()
        .load(COPY, "stream")
        .unwrap();
    assert_eq!(reopened, bytes);
    let recovered: Manifest = serde_json::from_slice(&meta).unwrap();
    let receipt = validate_receipt(
        &manifest.receipt("B").unwrap(),
        "B",
        recovered.receipt("B").unwrap(),
    )
    .unwrap();
    accept(
        &mut state,
        8,
        HubCommand::Clean {
            clean: HubClean {
                receipts: vec![receipt.clone()],
            },
        },
    );
    accept(
        &mut state,
        9,
        HubCommand::Prepare {
            transfer: HubTransfer {
                generation: 1,
                roster_revision: 1,
                operation: "switch".into(),
                source: "A".into(),
                target: "B".into(),
                pin: true,
            },
        },
    );
    let commit = HubCommand::Commit {
        generation: 1,
        operation: "switch".into(),
        digest: receipt.digest.clone(),
        roster: [("A/goat".into(), "mapped".into())].into(),
        main: "A/goat".into(),
    };
    assert!(matches!(
        apply(&mut state, 10, commit.clone().into()),
        Response::HubRefused { .. }
    ));
    accept(&mut state, 110, commit);
    assert!(!state.hub.as_ref().unwrap().ready());
    assert_eq!(state.home.as_deref(), Some("B"));
    accept(
        &mut state,
        111,
        HubCommand::Installed {
            generation: 2,
            operation: "switch".into(),
            digest: receipt.digest,
        },
    );
    let hub = state.hub.as_ref().unwrap();
    assert!(hub.ready());
    assert_eq!(hub.roster[&hub.main], "mapped");
}
