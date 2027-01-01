//! open_secret_intake and answer_secret_envelope through two hosts: the phone is paired with A, the asking run is on B,
//! and A passes the sealed answer on without being able to read it.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::{RequestId, SealedSecretEnvelope, SecretIntakeOffer};
use goat2_host::api::SealedSender;
use goat2_host::core::commands::{CallerRun, handle_merge_back_for};
use goat2_host::phones::Phones;
use goat2_host_mesh::secret_intake::{BurnId, BurnSource, IntakeKeys, RevokedSource, SecretIntake};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::secret_seal::{self, Expected, Meta, Offer};

use goat2_host::ws::phone::PhoneDeliveryClient;

use super::phone_answers::{PhoneDoor, paired};
use super::*;

const HUB_PHONE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const OWN_PHONE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

fn identity(seed: u8) -> PenIdentity {
    PenIdentity::from_seeds([seed; 32], [seed + 100; 32]).unwrap()
}

fn text(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn bytes<const N: usize>(text: &str) -> [u8; N] {
    URL_SAFE_NO_PAD.decode(text).unwrap().try_into().unwrap()
}

/// Runs whenever B looks up the key of its own phone, which the intake does before it uses a request up.
type KeyAsked = Arc<std::sync::Mutex<Option<Box<dyn Fn() + Send>>>>;

/// B's keys: its Pen identity, and its one own phone.
struct Keys(KeyAsked);

impl IntakeKeys for Keys {
    fn host_identity(&self) -> Option<PenIdentity> {
        Some(identity(1))
    }
    fn device_sign_pub(&self, id: &str, noise_pub: &str) -> Option<String> {
        if let Some(seen) = self.0.lock().unwrap().as_ref() {
            seen();
        }
        (id == OWN_PHONE && noise_pub == text(identity(3).noise_pub()))
            .then(|| text(identity(3).sign_pub()))
    }
}

struct Asked {
    mesh: Mesh,
    intake: Arc<SecretIntake>,
    key_asked: KeyAsked,
    /// B's own phones.
    own_phones: Arc<Phones>,
    hub_phones: Arc<Phones>,
    thread: ThreadId,
    caller: Caller,
    input: RequestSecretInput,
    request: RequestId,
}

async fn asked() -> Asked {
    asked_for(None).await
}

/// Without `origin` the agent asks for a file.
async fn asked_for(origin: Option<&str>) -> Asked {
    let mesh = Mesh::new().await;
    let pair = |test: &TestHost, id: &str, seed: u8| {
        let phone = identity(seed);
        let list = json!({"phones": [{
            "id": id, "noisePub": text(phone.noise_pub()), "signPub": text(phone.sign_pub()),
            "name": "Phone", "platform": "ios", "pairedAt": "2026-12-01T00:00:00Z",
        }]});
        let dir = test._dir.path();
        std::fs::create_dir_all(dir.join("mesh")).unwrap();
        std::fs::write(dir.join("mesh/phones.json"), list.to_string()).unwrap();
        let phones = test.host.phones_or_init(|| Arc::new(Phones::load(dir)));
        assert!(phones.lists(id, &text(phone.noise_pub())));
        phones
    };
    let hub_phones = pair(&mesh.a, HUB_PHONE, 2);
    let own_phones = pair(&mesh.b, OWN_PHONE, 3);

    let key_asked = KeyAsked::default();
    let intake = Arc::new(SecretIntake::open_in(
        mesh.b._dir.path(),
        Box::new(Keys(key_asked.clone())),
    ));
    let now = mesh.b.host.secret_now_ms();
    intake.watch_phones(&own_phones);
    intake.compare_nodes(&["node-a".to_owned()].into(), now);
    assert!(mesh.b.host.set_secret_intake(intake.clone()));

    let (thread, caller) = running_thread_with_caller(&mesh.b).await;
    let input = RequestSecretInput {
        kind: Some(SecretRequestKindKnown::Secret),
        label: "Webhook secret".into(),
        reason: "Required for task.".into(),
        placeholder: None,
        delivery: origin.is_none().then_some(RequestSecretDelivery::File),
        origin: origin.map(Into::into),
        timeout_ms: Some(30_000),
        client_request_id: Some("sealed-1".into()),
        wait: Some(false),
    };
    let request = match mesh
        .b
        .host
        .mcp()
        .handoff_create(&caller, input.clone())
        .await
    {
        SurfaceResult::NeedsHuman { handoff, .. } => handoff.handoff_id.to_string().into(),
        other => panic!("expected needs_human, got {other:?}"),
    };
    Asked {
        mesh,
        intake,
        key_asked,
        own_phones,
        hub_phones,
        thread,
        caller,
        input,
        request,
    }
}

impl Asked {
    /// The phone paired with A, sending to B through A.
    fn through_hub(&self) -> (&Host, SealedSender, Option<Value>) {
        (&self.mesh.a.host, phone(HUB_PHONE, 2), Some(remote()))
    }

    /// B's own phone, connected to B.
    fn direct(&self) -> (&Host, SealedSender, Option<Value>) {
        (&self.mesh.b.host, phone(OWN_PHONE, 3), None)
    }

    async fn send(
        &self,
        (host, sender, machine): (&Host, SealedSender, Option<Value>),
        kind: &str,
        envelope: Option<&SealedSecretEnvelope>,
    ) -> CommandReply {
        let mut frame = json!({"type": kind, "reqId": "r", "clientRequestId": "c", "threadId": self.thread,
            "requestId": self.request});
        if let Some(machine) = machine {
            frame["machine"] = machine;
        }
        if let Some(envelope) = envelope {
            frame["envelope"] = json!(envelope);
        }
        host.sealed_secret_command(sender, serde_json::from_value(frame).unwrap())
            .await
    }

    async fn offer(&self, from: (&Host, SealedSender, Option<Value>)) -> SecretIntakeOffer {
        let route = match from.2 {
            Some(_) => "hub_forwarded_sealed",
            None => "direct_encrypted",
        };
        let reply = self.send(from, "open_secret_intake", None).await.unwrap();
        let reply = reply.secret_intake.unwrap();
        assert_eq!(json!(reply.route_trust.kind), route);
        reply.offer.unwrap()
    }

    /// Whether B still has the value for the run. It is never in a file.
    fn stored(&self) -> bool {
        assert!(files_containing(self.mesh.b._dir.path(), SECRET_CANARY).is_empty());
        let secrets = self.mesh.b.host.secret_requests().unwrap();
        secrets.saved_ref(&self.thread, &self.request).is_some()
    }

    fn is_open(&self) -> bool {
        let fold = self.mesh.b.host.store().fold(&self.thread).unwrap();
        fold.open_requests
            .iter()
            .any(|open| open.request_id == self.request)
    }

    /// The text of every file of both hosts must stay free of the value, except the delivered file.
    async fn close_and_search(self, delivered: Option<&std::path::Path>) {
        let dirs = [&self.mesh.a, &self.mesh.b].map(|host| host._dir.path().to_path_buf());
        self.mesh.close().await;
        let delivered = delivered.and_then(|file| file.canonicalize().ok());
        for dir in dirs {
            for file in files_containing(&dir, SECRET_CANARY) {
                assert_eq!(file.canonicalize().ok(), delivered, "{}", file.display());
            }
        }
    }
}

fn phone(id: &str, seed: u8) -> SealedSender {
    SealedSender::Phone {
        id: id.into(),
        noise_pub: text(identity(seed).noise_pub()),
    }
}

/// What a phone app does: check the offer against B's known id, seal and sign.
fn seal(
    asked: &Asked,
    offer: &SecretIntakeOffer,
    device: &str,
    seed: u8,
    plain: &str,
) -> SealedSecretEnvelope {
    let meta = &offer.meta;
    let plain_offer = Offer {
        meta: Meta {
            version: meta.version,
            suite: meta.suite.clone(),
            host_id: meta.host_id.clone(),
            thread_id: meta.thread_id.to_string(),
            request_id: meta.request_id.to_string(),
            kind: meta.kind.as_str().into(),
            delivery: meta.delivery.as_ref().map(|d| d.as_str().into()),
            canonical_origin: meta.canonical_origin.clone(),
            expires_at: meta.expires_at,
            intake_pub: bytes(&meta.intake_pub),
        },
        host_sign_pub: bytes(&offer.host_sign_pub),
        host_sig: bytes(&offer.host_sig),
    };
    let expected = Expected {
        host_id: &identity(1).node_id(),
        thread_id: asked.thread.as_str(),
        request_id: asked.request.as_str(),
        kind: "secret",
        delivery: Some("file"),
        canonical_origin: None,
        now_ms: asked.mesh.b.host.secret_now_ms(),
    };
    let checked = secret_seal::verify_offer(plain_offer, &expected).unwrap();
    let signer = identity(seed);
    let sealed = secret_seal::seal(
        &checked,
        device,
        signer.sign_pub(),
        plain.as_bytes(),
        |signed| Ok(signer.sign_ed25519(signed)?),
    )
    .unwrap();
    SealedSecretEnvelope {
        meta: meta.clone(),
        device_id: sealed.device_id,
        device_key_id: text(&sealed.device_key_id),
        ephemeral_pub: text(&sealed.ephemeral_pub),
        nonce: text(&sealed.nonce),
        ciphertext: text(&sealed.ciphertext),
        device_sig: text(&sealed.device_sig),
    }
}

fn save() -> String {
    json!({"type": "save", "secret": SECRET_CANARY}).to_string()
}

fn refused(reply: CommandReply) -> String {
    let error = reply.unwrap_err();
    assert!(!format!("{error:?}").contains(SECRET_CANARY), "{error:?}");
    error.reason
}

#[tokio::test]
async fn a_sealed_answer_passes_through_a_hub_and_reaches_the_run_once() {
    let asked = asked().await;
    let offer = asked.offer(asked.through_hub()).await;
    let envelope = seal(&asked, &offer, HUB_PHONE, 2, &save());
    let reply = asked
        .send(
            asked.through_hub(),
            "answer_secret_envelope",
            Some(&envelope),
        )
        .await
        .unwrap();
    assert_eq!(
        reply.secret_receipt.as_ref().unwrap().request_id,
        asked.request
    );
    assert!(!format!("{reply:?}").contains(SECRET_CANARY));

    let again = asked
        .send(
            asked.through_hub(),
            "answer_secret_envelope",
            Some(&envelope),
        )
        .await;
    assert_eq!(refused(again), "secret_request_not_open");

    let input = asked.input.clone();
    let delivered = match asked
        .mesh
        .b
        .host
        .mcp()
        .handoff_create(&asked.caller, input)
        .await
    {
        SurfaceResult::Ok { value, .. } => {
            std::path::PathBuf::from(value["file"].as_str().unwrap())
        }
        other => panic!("expected the saved file, got {other:?}"),
    };
    assert_eq!(std::fs::read_to_string(&delivered).unwrap(), SECRET_CANARY);
    // The record names A by the id its connection proved.
    let now = asked.mesh.b.host.secret_now_ms();
    assert_eq!(
        asked.intake.revoke(RevokedSource::Node("node-a"), now),
        Ok(1)
    );
    asked.close_and_search(Some(&delivered)).await;
    let _ = std::fs::remove_file(&delivered);
}

#[tokio::test]
async fn a_phone_of_this_machine_answers_directly() {
    let asked = asked().await;
    let offer = asked.offer(asked.direct()).await;
    let envelope = seal(&asked, &offer, OWN_PHONE, 3, &save());
    let reply = asked
        .send(asked.direct(), "answer_secret_envelope", Some(&envelope))
        .await;
    assert!(reply.unwrap().secret_receipt.is_some());
    assert!(!asked.is_open());
    asked.mesh.close().await;
}

#[tokio::test]
async fn an_answer_of_a_phone_that_was_removed_is_never_handed_out() {
    let asked = asked().await;
    let offer = asked.offer(asked.direct()).await;
    let envelope = seal(&asked, &offer, OWN_PHONE, 3, &save());
    asked
        .send(asked.direct(), "answer_secret_envelope", Some(&envelope))
        .await
        .unwrap();
    // Without a Pen service in this test the removal is not confirmed by a node. It counts all the same.
    let _ = asked.own_phones.remove(&[OWN_PHONE.to_owned()]).await;
    let host = &asked.mesh.b.host;
    let again = asked.input.clone();
    let reply = host.mcp().handoff_create(&asked.caller, again).await;
    assert!(
        !matches!(reply, SurfaceResult::Ok { .. }),
        "the run got it: {reply:?}"
    );
    assert!(!format!("{reply:?}").contains(SECRET_CANARY));
    let files = files_containing(asked.mesh.b._dir.path(), SECRET_CANARY);
    let delivered = files
        .iter()
        .filter(|file| file.to_string_lossy().contains("files"));
    assert_eq!(delivered.count(), 0, "{files:?}");
    asked.mesh.close().await;
}

#[tokio::test]
async fn an_answer_that_cannot_be_used_closes_the_request_and_is_not_quoted() {
    let reference = json!({"type": "reference", "reference": {"provider": "1password", "reference": "op://v/i/f"}});
    let unknown = json!({"type": SECRET_CANARY});
    for plain in [
        SECRET_CANARY.to_owned(),
        unknown.to_string(),
        reference.to_string(),
    ] {
        let asked = asked().await;
        let offer = asked.offer(asked.through_hub()).await;
        let envelope = seal(&asked, &offer, HUB_PHONE, 2, &plain);
        let reply = asked
            .send(
                asked.through_hub(),
                "answer_secret_envelope",
                Some(&envelope),
            )
            .await;
        assert_eq!(refused(reply), "invalid_request");
        assert!(!asked.is_open(), "the agent can ask again");
        asked.close_and_search(None).await;
    }
}

#[tokio::test]
async fn an_envelope_that_lost_to_another_answer_leaves_the_request_open() {
    let asked = asked().await;
    let offer = asked.offer(asked.direct()).await;
    let envelope = seal(&asked, &offer, OWN_PHONE, 3, &save());
    let host_id = identity(1).node_id();
    let id = BurnId {
        request_id: asked.request.as_str(),
        thread_id: asked.thread.as_str(),
        target_node_id: &host_id,
        canonical_origin: None,
    };
    let other = BurnSource {
        device: "other",
        key: "key",
        node: None,
    };
    asked
        .intake
        .ledger()
        .unwrap()
        .check_and_burn(&id, "scope", &other, 1)
        .unwrap();
    let reply = asked
        .send(asked.direct(), "answer_secret_envelope", Some(&envelope))
        .await;
    assert_eq!(refused(reply), "already_answered");
    assert!(asked.is_open(), "the first answer may still be on its way");
    asked.mesh.close().await;
}

#[tokio::test]
async fn only_a_listed_phone_with_a_key_gets_an_offer() {
    let asked = asked().await;
    let (a, b) = (&asked.mesh.a.host, &asked.mesh.b.host);
    let through_a = "hub_web_relayed";
    for (host, sender, machine, route) in [
        (b, SealedSender::LocalWindow, None, "local"),
        (b, SealedSender::WebSession, None, "direct_encrypted"),
        (b, SealedSender::Browser, None, "unverified"),
        (b, SealedSender::AccountBrowser, None, "direct_encrypted"),
        (b, phone(HUB_PHONE, 2), None, "direct_encrypted"),
        (b, phone(OWN_PHONE, 2), None, "direct_encrypted"),
        (a, SealedSender::WebSession, Some(remote()), through_a),
        (a, SealedSender::Browser, Some(remote()), through_a),
        (a, phone(OWN_PHONE, 3), Some(remote()), through_a),
    ] {
        let from = || (host, sender.clone(), machine.clone());
        let reply = asked.send(from(), "open_secret_intake", None).await;
        let reply = reply.unwrap().secret_intake.unwrap();
        assert!(reply.offer.is_none(), "{sender:?}");
        assert_eq!(json!(reply.route_trust.kind), route, "{sender:?}");
    }
    // A has no intake of its own.
    let from = (a, phone(HUB_PHONE, 2), None);
    let here = asked.send(from, "open_secret_intake", None).await;
    assert_eq!(refused(here), "not_available");

    // With a real envelope, a sender without a key is still refused.
    let offer = asked.offer(asked.direct()).await;
    let envelope = seal(&asked, &offer, OWN_PHONE, 3, &save());
    for (host, machine) in [(b, None), (a, Some(remote()))] {
        let from = (host, SealedSender::LocalWindow, machine);
        let reply = asked
            .send(from, "answer_secret_envelope", Some(&envelope))
            .await;
        assert_eq!(refused(reply), "not_allowed");
    }
    assert!(asked.is_open());

    // The window of this computer comes in through the WebSocket.
    let mut ws = asked.mesh.connect().await;
    let frame = json!({"type": "open_secret_intake", "reqId": "ui", "clientRequestId": "ui", "threadId": asked.thread,
        "machine": remote(), "requestId": asked.request});
    let reply = command(&mut ws, frame).await;
    let trust = &reply["secretIntake"]["routeTrust"];
    assert_ne!(trust["kind"], through_a, "{reply}");
    assert!(reply["secretIntake"]["offer"].is_null(), "{reply}");
    drop(ws);
    asked.mesh.close().await;
}

const ITEM_CANARY: &str = "Billing-Item-Name-4417";

impl Asked {
    /// Saves an item for the request's site on B and returns its id.
    async fn save_item(&self) -> String {
        let frame = json!({"type": "create_secret", "reqId": "s", "clientRequestId": "s", "name": ITEM_CANARY,
            "scope": "provider", "domain": "shop.example", "value": SECRET_CANARY});
        let host = &self.mesh.b.host;
        let saved = host.command(serde_json::from_value(frame).unwrap()).await;
        saved.unwrap().secret.unwrap().id
    }

    fn pick(&self, item: &str, machine: Option<Value>) -> Value {
        let mut frame = json!({"type": "answer_secret_request", "reqId": "pick", "clientRequestId": "pick",
            "threadId": self.thread, "requestId": self.request,
            "answer": {"type": "reference", "reference": {"provider": "local_vault", "reference": item}}});
        if let Some(machine) = machine {
            frame["machine"] = machine;
        }
        frame
    }
}

#[tokio::test]
async fn only_the_persons_own_devices_are_offered_saved_items() {
    let asked = asked_for(Some("https://shop.example")).await;
    let id = asked.save_item().await;
    let (a, b) = (&asked.mesh.a.host, &asked.mesh.b.host);
    for (host, sender, machine, offered) in [
        (b, SealedSender::LocalWindow, None, true),
        (b, phone(OWN_PHONE, 3), None, true),
        (b, SealedSender::WebSession, None, false),
        (b, SealedSender::Browser, None, false),
        (b, SealedSender::AccountBrowser, None, false),
        (a, SealedSender::LocalWindow, Some(remote()), false),
        (a, phone(HUB_PHONE, 2), Some(remote()), false),
    ] {
        let from = (host, sender.clone(), machine);
        let reply = asked.send(from, "open_secret_intake", None).await.unwrap();
        assert!(!format!("{reply:?}").contains(ITEM_CANARY), "{sender:?}");
        let intake = json!(reply.secret_intake.unwrap());
        assert!(intake.get("vaultSkip").is_none(), "{intake}");
        let choice = json!([{"id": id, "name": ITEM_CANARY, "origin": "https://shop.example", "provider": "local_vault"}]);
        let expected = offered.then_some(&choice);
        assert_eq!(intake.get("vaultChoices"), expected, "{sender:?}");
        assert!(!intake.to_string().contains(SECRET_CANARY));
    }

    // Agents read the thread folder, and ask for the state of their own request.
    let threads = asked.mesh.b._dir.path().join("threads");
    assert!(files_containing(&threads, ITEM_CANARY).is_empty());
    let (mcp, input) = (b.mcp(), asked.input.clone());
    let state = mcp.handoff_create(&asked.caller, input).await;
    assert!(!format!("{state:?}").contains(ITEM_CANARY), "{state:?}");
    asked.mesh.close().await;
}

/// A hub may answer with a typed value. If it could name an item, it would decide which saved value the agent gets.
#[tokio::test]
async fn a_saved_item_is_picked_on_its_own_machine_and_never_through_another() {
    let asked = asked_for(Some("https://shop.example")).await;
    let id = asked.save_item().await;
    let mut hub = asked.mesh.connect().await;
    send(&mut hub, asked.pick(&id, Some(remote()))).await;
    let refused = command_result(&mut hub, "pick").await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["reason"], "not_allowed", "{refused}");
    drop(hub);
    assert!(asked.is_open());

    let b = &asked.mesh.b.host;
    let picked = |item: &str| b.command(serde_json::from_value(asked.pick(item, None)).unwrap());
    let missing = picked("sec_00000000000000000000000000000000").await;
    assert_eq!(missing.unwrap_err().reason, "reference_unreadable");
    assert!(asked.is_open());
    let reply = picked(&id).await.unwrap();
    assert!(!format!("{reply:?}").contains(SECRET_CANARY));
    assert!(!asked.is_open());
    let (mcp, input) = (b.mcp(), asked.input.clone());
    let state = mcp.handoff_create(&asked.caller, input).await;
    assert!(matches!(state, SurfaceResult::Ok { .. }), "{state:?}");
    assert!(!format!("{state:?}").contains(SECRET_CANARY), "{state:?}");
    let threads = asked.mesh.b._dir.path().join("threads");
    for canary in [ITEM_CANARY, SECRET_CANARY] {
        assert!(files_containing(&threads, canary).is_empty());
    }
    asked.mesh.close().await;
}

/// Behind a proxy the host cannot tell whose browser it is.
#[tokio::test]
async fn a_browser_that_the_host_cannot_place_cannot_pick_a_saved_item() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    let asked = asked_for(Some("https://shop.example")).await;
    let url = format!("{}?token=ui-token", asked.mesh.url);
    let mut request = url.into_client_request().unwrap();
    let headers = request.headers_mut();
    headers.insert("x-forwarded-for", "203.0.113.7".parse().unwrap());
    let mut ws = tokio_tungstenite::connect_async(request).await.unwrap().0;
    send(&mut ws, asked.pick("sec_1", None)).await;
    let reply = command_result(&mut ws, "pick").await;
    assert_eq!(reply["error"]["reason"], "not_allowed", "{reply}");
    drop(ws);
    asked.mesh.close().await;
}

fn page_login() -> serde_json::Value {
    json!({"origin": "https://login.example", "username": "ann", "password": SECRET_CANARY})
}

fn new_key() -> serde_json::Value {
    json!({"name": "NEW_KEY", "content": {"type": "api_key", "value": SECRET_CANARY}})
}

#[tokio::test]
async fn only_a_person_uses_the_vault_commands() {
    let asked = asked_for(Some("https://shop.example")).await;
    let id = asked.save_item().await;
    let ask = async |sender, kind: &str| {
        let frame = json!({"type": kind, "reqId": "r", "clientRequestId": "c", "id": id, "field": "value",
            "threadId": asked.thread, "value": SECRET_CANARY, "patch": {"agentAccess": "auto_use"},
            "password": SECRET_CANARY, "login": page_login(), "replace": false, "item": new_key()});
        let frame = serde_json::from_value::<ClientFrame>(frame).unwrap();
        let host = &asked.mesh.b.host;
        match frame.is_local_window_vault() {
            true => host.sealed_secret_command(sender, frame).await,
            false => host.vault_command(sender, frame).await,
        }
    };
    let (window, own_phone) = (SealedSender::LocalWindow, phone(OWN_PHONE, 3));
    let (web, refused_here) = (SealedSender::WebSession, "not_allowed");
    let confirm = "confirmation_required";
    for (sender, kind, reason) in [
        (web.clone(), "update_secret_metadata", "not_allowed"),
        (web, "create_vault_item", "not_allowed"),
        (SealedSender::AccountBrowser, "lock_vault", refused_here),
        (SealedSender::Browser, "change_vault_password", refused_here),
        (own_phone.clone(), "save_vault_login", "not_allowed"),
        (own_phone.clone(), "check_vault_login", "not_allowed"),
        (SealedSender::Browser, "list_vault_audit", "not_allowed"),
        (own_phone.clone(), "reveal_secret_field", "not_allowed"),
        (own_phone.clone(), "unlock_vault", "not_allowed"),
        // This computer cannot ask the person to confirm yet.
        (window.clone(), "reveal_secret_field", confirm),
        (window.clone(), "unlock_vault", confirm),
        // Nothing could unlock a Vault without a passphrase again.
        (window.clone(), "lock_vault", "not_available"),
        (window.clone(), "scrub_thread_secret", "not_available"),
    ] {
        let refused = ask(sender, kind).await.unwrap_err();
        assert_eq!(refused.reason, reason, "{kind}");
    }
    let changed = ask(own_phone.clone(), "update_secret_metadata").await;
    let changed = json!(changed.unwrap().secret.unwrap());
    assert_eq!(changed["vault"]["agentAccess"], "auto_use");
    let history = ask(own_phone, "list_vault_audit").await.unwrap();
    let history = json!(history.vault.unwrap());
    assert_eq!(history["entries"][0]["action"], "changed", "{history}");
    for (kind, answer) in [
        (
            "check_vault_login",
            json!({"type": "login_state", "state": "new"}),
        ),
        (
            "save_vault_login",
            json!({"type": "login_saved", "outcome": "created"}),
        ),
        (
            "check_vault_login",
            json!({"type": "login_state", "state": "same"}),
        ),
    ] {
        let reply = ask(window.clone(), kind).await.unwrap();
        assert_eq!(json!(reply.vault.unwrap()), answer);
    }
    // Every window hears of a change that can lock the Vault or make it lockable.
    let mut status = asked.mesh.b.host.watch_admission();
    status.borrow_and_update();
    let created = ask(phone(OWN_PHONE, 3), "create_vault_item").await.unwrap();
    assert!(status.has_changed().unwrap());
    let held = ask(window.clone(), "hold_composer_secret").await.unwrap();
    let held = json!(held.vault.unwrap());
    assert!(held["heldId"].as_str().unwrap().starts_with("secret-ref:"));
    let nowhere = json!({"type": "hold_composer_secret", "reqId": "r", "clientRequestId": "c", "threadId": "thr_none", "value": "v"});
    let nowhere = serde_json::from_value(nowhere).unwrap();
    let refused = asked.mesh.b.host.vault_command(window, nowhere).await;
    assert_eq!(refused.unwrap_err().reason, "thread_not_found");
    let created = json!(created.secret.unwrap());
    assert_eq!(created["vault"]["itemKind"], "api_key");
    assert!(!created.to_string().contains(SECRET_CANARY), "{created}");
    asked.mesh.close().await;
}

/// Every frame about secrets, with the reason an agent run gets. A new frame fails here until it is added.
const SECRET_FRAMES: [(&str, &str); 22] = [
    ("answer_secret_envelope", "not_available"),
    ("answer_secret_request", "not_allowed"),
    ("change_vault_password", "not_available"),
    ("check_vault_login", "not_available"),
    ("create_secret", "not_allowed"),
    ("create_vault_item", "not_available"),
    ("hold_composer_secret", "not_available"),
    ("list_secrets", "not_allowed"),
    ("list_vault_audit", "not_available"),
    ("lock_vault", "not_available"),
    ("machine_check", "not_available"),
    ("open_secret_intake", "not_available"),
    ("remote_vault", "not_available"),
    ("reveal_secret_field", "not_available"),
    ("revoke_secret", "not_allowed"),
    ("rotate_secret", "not_allowed"),
    ("save_vault_login", "not_available"),
    ("scrub_thread_secret", "not_available"),
    ("secret_providers", "not_allowed"),
    ("unlock_vault", "not_available"),
    ("update_secret_metadata", "not_available"),
    ("vault_totp_code", "not_available"),
];

#[tokio::test]
async fn an_agent_run_can_use_no_command_about_secrets() {
    let asked = asked().await;
    let offer = asked.offer(asked.direct()).await;
    let envelope = seal(&asked, &offer, OWN_PHONE, 3, &save());
    for (kind, reason) in SECRET_FRAMES {
        for machine in [None, Some(remote())] {
            let mut frame = json!({"type": kind, "reqId": "r", "clientRequestId": "c", "threadId": asked.thread,
                "requestId": asked.request, "answer": {"type": "save", "secret": SECRET_CANARY}, "envelope": envelope,
                "id": "sec_1", "name": "TOKEN", "scope": "global", "value": SECRET_CANARY,
                "field": "password", "patch": {}, "passphrase": SECRET_CANARY, "password": SECRET_CANARY,
                "login": page_login(), "replace": true, "item": new_key()});
            match kind {
                "machine_check" => frame["request"] = json!({"op": "start"}),
                "remote_vault" => {
                    frame["action"] = json!({"type": "run_there", "vaultHost": {"nodeId": "a", "name": "A"}, "itemId": "sec_1"});
                }
                "secret_providers" => frame["request"] = json!({"op": "list"}),
                _ => {}
            }
            if let Some(machine) = machine
                && kind != "machine_check"
            {
                frame["machine"] = machine;
            }
            let run = CallerRun {
                thread_id: asked.thread.clone(),
                run_id: goat2_contracts::RunId::new("run_1"),
                process_generation: 0,
            };
            let frame = serde_json::from_value(frame).unwrap();
            let reply = handle_merge_back_for(&asked.mesh.b.host, frame, Some(run)).await;
            assert_eq!(refused(reply), reason, "{kind}");
        }
    }
    assert!(asked.is_open());
    let dir = asked.mesh.b._dir.path();
    assert!(files_containing(dir, SECRET_CANARY).is_empty());

    let source = std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../goat2-contracts/src/subscribe"
    ));
    let mut in_contracts = BTreeSet::new();
    let mut pending_dirs = vec![source];
    while let Some(dir) = pending_dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending_dirs.push(path);
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for line in text.lines() {
                let Some(name) = line
                    .strip_prefix("            ")
                    .and_then(|l| l.strip_suffix(" {"))
                else {
                    continue;
                };
                let is_name =
                    name.chars().all(char::is_alphanumeric) && name.starts_with(char::is_uppercase);
                if is_name
                    && (name.contains("Secret") || name.contains("Vault") || name == "MachineCheck")
                {
                    let snake = name.chars().fold(String::new(), |mut out, c| {
                        if c.is_uppercase() && !out.is_empty() {
                            out.push('_');
                        }
                        out.extend(c.to_lowercase());
                        out
                    });
                    in_contracts.insert(snake);
                }
            }
        }
    }
    let listed: BTreeSet<String> = SECRET_FRAMES
        .iter()
        .map(|(kind, _)| (*kind).into())
        .collect();
    assert_eq!(in_contracts, listed);
    asked.mesh.close().await;
}

/// A phone is removed after it answered and before the run used the value. The value goes at once, before its time is over.
#[tokio::test]
async fn a_revoked_unused_answer_is_deleted_at_once() {
    let asked = asked().await;
    let offer = asked.offer(asked.direct()).await;
    let envelope = seal(&asked, &offer, OWN_PHONE, 3, &save());
    asked
        .send(asked.direct(), "answer_secret_envelope", Some(&envelope))
        .await
        .unwrap();
    assert!(asked.stored());

    let _ = asked.own_phones.remove(&[OWN_PHONE.to_owned()]).await;

    assert!(
        !asked.stored(),
        "the value of a removed phone is still there"
    );
    let card = asked.mesh.b.host.store().card(&asked.thread).unwrap();
    let scope = card.project_id.map_or_else(
        || format!("thread:{}", asked.thread),
        |id| format!("project:{id}"),
    );
    let now = asked.mesh.b.host.secret_now_ms();
    assert_eq!(asked.intake.check_scope(&scope, now), Ok(()));
    asked.close_and_search(None).await;
}

/// The plain answer that both apps send, over a real phone connection. Says whether B has it.
async fn answer_plainly(
    asked: &Asked,
    from: (&Host, &Arc<Phones>),
    (id, seed): (&str, u8),
    machine: Option<Value>,
) -> bool {
    let key = text(identity(seed).noise_pub());
    let reply = plain_reply(asked, from, paired((id, &key)), machine).await;
    assert_eq!(reply["ok"], true, "{reply}");
    asked.stored()
}

async fn plain_reply(
    asked: &Asked,
    from: (&Host, &Arc<Phones>),
    client: PhoneDeliveryClient,
    machine: Option<Value>,
) -> Value {
    let mut frame = json!({"type": "answer_secret_request", "reqId": "plain", "clientRequestId": "plain",
        "threadId": asked.thread, "requestId": asked.request, "answer": {"type": "save", "secret": SECRET_CANARY}});
    if let Some(machine) = machine {
        frame["machine"] = machine;
    }
    reply_to(from, client, frame).await
}

async fn reply_to(
    (host, phones): (&Host, &Arc<Phones>),
    client: PhoneDeliveryClient,
    frame: Value,
) -> Value {
    let door = PhoneDoor::open_for(Arc::new(host.clone()), phones.clone());
    let mut ws = door.connect(client).await;
    let id = frame["reqId"].clone();
    send(&mut ws, frame).await;
    let reply = receive_matching(&mut ws, |reply| reply["reqId"] == id).await;
    assert_eq!(reply["type"], "command_result", "{reply}");
    reply
}

/// GOAT web that is signed in with the account is never in the phone list, so its answer must not wait for one. Saved
/// items are for paired phones.
#[tokio::test]
async fn a_browser_of_the_same_account_types_an_answer_and_picks_no_saved_item() {
    let asked = asked_for(Some("https://shop.example")).await;
    let id = asked.save_item().await;
    let web = PhoneDeliveryClient::Client(goat2_mesh::pen::ServiceClient {
        id: "web-acct:user_1:0123456789abcdef".into(),
        noise_pub: text(identity(7).noise_pub()),
        account_verified: true,
    });
    let own = (&asked.mesh.b.host, &asked.own_phones);
    let picked = reply_to(own, web.clone(), asked.pick(&id, None)).await;
    assert_eq!(picked["error"]["reason"], "not_allowed", "{picked}");
    assert!(asked.is_open());
    let reply = plain_reply(&asked, own, web, None).await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(asked.stored());
    asked.mesh.close().await;
}

/// The window answered first. A phone that comes late and is removed takes nothing of that along.
#[tokio::test]
async fn a_late_plain_answer_does_not_put_the_first_one_at_risk() {
    let asked = asked().await;
    let own = (&asked.mesh.b.host, &asked.own_phones);
    let frame = json!({"type": "answer_secret_request", "reqId": "w", "clientRequestId": "w", "threadId": asked.thread,
        "requestId": asked.request, "answer": {"type": "save", "secret": SECRET_CANARY}});
    let window = WsHost::command(own.0, serde_json::from_value(frame).unwrap()).await;
    window.unwrap();
    let key = text(identity(3).noise_pub());
    let late = plain_reply(&asked, own, paired((OWN_PHONE, &key)), None).await;
    assert_eq!(late["error"]["reason"], "already_answered", "{late}");

    let _ = asked.own_phones.remove(&[OWN_PHONE.to_owned()]).await;

    assert!(asked.stored());
    asked.mesh.close().await;
}

/// A directly connected phone sends its answer as it is, inside the Pen session. Removing the phone deletes it as well.
#[tokio::test]
async fn a_plain_answer_of_a_removed_phone_is_deleted_at_once() {
    let asked = asked().await;
    let own = (&asked.mesh.b.host, &asked.own_phones);
    assert!(answer_plainly(&asked, own, (OWN_PHONE, 3), None).await);

    let _ = asked.own_phones.remove(&[OWN_PHONE.to_owned()]).await;

    assert!(
        !asked.stored(),
        "the value of a removed phone is still there"
    );
    asked.close_and_search(None).await;
}

/// The person trusted the hub with a plain answer. When the hub leaves the mesh, what it passed on goes too, and a phone
/// of this machine that leaves takes nothing of it along.
#[tokio::test]
async fn a_plain_answer_of_a_removed_hub_is_deleted_at_once() {
    let asked = asked().await;
    let hub = (&asked.mesh.a.host, &asked.hub_phones);
    let machine = Some(remote());
    assert!(answer_plainly(&asked, hub, (HUB_PHONE, 2), machine).await);
    let _ = asked.own_phones.remove(&[OWN_PHONE.to_owned()]).await;
    assert!(asked.stored());

    let now = asked.mesh.b.host.secret_now_ms();
    asked.intake.compare_nodes(&BTreeSet::new(), now);

    assert!(!asked.stored(), "the value of a removed hub is still there");
    asked.close_and_search(None).await;
}

/// The answer counts as in progress before its request is used up. Otherwise a phone that is removed in between has
/// nothing stored yet, its answer counts as gone, and is stored after that.
#[tokio::test]
async fn an_answer_is_in_progress_before_its_request_is_used_up() {
    let asked = asked().await;
    let offer = asked.offer(asked.direct()).await;
    let envelope = seal(&asked, &offer, OWN_PHONE, 3, &save());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (host, thread, request, log) = (
        asked.mesh.b.host.clone(),
        asked.thread.clone(),
        asked.request.clone(),
        seen.clone(),
    );
    *asked.key_asked.lock().unwrap() = Some(Box::new(move || {
        let busy = host.has_in_flight_secret_answer(&thread, &request);
        log.lock().unwrap().push(busy);
    }));
    let reply = asked
        .send(asked.direct(), "answer_secret_envelope", Some(&envelope))
        .await;
    *asked.key_asked.lock().unwrap() = None;
    reply.unwrap();
    let seen = seen.lock().unwrap().clone();
    assert!(
        !seen.is_empty() && seen.iter().all(|busy| *busy),
        "{seen:?}"
    );
    asked.mesh.close().await;
}

/// A target from before sealed answers. The phone needs a report of the route, or it could not even offer to trust the
/// hub. A sealed answer still goes nowhere.
#[tokio::test]
async fn an_older_target_gets_a_route_report_without_an_offer() {
    use std::sync::atomic::Ordering;
    let asked = asked().await;
    let offer = asked.offer(asked.through_hub()).await;
    let envelope = seal(&asked, &offer, HUB_PHONE, 2, &save());
    let (hub, dialer) = (&asked.mesh.a.host, &asked.mesh.dialer);
    let to_older = |kind: &'static str, envelope: Option<SealedSecretEnvelope>| {
        dialer.cut();
        dialer.decoy_next.store(true, Ordering::SeqCst);
        let asked = &asked;
        async move {
            asked
                .send(
                    (hub, phone(HUB_PHONE, 2), Some(remote())),
                    kind,
                    envelope.as_ref(),
                )
                .await
        }
    };
    let reply = to_older("open_secret_intake", None).await.unwrap();
    let reply = reply.secret_intake.unwrap();
    assert!(reply.offer.is_none());
    assert_eq!(json!(reply.route_trust.kind), "hub_web_relayed");
    let answer = to_older("answer_secret_envelope", Some(envelope)).await;
    assert_eq!(refused(answer), "remote_outdated");
    assert!(!dialer.decoy_got_frame.load(Ordering::SeqCst));
    assert!(asked.is_open());
    asked.mesh.close().await;
}
