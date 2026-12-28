//! Artifact links end to end over the guest listener's own router and socket.

use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::ArtifactCapabilities;
use goat2_host_store::artifacts::{ArtifactStoreConfig, CreateArtifact, DeleteArtifact};

use super::*;
use crate::secrets::FileSecretStore;

const TOKEN: &str = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

struct Fixture {
    dir: tempfile::TempDir,
    artifacts: ArtifactStore,
    shares: Arc<ArtifactShares>,
    approved: Arc<ApprovalValues>,
    now: Arc<AtomicU64>,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for task in lock(&self.tasks).drain(..) {
            task.abort();
        }
    }
}

fn open_shares(
    dir: &Path,
    artifacts: &ArtifactStore,
    approved: &Arc<ApprovalValues>,
    now: &Arc<AtomicU64>,
    address: ShareAddress,
) -> Arc<ArtifactShares> {
    let secrets = FileSecretStore::open(dir.join("secrets")).unwrap();
    let now = now.clone();
    Arc::new(
        ArtifactShares::open(
            &dir.join("artifact-shares"),
            &secrets,
            artifacts.clone(),
            approved.clone(),
            address,
            Arc::new(move || now.load(Ordering::SeqCst)),
        )
        .unwrap(),
    )
}

fn fixture_at(address: ShareAddress) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = ArtifactStoreConfig::new(dir.path(), "host-a");
    cfg.limits.min_free_disk_bytes = 0;
    let artifacts = ArtifactStore::open(cfg).unwrap().0;
    let approved = Arc::new(ApprovalValues::default());
    let now = Arc::new(AtomicU64::new(1_000_000));
    let shares = open_shares(dir.path(), &artifacts, &approved, &now, address);
    Fixture {
        dir,
        artifacts,
        shares,
        approved,
        now,
        tasks: Arc::default(),
    }
}

fn fixture() -> Fixture {
    fixture_at(ShareAddress::default())
}

impl Fixture {
    fn create(&self, kind: ArtifactKind, title: &str, text: &str, ai: bool) -> ArtifactId {
        self.artifacts
            .create(CreateArtifact {
                request: None,
                title: title.into(),
                kind,
                project_id: None,
                project_from_thread: false,
                thread_id: None,
                origin: Default::default(),
                capabilities: ArtifactCapabilities {
                    ai,
                    ..Default::default()
                },
                labels: Default::default(),
                text: text.into(),
            })
            .unwrap()
            .artifact
            .artifact_id
    }
    fn run(
        &self,
        id: &ArtifactId,
        action: ArtifactShareAction,
    ) -> Result<ArtifactSharesValue, ShareRefusal> {
        let tasks = self.tasks.clone();
        self.shares.run(id, action, move |t| lock(&tasks).push(t))
    }
    fn review(&self, id: &ArtifactId) -> ArtifactShareReview {
        self.run(id, ArtifactShareAction::Review { version: 1 })
            .unwrap()
            .review
            .unwrap()
    }
    fn share(&self, id: &ArtifactId) -> Result<ArtifactShareLink, ShareRefusal> {
        let action = ArtifactShareAction::Create {
            version: 1,
            review_sha256: self.review(id).review_sha256,
            ttl_ms: DAY_MS,
        };
        let value = self.run(id, action)?;
        let created = value.created.unwrap();
        Ok(value
            .shares
            .into_iter()
            .find(|s| s.snapshot_id == created)
            .unwrap())
    }
}

/// The page address and the secret of a link.
fn split(link: &ArtifactShareLink) -> (String, String) {
    let (page, secret) = link.url.split_once('#').unwrap();
    (page.to_owned(), secret.to_owned())
}

async fn open(link: &ArtifactShareLink) -> reqwest::Response {
    let (page, secret) = split(link);
    let origin = page.strip_suffix(listener::PAGE_ROUTE).unwrap();
    reqwest::Client::new()
        .get(format!("{origin}{}", listener::OPEN_ROUTE))
        .bearer_auth(secret)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_guest_reads_the_reviewed_copy_without_secrets_paths_or_ids() {
    let f = fixture();
    let _known = f.approved.register("hunter-two-hunter");
    let text = format!("token {TOKEN}\nhunter-two-hunter\n/Users/jun/plan.md\nplain\n");
    let id = f.create(
        ArtifactKind::Markdown,
        "Plan /Users/jun hunter-two-hunter",
        &text,
        false,
    );
    let review = f.review(&id);
    assert_eq!(
        review.findings.iter().map(|x| x.line).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert!(review.blocked.is_none());
    let link = f.share(&id).unwrap();
    assert_eq!(link.title, review.shared_title);
    let answer = open(&link).await;
    assert_eq!(answer.status(), 200);
    assert_eq!(answer.headers()["cache-control"], "no-store");
    let body = answer.text().await.unwrap();
    for hidden in [
        TOKEN,
        "hunter-two",
        "jun",
        id.as_str(),
        link.snapshot_id.as_str(),
        "sha256",
        "version",
        "artv_",
    ] {
        assert!(
            !body.to_lowercase().contains(&hidden.to_lowercase()),
            "{hidden}: {body}"
        );
    }
    let copy: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(copy["text"], review.shared_text.unwrap());
    // The page and the link's address say nothing of the artifact either.
    let (page, secret) = split(&link);
    assert!(secret.starts_with("g2s2.") && !page.contains("g2s2"));
    let page = reqwest::get(&page).await.unwrap();
    let policy = page.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(policy.starts_with("default-src 'none'") && policy.contains("frame-ancestors 'none'"));
    let nonce = policy
        .split("'nonce-")
        .nth(1)
        .unwrap()
        .split('\'')
        .next()
        .unwrap()
        .to_owned();
    let html = page.text().await.unwrap();
    assert!(html.contains(&format!("<script nonce=\"{nonce}\">")) && !html.contains("__NONCE__"));
}

#[tokio::test]
async fn a_link_ends_with_revoke_expiry_and_delete_and_is_the_same_when_copied_again() {
    let f = fixture();
    let id = f.create(ArtifactKind::Code, "t", "one", false);
    let other = f.create(ArtifactKind::Code, "t", "two", false);
    let (first, second) = (f.share(&id).unwrap(), f.share(&id).unwrap());
    let kept = f.share(&other).unwrap();
    let listed = f.run(&id, ArtifactShareAction::List {}).unwrap();
    assert_eq!(listed.reach, ArtifactShareReach::ThisMachine);
    assert!(listed.listening);
    assert_eq!(listed.shares.len(), 2);
    assert!(listed.shares.contains(&first) && listed.shares.contains(&second));

    let end = |snapshot: &ArtifactShareLink| ArtifactShareAction::Revoke {
        snapshot_id: snapshot.snapshot_id.clone(),
    };
    // Another artifact's link is not this one's to end.
    f.run(&id, end(&kept)).unwrap();
    assert_eq!(open(&kept).await.status(), 200);
    let left = f.run(&id, end(&first)).unwrap();
    assert_eq!(left.shares, std::slice::from_ref(&second));
    assert_eq!(open(&first).await.status(), 404);
    assert_eq!(open(&second).await.status(), 200);
    // Ending it twice is no error.
    f.run(&id, end(&first)).unwrap();

    f.artifacts
        .delete(&DeleteArtifact {
            request: None,
            artifact_id: other.clone(),
            expected_version: None,
        })
        .unwrap();
    // The host never came to end_for (a crash after the delete): the read refuses all the same.
    assert_eq!(open(&kept).await.status(), 404);
    let late = ArtifactShareAction::Create {
        version: 1,
        review_sha256: "0".repeat(64),
        ttl_ms: DAY_MS,
    };
    assert_eq!(f.run(&other, late).unwrap_err().code, "not_found");
    f.now.fetch_add(DAY_MS, Ordering::SeqCst);
    assert_eq!(open(&second).await.status(), 404);
    assert!(
        f.run(&id, ArtifactShareAction::List {})
            .unwrap()
            .shares
            .is_empty()
    );
}

#[tokio::test]
async fn end_for_revokes_every_link_of_an_artifact() {
    let f = fixture();
    let id = f.create(ArtifactKind::Code, "t", "one", false);
    let link = f.share(&id).unwrap();
    f.shares.end_for(&id);
    assert_eq!(open(&link).await.status(), 404);
}

#[tokio::test]
async fn a_drawn_copy_opens_in_a_locked_frame_that_ends_with_the_link() {
    let f = fixture();
    let id = f.create(
        ArtifactKind::Html,
        "Page",
        "<!doctype html><p>hi</p>",
        false,
    );
    let link = f.share(&id).unwrap();
    let copy: serde_json::Value = open(&link).await.json().await.unwrap();
    assert!(copy.get("text").is_none());
    let (page, _) = split(&link);
    let origin = page.strip_suffix(listener::PAGE_ROUTE).unwrap().to_owned();
    let view = |ticket: &str| {
        reqwest::get(listener::VIEW_ROUTE.replace("{ticket}", ticket).replacen(
            '/',
            &format!("{origin}/"),
            1,
        ))
    };
    let ticket = copy["view"].as_str().unwrap();
    let frame = view(ticket).await.unwrap();
    assert_eq!(frame.status(), 200);
    assert_eq!(frame.headers()["cache-control"], "no-store");
    let policy = frame.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(policy.contains("sandbox allow-scripts allow-forms"));
    assert!(policy.ends_with("frame-ancestors 'self'"));
    assert!(frame.text().await.unwrap().contains("<p>hi</p>"));
    assert_eq!(view(&"0".repeat(64)).await.unwrap().status(), 404);
    let end = ArtifactShareAction::Revoke {
        snapshot_id: link.snapshot_id.clone(),
    };
    f.run(&id, end).unwrap();
    assert_eq!(view(ticket).await.unwrap().status(), 404);
    let again = f.share(&id).unwrap();
    let copy: serde_json::Value = open(&again).await.json().await.unwrap();
    f.now.fetch_add(TICKET_TTL_MS, Ordering::SeqCst);
    assert_eq!(
        view(copy["view"].as_str().unwrap()).await.unwrap().status(),
        404
    );
}

#[tokio::test]
async fn changed_foreign_and_malformed_links_are_the_same_404() {
    let f = fixture();
    let id = f.create(ArtifactKind::Code, "t", "one", false);
    let link = f.share(&id).unwrap();
    let (page, secret) = split(&link);
    let parts: Vec<_> = secret.split('.').collect();
    let elsewhere = fixture();
    let foreign = elsewhere.create(ArtifactKind::Code, "t", "one", false);
    let foreign = split(&elsewhere.share(&foreign).unwrap()).1;
    for bad in [
        String::new(),
        "g2s2".into(),
        format!("g2s1.{}.{}", parts[1], parts[2]),
        format!("g2s2.{}A.{}", parts[1], parts[2]),
        format!("g2s2.{}.{}", parts[1], "A".repeat(43)),
        format!("{secret}.x"),
        "x".repeat(4096),
        foreign,
    ] {
        let mut changed = link.clone();
        changed.url = format!("{page}#{bad}");
        let answer = open(&changed).await;
        assert_eq!(answer.status(), 404, "{bad}");
        assert!(answer.text().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn the_listener_serves_guests_and_nothing_else() {
    let f = fixture();
    let id = f.create(ArtifactKind::Code, "t", "one", false);
    let (page, _) = split(&f.share(&id).unwrap());
    let origin = page.strip_suffix(listener::PAGE_ROUTE).unwrap();
    let client = reqwest::Client::new();
    for path in [
        "/",
        "/health",
        "/ws",
        "/api/artifacts/render/x/index.html",
        "/s/x",
    ] {
        let answer = client.get(format!("{origin}{path}")).send().await.unwrap();
        assert_eq!(answer.status(), 404, "{path}");
    }
    let post = client.post(&page).send().await.unwrap();
    assert_eq!(post.status(), 404);
    // A link in a mail or a chat is a navigation from another site.
    let clicked = client
        .get(&page)
        .header("sec-fetch-site", "cross-site")
        .send();
    assert_eq!(clicked.await.unwrap().status(), 200);
}

#[tokio::test]
async fn a_review_that_no_longer_holds_an_ai_page_and_a_short_life_are_refused() {
    let f = fixture();
    let id = f.create(ArtifactKind::Code, "t", "one", false);
    let review_sha256 = f.review(&id).review_sha256;
    f.artifacts.rename(&id, "Renamed").unwrap();
    let create = |review_sha256: &str, ttl_ms| ArtifactShareAction::Create {
        version: 1,
        review_sha256: review_sha256.into(),
        ttl_ms,
    };
    let refused = |action| f.run(&id, action).unwrap_err().code;
    assert_eq!(
        refused(create(&review_sha256, DAY_MS)),
        "redaction_review_required"
    );
    let now = f.review(&id).review_sha256;
    assert_eq!(
        refused(create(&now, MIN_SHARE_TTL_MS - 1)),
        "invalid_request"
    );
    assert_eq!(refused(create(&now, 91 * DAY_MS)), "invalid_request");
    let ai = f.create(ArtifactKind::Html, "t", "<p>x</p>", true);
    assert_eq!(
        f.review(&ai).blocked,
        Some(ArtifactSnapshotErrorCode::CapabilityNotPublishable)
    );
    assert_eq!(f.share(&ai).unwrap_err().code, "capability_not_publishable");
}

#[tokio::test]
async fn links_keep_their_address_over_a_restart_and_a_taken_one_is_an_error() {
    let f = fixture();
    let id = f.create(ArtifactKind::Code, "t", "one", false);
    let link = f.share(&id).unwrap();
    let stop = || {
        for task in lock(&f.tasks).drain(..) {
            task.abort();
        }
    };
    stop();
    let reopened = || {
        open_shares(
            f.dir.path(),
            &f.artifacts,
            &f.approved,
            &f.now,
            ShareAddress::default(),
        )
    };
    let addr: SocketAddr = {
        let (page, _) = split(&link);
        page[7..].split('/').next().unwrap().parse().unwrap()
    };
    // The aborted task lets go of the port soon, not at once.
    let taken = loop {
        match std::net::TcpListener::bind(addr) {
            Ok(listener) => break listener,
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
        }
    };
    let blocked = reopened();
    let review_sha256 = f.review(&id).review_sha256;
    let create = ArtifactShareAction::Create {
        version: 1,
        review_sha256,
        ttl_ms: DAY_MS,
    };
    let refused = blocked.run(&id, create, |_| panic!("started")).unwrap_err();
    assert_eq!(refused.code, "share_address_in_use");
    let listed = blocked
        .run(&id, ArtifactShareAction::List {}, |_| ())
        .unwrap();
    // The link is still the person's to end, and the window can say that it does not open now.
    assert_eq!(listed.shares, std::slice::from_ref(&link));
    assert!(!listed.listening);
    drop(taken);
    // Looking at the links again is enough once the address is free.
    let tasks = f.tasks.clone();
    let listed = blocked.run(&id, ArtifactShareAction::List {}, move |t| {
        lock(&tasks).push(t)
    });
    assert!(listed.unwrap().listening);
    assert_eq!(open(&link).await.status(), 200);
    stop();
    while std::net::TcpListener::bind(addr).is_err() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let tasks = f.tasks.clone();
    reopened().start(move |t| lock(&tasks).push(t));
    assert_eq!(open(&link).await.status(), 200);
}

#[tokio::test]
async fn a_public_address_is_in_the_link_and_a_host_without_links_does_not_listen() {
    let f = fixture_at(ShareAddress {
        public: PublishGate::from_setting(Some("https://share.example.com/goat/")).unwrap(),
        listen: None,
    });
    let id = f.create(ArtifactKind::Code, "t", "one", false);
    f.shares.start(|_| panic!("no link is live"));
    let link = f.share(&id).unwrap();
    assert!(
        link.url
            .starts_with("https://share.example.com/goat/share/artifact#g2s2.")
    );
    let listed = f.run(&id, ArtifactShareAction::List {}).unwrap();
    assert_eq!(listed.reach, ArtifactShareReach::Public);
}

#[tokio::test]
async fn a_listener_other_machines_reach_is_never_called_local() {
    let reach = |listen: &str| {
        fixture_at(ShareAddress {
            public: PublishGate::default(),
            listen: Some(listen.parse().unwrap()),
        })
        .shares
        .reach()
    };
    assert_eq!(reach("127.0.0.1:0"), ArtifactShareReach::ThisMachine);
    assert_eq!(reach("192.168.0.2:7000"), ArtifactShareReach::Network);
    // Every interface names no address for a link, so it needs a public one.
    let everywhere = "0.0.0.0:0";
    assert_eq!(reach(everywhere), ArtifactShareReach::ThisMachine);
    let f = fixture_at(ShareAddress {
        public: PublishGate::from_setting(Some("https://share.example.com")).unwrap(),
        listen: Some(everywhere.parse().unwrap()),
    });
    assert_eq!(f.shares.reach(), ArtifactShareReach::Public);
    assert!(f.shares.address.listen.is_some());
}

#[tokio::test]
async fn an_idle_connection_ends_and_lets_the_next_guest_in() {
    use tokio::io::AsyncReadExt as _;
    let f = fixture();
    let tcp = listener::bind(loopback(0)).unwrap();
    let addr = tcp.local_addr().unwrap();
    let one =
        crate::gateway::connections::BoundedConnections::new(tcp, 1, Duration::from_millis(300));
    let router = listener::router(f.shares.clone());
    let task = tokio::spawn(async move { axum::serve(one, router).await.unwrap() });
    lock(&f.tasks).push(task);
    let mut idle = tokio::net::TcpStream::connect(addr).await.unwrap();
    let page = reqwest::get(format!("http://{addr}{}", listener::PAGE_ROUTE));
    let page = tokio::time::timeout(Duration::from_secs(20), page).await;
    assert_eq!(page.expect("the slot came free").unwrap().status(), 200);
    let ended = tokio::time::timeout(Duration::from_secs(20), idle.read(&mut [0; 1])).await;
    assert!(matches!(ended.unwrap(), Ok(0) | Err(_)));
}

#[tokio::test]
async fn host_start_ends_links_whose_artifact_went_while_it_was_down() {
    let f = fixture();
    let id = f.create(ArtifactKind::Code, "t", "one", false);
    f.share(&id).unwrap();
    let folder = f.dir.path().join("artifact-shares/snapshots");
    let copies = || std::fs::read_dir(&folder).unwrap().count();
    std::fs::create_dir(folder.join(".staging-left")).unwrap();
    assert_eq!(copies(), 2);
    f.artifacts
        .delete(&DeleteArtifact {
            request: None,
            artifact_id: id,
            expected_version: None,
        })
        .unwrap();
    let again = open_shares(
        f.dir.path(),
        &f.artifacts,
        &f.approved,
        &f.now,
        ShareAddress::default(),
    );
    again.start(|_| panic!("no link is left"));
    assert_eq!(copies(), 0);
}

#[tokio::test]
async fn reading_a_link_often_keeps_one_ticket() {
    let f = fixture();
    let id = f.create(ArtifactKind::Html, "Page", "<p>hi</p>", false);
    let (_, secret) = split(&f.share(&id).unwrap());
    let view = || f.shares.open_link(&secret).unwrap().view.unwrap();
    let first = view();
    assert_eq!(view(), first);
    f.now.fetch_add(TICKET_TTL_MS / 2, Ordering::SeqCst);
    // Renewed while the first still opens the frame it was given for.
    assert_ne!(view(), first);
    assert!(f.shares.open_view(&first).is_ok());
}
