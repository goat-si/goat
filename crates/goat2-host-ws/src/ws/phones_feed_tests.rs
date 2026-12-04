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
    let feed = tokio::spawn(phones_feed(phones.clone(), Tx::new(raw, 1 << 20), "p".into()));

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

    phones.answer(&second, true).await.unwrap();
    let mut seen = [next(&mut rx).await, next(&mut rx).await];
    seen.sort_by_key(|f| f["type"].as_str().unwrap().to_owned());
    assert_eq!(seen[0]["type"], "phone_pairing_ended");
    assert_eq!(seen[0]["outcome"], "accepted");
    assert_eq!(seen[1]["type"], "phones");
    assert_eq!(seen[1]["phones"][0]["name"], "iPad");
    feed.abort();
}
