// R-D phones slice 3b: subscribe_phones carries the list, then every pairing still waiting, then pairings as they
// start and end (included from ws/mod.rs tests).
use super::*;

const INVITE: &str = "0Fh_z1uKAGoODu_-";
const KEY_A: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
const KEY_B: &str = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";

async fn next(rx: &mut mpsc::UnboundedReceiver<Outgoing>) -> serde_json::Value {
    let text = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("a frame")
        .expect("open")
        .into_text();
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn a_waiting_pairing_is_shown_on_subscribe_and_pairings_follow_live() {
    let phones = Arc::new(crate::phones::Phones::in_memory());
    phones.live_invite_for_test(INVITE);
    let (first, _) = phones
        .start_pairing(INVITE, KEY_A, "123456".into(), "Pixel".into(), "android".into(), None)
        .unwrap();
    let (raw, mut rx) = mpsc::unbounded_channel();
    let feed = tokio::spawn(phones_feed(phones.clone(), Tx::new(raw, 1 << 20), "p".into(), true));

    let list = next(&mut rx).await;
    assert_eq!((list["type"].as_str(), list["phones"].clone()), (Some("phones"), json!([])));
    let shown = next(&mut rx).await;
    assert_eq!(shown["type"], "phone_pairing");
    assert_eq!(shown["pairingId"], first.as_str());
    assert_eq!(shown["inviteId"], INVITE);
    assert_eq!(shown["code"], "123456");

    let (second, _) = phones
        .start_pairing(INVITE, KEY_B, "654321".into(), "iPad".into(), "ios".into(), None)
        .unwrap();
    let started = next(&mut rx).await;
    assert_eq!((started["type"].as_str(), started["pairingId"].as_str()), (Some("phone_pairing"), Some(second.as_str())));

    phones.answer(&first, false).await.unwrap();
    let ended = next(&mut rx).await;
    assert_eq!(ended["type"], "phone_pairing_ended");
    assert_eq!(ended["pairingId"], first.as_str());
    assert_eq!(ended["outcome"], "declined");

    // accepting burns the invite (#5642): its end follows the pairing's, and the list (its own watch) comes in any order
    phones.answer(&second, true).await.unwrap();
    let seen = [next(&mut rx).await, next(&mut rx).await, next(&mut rx).await];
    let at = |kind: &str| seen.iter().position(|f| f["type"] == kind).unwrap_or_else(|| panic!("no {kind} in {seen:?}"));
    assert_eq!(seen[at("phone_pairing_ended")]["outcome"], "accepted");
    assert_eq!(seen[at("phones")]["phones"][0]["name"], "iPad");
    let invite_end = &seen[at("phone_invite_ended")];
    assert_eq!((invite_end["inviteId"].as_str(), invite_end["reason"].as_str()), (Some(INVITE), Some("used")));
    assert!(at("phone_pairing_ended") < at("phone_invite_ended"));
    feed.abort();
}


/// #5642: the live invite ending reaches the desktop as phone_invite_ended, carrying only its hashed id and why (never the
/// QR's link).
#[tokio::test]
async fn a_cancelled_live_invite_is_sent_as_phone_invite_ended() {
    let phones = Arc::new(crate::phones::Phones::in_memory());
    phones.live_invite_for_test(INVITE);
    let (raw, mut rx) = mpsc::unbounded_channel();
    let feed = tokio::spawn(phones_feed(phones.clone(), Tx::new(raw, 1 << 20), "p".into(), true));
    assert_eq!(next(&mut rx).await["type"], "phones");

    phones.cancel_invite(INVITE).await.unwrap();
    assert_eq!(
        next(&mut rx).await,
        json!({ "type": "phone_invite_ended", "subId": "p", "inviteId": INVITE, "reason": "cancelled" })
    );
    feed.abort();
}

/// #5642: a feed that fell behind sends again every invite end the host still keeps, so an end pushed out of the event
/// channel by later pairing events still drops its QR. 30 invites each start a pairing and end (3 events apiece) while
/// the feed cannot run; the channel keeps the last 64 events, so the first invites' ends reach the feed only through the
/// re-send.
#[tokio::test]
async fn a_lagged_feed_sends_every_kept_invite_end_again() {
    let phones = Arc::new(crate::phones::Phones::in_memory());
    let (raw, mut rx) = mpsc::unbounded_channel();
    let feed = tokio::spawn(phones_feed(phones.clone(), Tx::new(raw, 1 << 20), "p".into(), true));
    assert_eq!(next(&mut rx).await["type"], "phones");

    // no await in this loop: on the current-thread test runtime the feed runs only after it, and has fallen behind
    let invites: Vec<String> = (0..30).map(|i| format!("{i:0>16}")).collect();
    for invite in &invites {
        phones.live_invite_for_test(invite);
        phones
            .start_pairing(invite, KEY_A, "123456".into(), "Pixel".into(), "android".into(), None)
            .unwrap();
        phones.detach();
    }

    let mut ended = std::collections::BTreeSet::new();
    while ended.len() < invites.len() {
        let frame = next(&mut rx).await;
        if frame["type"] == "phone_invite_ended" {
            assert_eq!(frame["reason"], "ended");
            ended.insert(frame["inviteId"].as_str().unwrap().to_owned());
        }
    }
    assert_eq!(ended.into_iter().collect::<Vec<_>>(), invites);
    feed.abort();
}
/// The digits of a machine check reach the window of this computer. A browser with the UI token gets the same feed without
/// them, and does not count as an open window.
#[tokio::test]
async fn only_the_local_window_is_shown_the_digits_of_a_machine_check() {
    use goat2_host_mesh::machine_check::{MachineCheckError, MachineChecks};
    use goat2_pen_proto::{identity::PenIdentity, machine_check::MachineKeys};
    let phones = Arc::new(crate::phones::Phones::in_memory());
    phones.serve_machine_checks(MachineChecks::new(Box::new(|| {
        let id = PenIdentity::from_seeds([1; 32], [2; 32]).ok()?;
        Some(MachineKeys { sign_pub: *id.sign_pub(), noise_pub: *id.noise_pub() })
    })));
    let feed = |local_window: bool| {
        let (raw, rx) = mpsc::unbounded_channel();
        (tokio::spawn(phones_feed(phones.clone(), Tx::new(raw, 1 << 20), "p".into(), local_window)), rx)
    };
    let checks = phones.machine_checks().unwrap();

    let (browser, mut browser_rx) = feed(false);
    assert_eq!(next(&mut browser_rx).await["type"], "phones");
    assert_eq!(checks.start(KEY_A, "Pixel", 0), Err(MachineCheckError::NoWindow));

    let (window, mut window_rx) = feed(true);
    assert_eq!(next(&mut window_rx).await["type"], "phones");
    let goat2_contracts::MachineCheckReply::Opened { run_id, .. } = checks.start(KEY_A, "Pixel", 0).unwrap() else {
        panic!("not opened")
    };
    checks.reveal(KEY_A, &run_id, KEY_B).unwrap();
    let shown = next(&mut window_rx).await;
    assert_eq!((shown["type"].as_str(), shown["runId"].as_str()), (Some("machine_check_code"), Some(run_id.as_str())));
    assert_eq!((shown["phoneName"].as_str(), shown["code"].as_str().map(str::len)), (Some("Pixel"), Some(6)));

    // A window that opens now shows the same digits.
    let (late, mut late_rx) = feed(true);
    assert_eq!(next(&mut late_rx).await["type"], "phones");
    assert_eq!(next(&mut late_rx).await["code"], shown["code"]);

    checks.end(None, &run_id).unwrap();
    for rx in [&mut window_rx, &mut late_rx] {
        assert_eq!(next(rx).await, json!({ "type": "machine_check_ended", "subId": "p", "runId": run_id }));
    }
    // Something the browser does get, so its silence before it is proven.
    phones.live_invite_for_test(INVITE);
    phones.cancel_invite(INVITE).await.unwrap();
    assert_eq!(next(&mut browser_rx).await["type"], "phone_invite_ended");
    for feed in [browser, window, late] {
        feed.abort();
    }
}
