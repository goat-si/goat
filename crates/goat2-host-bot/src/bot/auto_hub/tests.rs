use super::*;

#[test]
fn rolling_upgrade_order_never_decides_the_owner() {
    let stale = Rank {
        latest: 11,
        main: 11,
        members: 0,
    };
    let active = Rank {
        latest: 14,
        main: 13,
        members: 1,
    };
    let mut machines = vec![
        ("first", stale),
        ("second", active),
        ("third", Rank::default()),
    ];
    for _ in 0..machines.len() {
        assert_eq!(winner("first", &machines), Some("second"));
        machines.rotate_left(1);
    }
    assert_eq!(
        winner("second", &[("first", stale), ("second", stale)]),
        Some("second")
    );
    assert_eq!(winner("absent", &[("b", active), ("a", active)]), Some("a"));
}

#[test]
fn enrollment_never_accepts_a_redirect_to_another_record() {
    let pinned = Assignment {
        mesh: "fixture".into(),
        founder: "first".into(),
        origin: "second".into(),
        cluster: uuid::Uuid::new_v4().to_string(),
        operation: uuid::Uuid::new_v4().to_string(),
    };
    let other = Assignment {
        cluster: uuid::Uuid::new_v4().to_string(),
        ..pinned.clone()
    };
    assert!(pinned.accepts("first", &pinned));
    assert!(!pinned.accepts("third", &pinned));
    assert!(!pinned.accepts("first", &other));
    assert_ne!(pinned.digest().unwrap(), other.digest().unwrap());
}

/// The application handshake uses the same typed request dispatcher. Only the authenticated
/// delivery and Raft stream transport are in process. Each host owns its real disk and OpenRaft.
struct Route {
    sender: String,
    remote: std::sync::Weak<ControlPlaneHandle>,
}
impl crate::control_plane::RaftDialer for Route {
    fn dial(&self, target: u64, _addr: &str) -> crate::control_plane::RaftDialFuture {
        let dest = self.remote.upgrade();
        let sender = self.sender.clone();
        Box::pin(async move {
            let dest = dest
                .filter(|d| d.node().is_some_and(|n| n.id() == target))
                .ok_or_else(|| std::io::Error::other("route offline"))?;
            let (client, server) = tokio::io::duplex(256 * 1024);
            tokio::spawn(async move {
                dest.serve_verified_stream(sender, server, std::future::pending())
                    .await;
            });
            Ok(Box::pin(client) as crate::control_plane::BoxedRaftStream)
        })
    }
}

#[derive(Debug)]
pub(super) struct TestMesh {
    pub(super) me: String,
    peers: std::sync::Weak<BTreeMap<String, Host>>,
}

impl TestMesh {
    pub(super) fn mesh(&self) -> Result<Mesh> {
        let hosts = self.peers.upgrade().ok_or("fixture closed")?;
        Ok(Mesh {
            scope: "fixture".into(),
            me: self.me.clone(),
            founder: Some("first".to_owned()),
            peers: hosts
                .keys()
                .filter(|id| **id != self.me)
                .map(|id| (id.clone(), id.clone()))
                .collect(),
            fixtures: Some(hosts),
        })
    }
}

pub(crate) async fn link(a: &Host, b: &Host) -> Arc<BTreeMap<String, Host>> {
    let peers = Arc::new(BTreeMap::from([
        ("first".to_string(), a.clone()),
        ("second".to_string(), b.clone()),
    ]));
    for (here, there, who) in [(a, b, "first"), (b, a, "second")] {
        here.control_plane().attach_transport(
            Arc::new(Route {
                sender: who.into(),
                remote: Arc::downgrade(&there.control_plane()),
            }),
            None,
        );
        let coordinator = &here.bot_services().auto_hub;
        coordinator
            .test_mesh
            .set(TestMesh {
                me: who.to_owned(),
                peers: Arc::downgrade(&peers),
            })
            .unwrap();
        coordinator.wake.notify_one();
    }
    let second = Mesh::current(b).unwrap();
    tokio::time::timeout(Duration::from_secs(50), async {
        loop {
            if state(a).await.is_ok_and(|h| h.owner == "second")
                && state(b).await.is_ok_and(|h| h.roster.len() == 2)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("both desktops joined the elected Hub");
    assert!(
        dispatch(b, &second, "stranger", json(Request::Describe).unwrap())
            .await
            .is_err()
    );
    let h = state(b).await.unwrap();
    let outsider = Request::Switch {
        cluster: node(b).unwrap().lineage().id.clone(),
        generation: h.generation,
        target: "first".into(),
        takeover: false,
    };
    assert!(
        dispatch(b, &second, "stranger", json(outsider).unwrap())
            .await
            .is_err()
    );
    assert_eq!(state(b).await.unwrap().generation, h.generation);
    peers
}

pub(crate) async fn move_home(a: &Host, b: &Host) {
    let mut requested = false;
    let mut last = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        let owner = state(b).await.unwrap();
        if !requested && owner.clean.is_some() {
            match transfer::switch(b, "first", false).await {
                Ok(()) => requested = true,
                Err(err) => last = err,
            }
        }
        if owner.owner == "first"
            && owner.ready()
            && state(a)
                .await
                .is_ok_and(|h| h.ready() && h.owner == "first")
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "switch timed out: {last}, requested={requested}, phase={:?}",
            owner.transfer
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
