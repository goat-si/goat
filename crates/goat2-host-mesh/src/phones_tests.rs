use super::*;
use goat2_mesh::pen::{ServiceKey, register_on};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

const KEY_A: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
const KEY_B: &str = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";
const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

fn phone(id: &str, key: &str) -> StoredPhone {
    StoredPhone {
        id: id.into(),
        noise_pub: key.into(),
        sign_pub: None,
        name: "Pixel".into(),
        platform: "android".into(),
        paired_at: "2026-11-30T09:00:00Z".into(),
        last_seen_at: None,
        trust_level: PhoneTrustLevel::Owner.into(),
        scopes: default_owner_scopes(),
        newer_fields: Default::default(),
    }
}

#[test]
fn legacy_phones_json_defaults_to_owner_standard_scopes_and_explicit_empty_stays_empty() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(
        dir.path().join("mesh/phones.json"),
        serde_json::to_vec(&serde_json::json!({
            "phones": [
                {
                    "id": A,
                    "noisePub": KEY_A,
                    "name": "Legacy Phone",
                    "platform": "ios",
                    "pairedAt": "2026-11-30T09:00:00Z"
                },
                {
                    "id": B,
                    "noisePub": KEY_B,
                    "name": "Zero Scope",
                    "platform": "ios",
                    "pairedAt": "2026-11-30T09:00:00Z",
                    "trustLevel": "owner",
                    "scopes": []
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let phones = Phones::load(dir.path());
    let (legacy_trust, legacy_scopes) = phones.session_grant(A, KEY_A).expect("legacy phone");
    assert_eq!(legacy_trust, PhoneTrustLevel::Owner);
    assert_eq!(legacy_scopes, default_owner_scopes());

    let (empty_trust, empty_scopes) = phones.session_grant(B, KEY_B).expect("empty scope phone");
    assert_eq!(empty_trust, PhoneTrustLevel::Owner);
    assert!(empty_scopes.is_empty());
}
/// A phones.json written by a newer host can name a trust level this build does not know (backlog P2 "Preserve phone
/// pairings when older hosts read newer trust levels"): the row loads and is shown, never authorized, and a save keeps
/// it exactly as the newer host wrote it.
#[tokio::test]
async fn an_unknown_trust_level_row_survives_load_and_save_and_is_never_authorized() {
    const C: &str = "cccccccccccccccccccccccccc";
    const KEY_C: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
    let future = serde_json::json!({
        "id": B,
        "noisePub": KEY_B,
        "name": "Guest Phone",
        "platform": "ios",
        "pairedAt": "2026-12-01T09:00:00Z",
        "trustLevel": "guest_preview",
        "scopes": ["orchestration:read", "orchestration:operate"],
        "guestExpiresAt": "2027-01-01T00:00:00Z"
    });
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(
        dir.path().join("mesh/phones.json"),
        serde_json::to_vec(&serde_json::json!({
            "phones": [phone(A, KEY_A), future.clone(), phone(C, KEY_C)]
        }))
        .unwrap(),
    )
    .unwrap();

    let phones = Arc::new(Phones::load(dir.path()));
    // (a) both rows load: nothing moved aside, both listed for the owner to see and remove
    assert!(!moved_aside_in(&dir.path().join("mesh")), "the file parsed");
    let ids: Vec<String> = phones.rows().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![A.to_owned(), B.to_owned(), C.to_owned()]);
    assert_eq!(
        phones.session_grant(A, KEY_A),
        Some((PhoneTrustLevel::Owner, default_owner_scopes()))
    );
    assert!(phones.lists(A, KEY_A));

    // (c) the unknown level is refused everywhere a grant is read (fail closed)
    assert_eq!(phones.session_grant(B, KEY_B), None);
    assert!(!phones.lists(B, KEY_B), "not admitted by the host");
    assert!(
        phones.connect(B, KEY_B).is_none(),
        "no stream is marked connected"
    );

    // (b) a save (removing another phone) writes the unknown row back verbatim
    phones
        .remove(&[C.to_owned()])
        .await
        .expect("removed and saved");
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("mesh/phones.json")).unwrap())
            .unwrap();
    let rows = saved["phones"].as_array().expect("phones array");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], serde_json::to_value(phone(A, KEY_A)).unwrap());
    assert_eq!(rows[1], future, "the newer host's row is kept exactly");

    // and a restart reads the saved file the same way
    let reloaded = Phones::load(dir.path());
    assert_eq!(reloaded.rows().len(), 2);
    assert_eq!(reloaded.session_grant(B, KEY_B), None);
    assert!(reloaded.lists(A, KEY_A));
}

/// A trust level that is not a string is a broken file, as before: moved aside, never guessed at.
#[test]
fn a_non_string_trust_level_still_makes_the_file_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let mut row = serde_json::to_value(phone(A, KEY_A)).unwrap();
    row["trustLevel"] = serde_json::json!(7);
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(
        dir.path().join("mesh/phones.json"),
        serde_json::to_vec(&serde_json::json!({ "phones": [row] })).unwrap(),
    )
    .unwrap();
    let phones = Phones::load(dir.path());
    assert!(phones.rows().is_empty());
    assert!(moved_aside_in(&dir.path().join("mesh")));
}

fn seed(dir: &Path, phones: &[StoredPhone]) {
    std::fs::create_dir_all(dir.join("mesh")).unwrap();
    std::fs::write(
        dir.join("mesh/phones.json"),
        serde_json::to_vec(&serde_json::json!({ "phones": phones })).unwrap(),
    )
    .unwrap();
}

/// A Pen node stand-in: registers, then answers every service.clients with its gen and records the lines.
async fn node() -> (
    Arc<Registration>,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
) {
    let (reg, lines, _) = node_ctl().await;
    (reg, lines)
}

/// The same stand-in, whose service.clients answers turn to refusals while the flag is set; it answers
/// service.invite with the invite's id (as a node older than Pen v1.7: no direct candidates).
async fn node_ctl() -> (
    Arc<Registration>,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    Arc<AtomicBool>,
) {
    node_answering(None).await
}

/// The stand-in as a Pen v1.7 node: its invite answers name these direct candidates.
async fn node_with_direct(
    direct: &[&str],
) -> (
    Arc<Registration>,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
) {
    let (reg, lines, _) =
        node_answering(Some(direct.iter().map(|s| (*s).to_owned()).collect())).await;
    (reg, lines)
}

async fn node_answering(
    direct: Option<Vec<String>>,
) -> (
    Arc<Registration>,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    Arc<AtomicBool>,
) {
    let (reg, lines, refuse, _vouches) = node_vouching(direct, false).await;
    (reg, lines, refuse)
}

/// The stand-in node with its service.clients.vouch lines (Pen v1.8) on a channel of their own, so the list lines stay
/// in order on the other; `older` answers the vouch as a node older than 1.8 does (an unknown op).
async fn node_vouching(
    direct: Option<Vec<String>>,
    older: bool,
) -> (
    Arc<Registration>,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    Arc<AtomicBool>,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
) {
    let refuse = Arc::new(AtomicBool::new(false));
    let refusing = refuse.clone();
    let (a, b) = tokio::io::duplex(1 << 16);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (vouch_tx, vouch_rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut r = BufReader::new(b);
        let mut line = String::new();
        r.read_line(&mut line).await.unwrap();
        r.get_mut()
            .write_all(b"{\"t\":\"registered\",\"id\":\"r1\",\"name\":\"goat2\",\"port\":1}\n")
            .await
            .unwrap();
        loop {
            let mut op = String::new();
            if r.read_line(&mut op).await.unwrap_or(0) == 0 {
                return;
            }
            let v: serde_json::Value = serde_json::from_str(&op).unwrap();
            if v["op"] == "service.clients.vouch" {
                let answer = if older {
                    serde_json::json!({"t": "refused", "op": "", "reason": "unknown op"})
                } else {
                    serde_json::json!({"t": "vouched", "gen": v["gen"]})
                };
                let _ = vouch_tx.send(v);
                r.get_mut()
                    .write_all(format!("{answer}\n").as_bytes())
                    .await
                    .unwrap();
                continue;
            }
            let answer = if v["op"] == "service.invite" {
                match &direct {
                    Some(d) => serde_json::json!({"t": "invite", "id": v["id"], "direct": d}),
                    None => serde_json::json!({"t": "invite", "id": v["id"]}),
                }
            } else if v["op"] == "service.invite.cancel" {
                serde_json::json!({"t": "invite-cancelled", "id": v["id"], "was": "live"})
            } else if refusing.load(Ordering::SeqCst) {
                serde_json::json!({"t": "refused", "op": "service.clients", "reason": "no"})
            } else {
                serde_json::json!({"t": "clients", "gen": v["gen"]})
            };
            let _ = tx.send(v);
            r.get_mut()
                .write_all(format!("{answer}\n").as_bytes())
                .await
                .unwrap();
        }
    });
    let reg = register_on(a, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    (Arc::new(reg), rx, refuse, vouch_rx)
}

fn ids(line: &serde_json::Value) -> Vec<String> {
    line["clients"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect()
}

/// The list survives a restart; a file that does not parse is moved aside and the store starts empty.
#[test]
fn the_list_is_kept_on_disk_and_an_unparsable_file_is_moved_aside() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(B, KEY_B), phone(A, KEY_A)]);
    let phones = Arc::new(Phones::load(dir.path()));
    let rows = phones.rows();
    assert_eq!(
        rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        [A, B],
        "sorted by id"
    );
    std::fs::write(dir.path().join("mesh/phones.json"), b"{not json").unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    assert!(phones.rows().is_empty());
    let aside = std::fs::read_dir(dir.path().join("mesh"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("phones.json.unreadable-")
        })
        .count();
    assert_eq!(aside, 1);
    assert!(
        matches!(phones.store, Store::File { .. }),
        "a moved-aside file leaves the store writable"
    );
}

/// A new registration gets the whole list at once; removing sends the smaller list with a larger gen (kept on disk,
/// never below the time) and updates the feed; ids not listed are ignored.
#[tokio::test]
async fn attach_sends_the_list_and_remove_revokes_at_the_node_first() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A), phone(B, KEY_B)]);
    let phones = Arc::new(Phones::load(dir.path()));
    let mut feed = phones.subscribe();
    let (reg, mut lines) = node().await;
    let before = now_ms();
    phones.attach(reg).await;
    let first = lines.recv().await.unwrap();
    assert_eq!(first["op"], "service.clients");
    assert_eq!(ids(&first), [A, B]);
    assert_eq!(first["clients"][0]["noisePub"], KEY_A);
    let gen1 = first["gen"].as_u64().unwrap();
    assert!(gen1 >= before, "never below the time in ms");
    phones
        .remove(&[A.into(), "cccccccccccccccccccccccccc".into()])
        .await
        .unwrap();
    let second = lines.recv().await.unwrap();
    assert_eq!(ids(&second), [B]);
    assert!(second["gen"].as_u64().unwrap() > gen1);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("mesh/phones.gen")).unwrap(),
        second["gen"].to_string()
    );
    feed.changed().await.unwrap();
    assert_eq!(
        feed.borrow()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        [B]
    );
    // saved: a restart reads the smaller list
    assert_eq!(Phones::load(dir.path()).rows().len(), 1);
    // nothing listed: nothing to send
    phones
        .remove(&["cccccccccccccccccccccccccc".into()])
        .await
        .unwrap();
    assert!(lines.try_recv().is_err());
}

/// Lane E: removing fails toward revoking. With a list that cannot be saved, the phone still leaves memory and the
/// node's list, and the failure is reported after.
#[tokio::test]
async fn a_removal_that_cannot_be_saved_still_revokes() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A)]);
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    // the folder becomes a file: the save fails
    std::fs::remove_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(dir.path().join("mesh"), b"x").unwrap();
    assert_eq!(phones.remove(&[A.into()]).await, Err(RemoveError::NotSaved));
    assert!(
        ids(&lines.recv().await.unwrap()).is_empty(),
        "revoked at the node anyway"
    );
    assert!(phones.rows().is_empty());
}

const RELAY: &str = "https://goat2-pen-relay.pos090001.workers.dev";
const NODE: &str = "cc5gqlek2e2rhfy6rnliqgvlrm";

fn node_info(relays: &[&str]) -> NodeInfo {
    NodeInfo {
        channel: PenChannel::Release,
        node_id: NODE.into(),
        noise_pub: [7; 32],
        relays: relays.iter().map(|r| (*r).to_owned()).collect(),
    }
}

fn file_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("mesh"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// R-A's parser rules for pen/internal/relays (TestParseSkipsCommentsAndBlankLines).
#[test]
fn relay_lists_parse_like_pen() {
    assert_eq!(
        parse_relays("# head\n\n https://a.example  # trailing\r\nhttps://b.example\n"),
        ["https://a.example", "https://b.example"]
    );
    // the Oracle Seoul dedicated relay first (the default primary), then goat2's workers.dev relay and the legacy pen-relay
    let expected = [
        "https://158-180-76-7.sslip.io",
        RELAY,
        "https://pen-relay.pos090001.workers.dev",
    ];
    assert_eq!(allowed_relays(PenChannel::Release), expected);
    assert_eq!(allowed_relays(PenChannel::Dev), expected);
}

/// cc-03 on 9942f1b53cc (P3): an entry the node would refuse makes the file unreadable (moved aside), and the two
/// files never share a temp name.
#[tokio::test]
async fn a_bad_stored_entry_moves_the_file_aside_and_writes_use_their_own_temp_names() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, "not-a-key")]);
    let phones = Arc::new(Phones::load(dir.path()));
    assert!(phones.rows().is_empty());
    assert!(
        file_names(dir.path())
            .iter()
            .any(|n| n.starts_with("phones.json.unreadable-"))
    );
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));
    phones.create_invite().await.unwrap();
    assert!(
        !file_names(dir.path()).iter().any(|n| n.ends_with(".tmp")),
        "{:?}",
        file_names(dir.path())
    );
}

/// Lane E and cc-03 on 9942f1b53cc: a removal the node does not take is reported (and stays reported on a repeat
/// until the node takes the list), the Pen service is asked for a new registration, and the host stops listing the
/// phone at once. The next registration gets the smaller list.
#[tokio::test(start_paused = true)]
async fn a_list_the_node_does_not_take_is_reported_and_registers_again() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A), phone(B, KEY_B)]);
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines, refuse) = node_ctl().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    refuse.store(true, Ordering::SeqCst);
    assert_eq!(
        phones.remove(&[A.into()]).await,
        Err(RemoveError::NotRevokedAtNode)
    );
    assert_eq!(ids(&lines.recv().await.unwrap()), [B]);
    assert!(!phones.lists(A, KEY_A), "the host refuses it itself");
    tokio::time::timeout(std::time::Duration::from_secs(1), phones.rejoin_wanted())
        .await
        .expect("a new registration is asked for");
    assert_eq!(
        phones.remove(&[A.into()]).await,
        Err(RemoveError::NotRevokedAtNode),
        "a repeat reports the node's state"
    );
    // the run ends and a new registration starts
    phones.detach();
    let (reg, mut lines, _) = node_ctl().await;
    phones.attach(reg).await;
    assert_eq!(ids(&lines.recv().await.unwrap()), [B]);
    for _ in 0..120 {
        if !phones.resending.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    assert_eq!(phones.remove(&[A.into()]).await, Ok(()));
}

/// An invite needs a registration, a node and a relay a phone may dial; it names only allowed relays, never shows its
/// QR in Debug, and a pairing on it is listed once accepted (durably, sent to the node, answered once).
#[tokio::test]
async fn an_invite_names_allowed_relays_and_an_accepted_pairing_is_listed_once() {
    use base64::Engine as _;
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    // The relay-only QR (GOAT2_PHONE_QR_DIRECT off); with it on, a machine without a usable relay or address is
    // a_machine_without_a_relay_pairs_over_its_addresses_or_makes_no_qr.
    phones.set_qr_direct(false);
    assert!(matches!(
        phones.create_invite().await,
        Err(InviteError::NotAvailable)
    ));
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&["https://other.example"])));
    assert!(matches!(
        phones.create_invite().await,
        Err(InviteError::NoRelay)
    ));
    phones.set_node(Some(node_info(&["https://other.example", RELAY])));
    let invite = phones.create_invite().await.unwrap();
    let op = lines.recv().await.unwrap();
    assert_eq!(op["op"], "service.invite");
    assert_eq!(op["id"], invite.invite_id.as_str());
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(invite.qr.strip_prefix("goat2://pair?pen=").unwrap())
        .unwrap();
    let text = String::from_utf8_lossy(&payload);
    assert!(text.contains("goat2-pen-relay.pos090001.workers.dev"));
    assert!(!text.contains("other.example"));
    assert!(!format!("{invite:?}").contains(&invite.qr));

    let mut events = phones.pairing_events();
    assert_eq!(
        phones
            .start_pairing(
                "AAAAAAAAAAAAAAAA",
                KEY_A,
                "1".into(),
                "x".into(),
                "y".into(),
                None
            )
            .unwrap_err(),
        StartPairingError::Expired,
        "only on the live invite"
    );
    let (pairing, decided) = phones
        .start_pairing(
            &invite.invite_id,
            KEY_A,
            "123456".into(),
            "Pixel".into(),
            "android".into(),
            None,
        )
        .unwrap();
    assert!(matches!(events.recv().await.unwrap(), PairingEvent::Started(v) if v.code == "123456"));
    assert_eq!(phones.waiting().len(), 1);
    phones.answer(&pairing, true).await.unwrap();
    let clients = lines.recv().await.unwrap();
    assert_eq!(clients["clients"][0]["noisePub"], KEY_A);
    let Some(Decision::Accepted { device_id }) = decided.borrow().clone() else {
        panic!("accepted")
    };
    assert!(phones.lists(&device_id, KEY_A));
    assert_eq!(Phones::load(dir.path()).rows()[0].id, device_id, "saved");
    assert_eq!(
        events.recv().await.unwrap(),
        PairingEvent::Ended {
            pairing_id: pairing.clone(),
            outcome: PhonePairingOutcome::Accepted
        }
    );
    assert!(phones.waiting().is_empty());
    assert_eq!(
        phones.answer(&pairing, true).await,
        Err(AnswerError::AlreadyAnswered)
    );
    assert_eq!(
        phones.answer("cccccccccccccccccccccccccc", true).await,
        Err(AnswerError::NotFound)
    );
}

/// A new invite ends the old one's pairings as expired; a decline refuses and lists nothing; an accept that cannot
/// be saved lists nothing and the pairing keeps waiting; a full list makes no invite.
#[tokio::test]
async fn replaced_declined_unsaved_and_full() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));
    let first = phones.create_invite().await.unwrap();
    lines.recv().await.unwrap();
    let (old, old_decided) = phones
        .start_pairing(
            &first.invite_id,
            KEY_A,
            "1".into(),
            "a".into(),
            "ios".into(),
            None,
        )
        .unwrap();
    let second = phones.create_invite().await.unwrap();
    lines.recv().await.unwrap();
    assert_eq!(*old_decided.borrow(), Some(Decision::Refused("expired")));
    assert_eq!(
        phones.answer(&old, true).await,
        Err(AnswerError::AlreadyAnswered)
    );

    let (declined, decided) = phones
        .start_pairing(
            &second.invite_id,
            KEY_A,
            "2".into(),
            "a".into(),
            "ios".into(),
            None,
        )
        .unwrap();
    phones.answer(&declined, false).await.unwrap();
    assert_eq!(*decided.borrow(), Some(Decision::Refused("declined")));
    assert!(phones.rows().is_empty());
    assert!(lines.try_recv().is_err(), "nothing sent to the node");

    let (unsaved, decided) = phones
        .start_pairing(
            &second.invite_id,
            KEY_B,
            "3".into(),
            "b".into(),
            "ios".into(),
            None,
        )
        .unwrap();
    std::fs::remove_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(dir.path().join("mesh"), b"x").unwrap();
    assert_eq!(
        phones.answer(&unsaved, true).await,
        Err(AnswerError::NotSaved)
    );
    assert!(phones.rows().is_empty());
    assert!(decided.borrow().is_none(), "still waiting");
    assert_eq!(phones.waiting().len(), 1);

    let full = tempfile::tempdir().unwrap();
    let eight: Vec<StoredPhone> = (0..8u8)
        .map(|i| {
            phone(
                &((b'a' + i) as char).to_string().repeat(26),
                &goat2_mesh::pen::encode_key32(&[i + 1; 32]),
            )
        })
        .collect();
    seed(full.path(), &eight);
    let phones = Arc::new(Phones::load(full.path()));
    assert_eq!(phones.rows().len(), 8);
    assert!(matches!(
        phones.create_invite().await,
        Err(InviteError::Full)
    ));
}

/// Owner audit (P1): phones.json holds the phones' Noise keys, so the store is owner-only like the secret store: both
/// files 0600, the folder 0700, an older 0644 list tightened at load, and a temp left by a crash does not block saves.
#[cfg(unix)]
#[tokio::test]
async fn the_phone_store_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A), phone(B, KEY_B)]);
    let list = dir.path().join("mesh/phones.json");
    std::fs::set_permissions(&list, std::fs::Permissions::from_mode(0o644)).unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    assert_eq!(
        mode(&list),
        0o600,
        "an older 0644 list is tightened at load"
    );
    // a temp left by a crash, world-readable
    let tmp = dir.path().join("mesh/phones.json.tmp");
    std::fs::write(&tmp, b"stale").unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.remove(&[A.into()]).await.unwrap();
    assert_eq!(mode(&list), 0o600);
    assert_eq!(mode(&dir.path().join("mesh/phones.gen")), 0o600);
    assert_eq!(mode(&dir.path().join("mesh")), 0o700);
    assert!(!tmp.exists());
    assert_eq!(Phones::load(dir.path()).rows().len(), 1, "saved");
}

#[tokio::test]
async fn connect_guard_tracks_connected_count_and_last_seen_at_and_membership_fires_on_remove() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A), phone(B, KEY_B)]);
    let phones = Arc::new(Phones::load(dir.path()));
    let mut feed = phones.subscribe();
    let mut membership = phones.watch_membership();

    assert!(phones.connect(A, KEY_B).is_none(), "mismatched noise_pub");
    assert!(
        phones
            .connect("cccccccccccccccccccccccccc", KEY_A)
            .is_none(),
        "unknown id"
    );

    let g1 = phones.connect(A, KEY_A).expect("listed phone connects");
    feed.changed().await.unwrap();
    let row_a = phones
        .rows()
        .into_iter()
        .find(|r| r.id == A)
        .expect("row A");
    assert!(row_a.connected);
    assert!(row_a.last_seen_at.is_some());

    // A second concurrent connection keeps connected=true when the first drops.
    let g2 = phones.connect(A, KEY_A).expect("second stream");
    drop(g1);
    assert!(
        phones
            .rows()
            .into_iter()
            .find(|r| r.id == A)
            .unwrap()
            .connected
    );
    drop(g2);
    let row_a_after = phones
        .rows()
        .into_iter()
        .find(|r| r.id == A)
        .expect("row A after disconnect");
    assert!(!row_a_after.connected);
    assert!(row_a_after.last_seen_at.is_some());

    // Removing fires watch_membership immediately.
    phones.remove(&[A.into()]).await.unwrap();
    membership.changed().await.unwrap();
    assert!(!phones.lists(A, KEY_A));
}

#[test]
fn invite_lifetime_is_two_minutes() {
    assert_eq!(INVITE_LIFETIME_MS, 120_000);
}

#[tokio::test]
async fn create_invite_sets_two_minute_ttl_and_start_pairing_fails_closed_after_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));

    let before_ms = now_ms();
    let invite = phones.create_invite().await.unwrap();
    let after_ms = now_ms();

    let op = lines.recv().await.unwrap();
    assert_eq!(op["op"], "service.invite");
    assert_eq!(op["id"], invite.invite_id.as_str());

    let node_expires_at_ms = op["expiresAt"].as_u64().expect("expiresAt ms sent to node");
    assert!(
        node_expires_at_ms >= before_ms + INVITE_LIFETIME_MS
            && node_expires_at_ms <= after_ms + INVITE_LIFETIME_MS,
        "invite TTL must be ~2m (not 9.5m): node_expires_at_ms={node_expires_at_ms}, before={before_ms}, after={after_ms}"
    );
    assert_eq!(
        invite.expires_at,
        rfc3339_ms(node_expires_at_ms),
        "PhoneInvite.expires_at must match the exact expiresAt sent to Pen"
    );

    // Fail-closed check: at or past expires_at_ms, start_pairing_at refuses even if the
    // background expiry task has not fired yet.
    assert_eq!(
        phones
            .start_pairing_at(
                &invite.invite_id,
                KEY_A,
                "111111".into(),
                "Expired At Boundary".into(),
                "ios".into(),
                None,
                node_expires_at_ms,
            )
            .unwrap_err(),
        StartPairingError::Expired,
        "pairing at exact expiry boundary must fail closed"
    );
    assert_eq!(
        phones
            .start_pairing_at(
                &invite.invite_id,
                KEY_A,
                "222222".into(),
                "Expired Past Boundary".into(),
                "ios".into(),
                None,
                node_expires_at_ms + 1,
            )
            .unwrap_err(),
        StartPairingError::Expired,
        "pairing after 2m expiry must fail closed"
    );
    assert!(
        phones.waiting().is_empty(),
        "refused expired pairings must not enter waiting set"
    );

    // Strictly before expiry still succeeds.
    assert!(
        phones
            .start_pairing_at(
                &invite.invite_id,
                KEY_A,
                "333333".into(),
                "Valid Before Expiry".into(),
                "ios".into(),
                None,
                node_expires_at_ms - 1,
            )
            .is_ok(),
        "pairing before expiry must succeed"
    );
}

#[tokio::test(start_paused = true)]
async fn invite_timer_expires_pending_pairings_after_two_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));

    let invite = phones.create_invite().await.unwrap();
    let _op = lines.recv().await.unwrap();

    let mut events = phones.pairing_events();
    let (pairing_id, decided) = phones
        .start_pairing(
            &invite.invite_id,
            KEY_A,
            "654321".into(),
            "Expiring iPhone".into(),
            "ios".into(),
            None,
        )
        .expect("live invite accepts pairing");
    assert!(matches!(
        events.recv().await.unwrap(),
        PairingEvent::Started(v) if v.pairing_id == pairing_id
    ));
    assert_eq!(phones.waiting().len(), 1);
    assert!(decided.borrow().is_none());

    // Advance paused tokio clock just past the 2-minute TTL.
    tokio::time::advance(std::time::Duration::from_millis(INVITE_LIFETIME_MS + 1)).await;
    tokio::task::yield_now().await;

    let ended = tokio::time::timeout(std::time::Duration::from_secs(1), events.recv())
        .await
        .expect("expiry event emitted promptly after 2m")
        .unwrap();
    assert_eq!(
        ended,
        PairingEvent::Ended {
            pairing_id: pairing_id.clone(),
            outcome: PhonePairingOutcome::Expired,
        }
    );
    assert_eq!(*decided.borrow(), Some(Decision::Refused("expired")));
    assert!(phones.waiting().is_empty());

    // After timer-driven expiry, no new pairings can start on the expired invite.
    assert_eq!(
        phones
            .start_pairing(
                &invite.invite_id,
                KEY_B,
                "999999".into(),
                "Late iPhone".into(),
                "ios".into(),
                None,
            )
            .unwrap_err(),
        StartPairingError::Expired,
    );
}

#[tokio::test]
async fn create_invite_emits_goat2_schemes_for_release_and_dev_channels() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();

    phones.set_node(Some(NodeInfo {
        channel: PenChannel::Release,
        node_id: NODE.into(),
        noise_pub: [7; 32],
        relays: vec![RELAY.into()],
    }));
    let release_invite = phones.create_invite().await.unwrap();
    lines.recv().await.unwrap();
    assert!(
        release_invite.qr.starts_with("goat2://pair?pen="),
        "expected goat2:// scheme for Release channel"
    );

    phones.set_node(Some(NodeInfo {
        channel: PenChannel::Dev,
        node_id: NODE.into(),
        noise_pub: [7; 32],
        relays: vec![RELAY.into()],
    }));
    let dev_invite = phones.create_invite().await.unwrap();
    lines.recv().await.unwrap();
    assert!(
        dev_invite.qr.starts_with("goat2-dev://pair?pen="),
        "expected goat2-dev:// scheme for Dev channel"
    );
}

#[tokio::test]
async fn start_pairing_caps_pending_queue_dedupes_by_noise_pub_and_frees_capacity_after_answer() {
    let phones = Arc::new(Phones::in_memory());
    phones.live_invite_for_test("0Fh_z1uKAGoODu_-");

    // Retries from the same phone noise_pub replace its existing pending prompt once the
    // replacement cooldown elapses, rather than duplicating prompts or consuming additional slots.
    let t0 = now_ms();
    let (first_id, first_rx) = phones
        .start_pairing_at(
            "0Fh_z1uKAGoODu_-",
            KEY_A,
            "000001".into(),
            "Phone A".into(),
            "ios".into(),
            None,
            t0,
        )
        .expect("first pairing");
    let (retry_id, _retry_rx) = phones
        .start_pairing_at(
            "0Fh_z1uKAGoODu_-",
            KEY_A,
            "000002".into(),
            "Phone A".into(),
            "ios".into(),
            None,
            t0 + PAIRING_REPLACE_COOLDOWN_MS,
        )
        .expect("retry pairing replaces existing after cooldown");
    assert_ne!(first_id, retry_id);
    assert_eq!(phones.waiting().len(), 1);
    assert_eq!(phones.waiting()[0].pairing_id, retry_id);
    assert_eq!(*first_rx.borrow(), Some(Decision::Refused("replaced")));

    let mut ids = vec![retry_id];
    for idx in 1..MAX_PENDING_PAIRINGS {
        let key = format!("phone-key-{idx:02}");
        let (pairing_id, _) = phones
            .start_pairing(
                "0Fh_z1uKAGoODu_-",
                &key,
                format!("{idx:06}"),
                format!("Phone {idx}"),
                "ios".into(),
                None,
            )
            .expect("within bounded pending capacity");
        ids.push(pairing_id);
    }
    assert_eq!(phones.waiting().len(), MAX_PENDING_PAIRINGS);

    assert_eq!(
        phones
            .start_pairing(
                "0Fh_z1uKAGoODu_-",
                KEY_B,
                "999999".into(),
                "Overflow Phone".into(),
                "android".into(),
                None,
            )
            .unwrap_err(),
        StartPairingError::QueueFull
    );
    assert_eq!(phones.waiting().len(), MAX_PENDING_PAIRINGS);

    // Declining one pending pairing frees a slot immediately.
    phones.answer(&ids[0], false).await.unwrap();
    assert_eq!(phones.waiting().len(), MAX_PENDING_PAIRINGS - 1);
    assert!(
        phones
            .start_pairing(
                "0Fh_z1uKAGoODu_-",
                KEY_B,
                "888888".into(),
                "Recovered Phone".into(),
                "android".into(),
                None,
            )
            .is_ok()
    );
    assert_eq!(phones.waiting().len(), MAX_PENDING_PAIRINGS);
}

/// cancel_phone_invite: the live invite stops pairing at once, its waiting pairing ends expired, a phone can no longer
/// start one on it, and cancelling an id that is not live (or the same one again) changes nothing.
#[tokio::test]
async fn cancel_invite_ends_the_live_invite_and_its_waiting_pairings() {
    const INVITE: &str = "0Fh_z1uKAGoODu_-";
    let phones = Arc::new(Phones::in_memory());
    phones.live_invite_for_test(INVITE);
    let (pairing, rx) = phones
        .start_pairing(
            INVITE,
            KEY_A,
            "123456".into(),
            "Phone A".into(),
            "ios".into(),
            None,
        )
        .expect("pairing on the live invite");
    let mut events = phones.pairing_events();

    // an id that is not the live invite: nothing changes
    phones
        .cancel_invite("AAAAAAAAAAAAAAAA")
        .await
        .expect("idempotent");
    assert_eq!(phones.waiting().len(), 1);
    assert_eq!(*rx.borrow(), None);

    phones.cancel_invite(INVITE).await.expect("cancelled");
    assert!(phones.waiting().is_empty());
    assert_eq!(*rx.borrow(), Some(Decision::Refused("expired")));
    let ended = format!("{:?}", events.recv().await.expect("pairing ended event"));
    assert!(
        ended.contains(&pairing) && ended.contains("Expired"),
        "{ended}"
    );
    assert_eq!(
        phones
            .start_pairing(
                INVITE,
                KEY_B,
                "654321".into(),
                "Phone B".into(),
                "ios".into(),
                None
            )
            .unwrap_err(),
        StartPairingError::Expired
    );
    // cancelling it again is a no-op
    phones.cancel_invite(INVITE).await.expect("again");
}

fn qr_payload(invite: &PhoneInvite) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(invite.qr.strip_prefix("goat2://pair?pen=").unwrap())
        .unwrap()
}

/// The direct addresses at the end of a version 2 payload, as (family, address bytes, port).
fn qr_direct_tail(payload: &[u8]) -> Vec<String> {
    let relays = payload[85] as usize;
    let mut at = 86;
    for _ in 0..relays {
        at += 1 + payload[at] as usize;
    }
    let n = payload[at] as usize;
    at += 1;
    let mut out = Vec::new();
    for _ in 0..n {
        let size = if payload[at] == 4 { 4 } else { 16 };
        let ip: std::net::IpAddr = if size == 4 {
            <[u8; 4]>::try_from(&payload[at + 1..at + 5])
                .unwrap()
                .into()
        } else {
            <[u8; 16]>::try_from(&payload[at + 1..at + 17])
                .unwrap()
                .into()
        };
        let port = u16::from_be_bytes([payload[at + 1 + size], payload[at + 2 + size]]);
        out.push(std::net::SocketAddr::new(ip, port).to_string());
        at += 1 + size + 2;
    }
    assert_eq!(at, payload.len(), "nothing follows the addresses");
    out
}

const CANDIDATES: &[&str] = &[
    "10.1.2.3:47021",
    "100.101.1.2:47021",
    "203.0.113.7:47021",
    "[fd7a:115c:a1e0::9]:47021",
];

/// GOAT2_PHONE_QR_DIRECT turned off (the opt-out for phones older than TestFlight 29938981): the QR stays version 1,
/// exactly what every phone reads, even when the node names direct candidates; a machine with no relay makes none.
#[tokio::test]
async fn with_the_switch_off_the_qr_stays_version_1() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    phones.set_qr_direct(false);
    let (reg, mut lines) = node_with_direct(CANDIDATES).await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));
    let payload = qr_payload(&phones.create_invite().await.unwrap());
    assert_eq!(payload[0], 1);
    assert_eq!(payload[85], 1);
    assert_eq!(payload.len(), 86 + 1 + payload[86] as usize);
    phones.set_node(Some(node_info(&[])));
    assert!(matches!(
        phones.create_invite().await,
        Err(InviteError::NoRelay)
    ));
}

/// With the switch on the QR carries the node's private and Tailscale addresses (Tailscale first, never a public one)
/// as version 2; a node older than Pen v1.7 names none, and the QR is then version 1, which every phone reads.
#[tokio::test]
async fn with_the_switch_on_the_qr_carries_the_nodes_direct_addresses() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    phones.set_qr_direct(true);
    let (reg, mut lines) = node_with_direct(CANDIDATES).await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));
    let invite = phones.create_invite().await.unwrap();
    assert_eq!(lines.recv().await.unwrap()["id"], invite.invite_id.as_str());
    let payload = qr_payload(&invite);
    assert_eq!(payload[0], 2);
    assert_eq!(payload[85], 1, "the relay stays in the race");
    assert_eq!(
        qr_direct_tail(&payload),
        [
            "100.101.1.2:47021",
            "[fd7a:115c:a1e0::9]:47021",
            "10.1.2.3:47021"
        ]
    );

    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    phones.set_qr_direct(true);
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));
    let payload = qr_payload(&phones.create_invite().await.unwrap());
    assert_eq!(payload[0], 1, "no address: version 1");
}

/// A machine without a relay a phone may dial (Pen's direct / Tailscale-only mode) pairs over its addresses alone;
/// with no address either, the invite it had to arm to learn that is cancelled at the node and no QR is shown.
#[tokio::test]
async fn a_machine_without_a_relay_pairs_over_its_addresses_or_makes_no_qr() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    phones.set_qr_direct(true);
    let (reg, mut lines) = node_with_direct(&["100.101.1.2:47021"]).await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&["https://other.example"])));
    let invite = phones.create_invite().await.unwrap();
    let payload = qr_payload(&invite);
    assert_eq!((payload[0], payload[85]), (2, 0));
    assert_eq!(qr_direct_tail(&payload), ["100.101.1.2:47021"]);
    assert!(!String::from_utf8_lossy(&payload).contains("other.example"));
    let (pairing, _) = phones
        .start_pairing(
            &invite.invite_id,
            KEY_A,
            "123456".into(),
            "Pixel".into(),
            "android".into(),
            None,
        )
        .unwrap();
    assert_eq!(phones.waiting().len(), 1);

    let (reg, mut lines) = node_with_direct(&["203.0.113.7:47021"]).await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    assert!(matches!(
        phones.create_invite().await,
        Err(InviteError::NoPath)
    ));
    let armed = lines.recv().await.unwrap();
    assert_eq!(armed["op"], "service.invite");
    let cancelled = lines.recv().await.unwrap();
    assert_eq!(cancelled["op"], "service.invite.cancel");
    assert_eq!(cancelled["id"], armed["id"]);
    assert!(
        phones.waiting().is_empty(),
        "the replaced invite's pairing ended"
    );
    assert_eq!(
        phones
            .start_pairing(
                &invite.invite_id,
                KEY_B,
                "1".into(),
                "x".into(),
                "y".into(),
                None
            )
            .unwrap_err(),
        StartPairingError::Expired
    );
    let _ = pairing;
}

/// A stand-in node whose answers to successive service.invite ops are scripted ("{id}" is the op's id; None sends no
/// answer); service.clients ops are taken, and their vouches (Pen v1.8) too, kept out of the lines.
async fn node_scripted(
    invites: Vec<Option<&'static str>>,
) -> (
    Arc<Registration>,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
) {
    let (a, b) = tokio::io::duplex(1 << 16);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut invites = invites.into_iter();
        let mut r = BufReader::new(b);
        let mut line = String::new();
        r.read_line(&mut line).await.unwrap();
        r.get_mut()
            .write_all(b"{\"t\":\"registered\",\"id\":\"r1\",\"name\":\"goat2\",\"port\":1}\n")
            .await
            .unwrap();
        loop {
            let mut op = String::new();
            if r.read_line(&mut op).await.unwrap_or(0) == 0 {
                return;
            }
            let v: serde_json::Value = serde_json::from_str(&op).unwrap();
            if v["op"] == "service.clients.vouch" {
                let answer = serde_json::json!({"t": "vouched", "gen": v["gen"]});
                r.get_mut()
                    .write_all(format!("{answer}\n").as_bytes())
                    .await
                    .unwrap();
                continue;
            }
            let answer = if v["op"] == "service.invite" {
                invites
                    .next()
                    .flatten()
                    .map(|a| a.replace("{id}", v["id"].as_str().unwrap()))
            } else {
                Some(serde_json::json!({"t": "clients", "gen": v["gen"]}).to_string())
            };
            let _ = tx.send(v);
            if let Some(answer) = answer {
                r.get_mut()
                    .write_all(format!("{answer}\n").as_bytes())
                    .await
                    .unwrap();
            }
        }
    });
    let reg = register_on(a, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    (Arc::new(reg), rx)
}

/// A service.invite whose outcome is unknown fails closed (review of decc187b1, P2): the node may have replaced its
/// live invite, so that invite's waiting pairing ends here and the Pen service registers again. That holds for an
/// answer that is not this op's and for a create_invite dropped while its op was out. A refusal is an answer: the live
/// invite and its pairing stay, and nothing registers again.
#[tokio::test]
async fn an_invite_op_without_an_answer_ends_the_live_invite_and_registers_again() {
    const TAKEN: &str = r#"{"t":"invite","id":"{id}"}"#;
    for (case, second, fails_closed) in [
        (
            "an answer that is not this op's",
            Some(r#"{"t":"clients","gen":1}"#),
            true,
        ),
        ("no answer, the caller gave up", None, true),
        (
            "a refusal",
            Some(r#"{"t":"refused","op":"service.invite","id":"{id}","reason":"no"}"#),
            false,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let phones = Arc::new(Phones::load(dir.path()));
        let (reg, mut lines) = node_scripted(vec![Some(TAKEN), second]).await;
        phones.attach(reg).await;
        lines.recv().await.unwrap();
        phones.set_node(Some(node_info(&[RELAY])));
        let first = phones.create_invite().await.unwrap();
        phones
            .start_pairing(
                &first.invite_id,
                KEY_A,
                "123456".into(),
                "Pixel".into(),
                "android".into(),
                None,
            )
            .unwrap();
        assert_eq!(phones.waiting().len(), 1, "{case}");
        let second = tokio::time::timeout(
            std::time::Duration::from_millis(300),
            phones.create_invite(),
        )
        .await;
        match second {
            Ok(result) => assert!(matches!(result, Err(InviteError::Node)), "{case}"),
            Err(_) => assert!(
                second_is_none(case),
                "{case}: only the unanswered op may hang"
            ),
        }
        let rejoined = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            phones.rejoin_wanted(),
        )
        .await
        .is_ok();
        assert_eq!(rejoined, fails_closed, "{case}: registers again");
        assert_eq!(
            phones.waiting().is_empty(),
            fails_closed,
            "{case}: the live invite's pairing ended"
        );
        if !fails_closed {
            assert!(
                phones
                    .start_pairing(
                        &first.invite_id,
                        KEY_B,
                        "1".into(),
                        "x".into(),
                        "y".into(),
                        None
                    )
                    .is_ok(),
                "{case}: the live invite still pairs"
            );
        }
    }
}

fn second_is_none(case: &str) -> bool {
    case.starts_with("no answer")
}

/// GOAT 1 #3472/#3473 (P1-01.5): a Pen node of contract v1.8 tells a phone that a vouched list does not name that it is
/// no longer listed, a definite answer the phone acts on (it hides what it kept from this machine). The host vouches
/// (service.clients.vouch) only for a list that is its own: read from phones.json, or saved by it since.
#[tokio::test]
async fn a_list_read_from_phones_json_is_sent_and_then_vouched_for() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A)]);
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines, _, mut vouches) = node_vouching(None, false).await;
    // attach returns once the node answered every op it was sent, so they are all in the channels by now
    phones.attach(reg).await;
    let list = lines.try_recv().expect("the list is sent");
    assert_eq!(ids(&list), [A]);
    let vouch = vouches.try_recv().expect("and vouched for");
    assert_eq!(
        vouch,
        serde_json::json!({"op": "service.clients.vouch", "gen": list["gen"]})
    );
    // removing the last phone: the empty list is this machine's too
    phones.remove(&[A.into()]).await.unwrap();
    let empty = lines.try_recv().unwrap();
    assert!(ids(&empty).is_empty());
    assert_eq!(vouches.try_recv().unwrap()["gen"], empty["gen"]);
}

/// A host that cannot read phones.json sends the node the empty list it holds, as before, and never vouches for it:
/// the node keeps refusing every phone with the plain 4401 the phones recheck (GOAT 1 #3584).
#[tokio::test]
async fn an_unreadable_phone_list_is_never_vouched_for() {
    let dir = tempfile::tempdir().unwrap();
    // phones.json is a folder: it cannot be read and is not missing, so the store is broken
    std::fs::create_dir_all(dir.path().join("mesh/phones.json")).unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    assert!(matches!(phones.store, Store::Broken));
    let (reg, mut lines, _, mut vouches) = node_vouching(None, false).await;
    phones.attach(reg).await;
    assert!(ids(&lines.try_recv().expect("the list is sent as before")).is_empty());
    assert!(
        vouches.try_recv().is_err(),
        "an unreadable list is not vouched for"
    );
}

/// A phones.json that does not parse is moved aside and the host starts with no phones; that empty list is not the
/// machine's list of phones, so it is not vouched for, also after restarts while phones.json is still missing. The
/// first list this host saves itself (a pairing, a removal) is its own again.
#[tokio::test]
async fn a_moved_aside_list_is_not_vouched_for_until_the_host_saves_its_own() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A)]);
    std::fs::write(dir.path().join("mesh/phones.json"), b"{not json").unwrap();
    for launch in [
        "the launch that moved it aside",
        "a restart",
        "another restart",
    ] {
        let phones = Arc::new(Phones::load(dir.path()));
        let (reg, mut lines, _, mut vouches) = node_vouching(None, false).await;
        phones.attach(reg).await;
        assert!(ids(&lines.try_recv().unwrap()).is_empty(), "{launch}");
        assert!(
            vouches.try_recv().is_err(),
            "{launch}: vouched for a moved-aside list"
        );
    }
    let phones = Arc::new(Phones::load(dir.path()));
    phones.save().unwrap();
    let (reg, mut lines, _, mut vouches) = node_vouching(None, false).await;
    phones.attach(reg).await;
    lines.try_recv().unwrap();
    assert!(
        vouches.try_recv().is_ok(),
        "a list this host saved is its own"
    );
    // and so after a restart
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, _lines, _, mut vouches) = node_vouching(None, false).await;
    phones.attach(reg).await;
    assert!(vouches.try_recv().is_ok());
}

/// A node older than Pen 1.8 refuses the vouch as an unknown op: the list was taken, nothing is resent, and the
/// registration keeps working for the next list.
#[tokio::test]
async fn an_older_node_refusing_the_vouch_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A), phone(B, KEY_B)]);
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines, _, mut vouches) = node_vouching(None, true).await;
    phones.attach(reg).await;
    assert_eq!(ids(&lines.try_recv().unwrap()), [A, B]);
    vouches.try_recv().expect("vouched");
    phones.remove(&[A.into()]).await.unwrap();
    assert_eq!(ids(&lines.try_recv().unwrap()), [B]);
    assert!(!phones.resending.load(Ordering::SeqCst));
}

/// The default since TestFlight 29938981 (a phone that dials QR addresses) shipped: with GOAT2_PHONE_QR_DIRECT unset,
/// the pairing invite's QR is version 2 and carries the node's Tailscale and private addresses, Tailscale first.
#[tokio::test]
async fn the_default_pairing_invite_carries_the_nodes_direct_addresses() {
    assert!(
        std::env::var_os("GOAT2_PHONE_QR_DIRECT").is_none(),
        "default options: GOAT2_PHONE_QR_DIRECT must be unset in the test environment"
    );
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    assert!(phones.qr_direct(), "on by default");
    let (reg, mut lines) = node_with_direct(CANDIDATES).await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));
    let invite = phones.create_invite().await.unwrap();
    let payload = qr_payload(&invite);
    assert_eq!(payload[0], 2, "QR version 2");
    assert_eq!(payload[85], 1, "the relay stays in the race");
    assert_eq!(
        qr_direct_tail(&payload),
        [
            "100.101.1.2:47021",
            "[fd7a:115c:a1e0::9]:47021",
            "10.1.2.3:47021"
        ]
    );
}

/// GOAT2_PHONE_QR_DIRECT is on unless it reads 0, false or off (any case, trimmed, as GOAT2_SOFT_DELETE_RECEIPTS reads
/// its opt-out): the opt-out for phones older than TestFlight 29938981.
#[test]
fn the_qr_direct_switch_is_on_unless_turned_off() {
    assert!(qr_direct_setting(None));
    for on in ["1", "true", "on", ""] {
        assert!(qr_direct_setting(Some(on)), "{on:?}");
    }
    for off in ["0", "false", "FALSE", " off ", "Off"] {
        assert!(!qr_direct_setting(Some(off)), "{off:?}");
    }
}

/// Wave 5 P1-2: accepting a pairing burns the invite immediately so replays fail with Expired,
/// any sibling pending pairings on the same invite expire, and the Pen node receives
/// `service.invite.cancel`.
#[tokio::test]
async fn accepting_pairing_burns_invite_expires_siblings_and_cancels_at_node() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));

    let invite = phones.create_invite().await.unwrap();
    let armed = lines.recv().await.unwrap();
    assert_eq!(armed["op"], "service.invite");

    let (p1, p1_decided) = phones
        .start_pairing(
            &invite.invite_id,
            KEY_A,
            "111111".into(),
            "Owner Phone".into(),
            "ios".into(),
            None,
        )
        .expect("first pairing");
    let (p2, p2_decided) = phones
        .start_pairing(
            &invite.invite_id,
            KEY_B,
            "222222".into(),
            "Sibling Phone".into(),
            "android".into(),
            None,
        )
        .expect("second pairing");
    assert_eq!(phones.waiting().len(), 2);

    phones.answer(&p1, true).await.expect("accept first");

    assert!(matches!(
        p1_decided.borrow().clone(),
        Some(Decision::Accepted { .. })
    ));
    assert_eq!(
        *p2_decided.borrow(),
        Some(Decision::Refused("expired")),
        "sibling pending pairing on accepted invite must expire"
    );
    assert_eq!(
        phones.answer(&p2, true).await,
        Err(AnswerError::AlreadyAnswered)
    );
    assert!(phones.waiting().is_empty());

    // Replaying the same invite ID must fail closed as Expired.
    assert_eq!(
        phones
            .start_pairing(
                &invite.invite_id,
                "replay-noise-pub-key",
                "333333".into(),
                "Replay Phone".into(),
                "ios".into(),
                None,
            )
            .unwrap_err(),
        StartPairingError::Expired
    );

    // The Pen node received the updated client list and the invite cancellation.
    let clients = lines.recv().await.expect("service.clients");
    assert_eq!(clients["op"], "service.clients");
    assert_eq!(clients["clients"][0]["noisePub"], KEY_A);
    let cancel = lines.recv().await.expect("service.invite.cancel");
    assert_eq!(cancel["op"], "service.invite.cancel");
    assert_eq!(cancel["id"], invite.invite_id.as_str());
}

/// Wave 5 P1-2: start_pairing_at enforces a per-noise_pub replacement cooldown (2 s) and a
/// per-invite total pairing-start budget (24 starts).
#[tokio::test]
async fn start_pairing_enforces_per_invite_budget_and_per_peer_replace_cooldown() {
    const INVITE: &str = "0Fh_z1uKAGoODu_-";
    let phones = Arc::new(Phones::in_memory());
    phones.live_invite_for_test(INVITE);
    let t0 = now_ms();

    let (first_id, first_rx) = phones
        .start_pairing_at(
            INVITE,
            KEY_A,
            "000001".into(),
            "Phone A".into(),
            "ios".into(),
            None,
            t0,
        )
        .expect("initial start");

    // Rapid replacement by the same noise_pub within 2s must be rate-limited.
    assert_eq!(
        phones
            .start_pairing_at(
                INVITE,
                KEY_A,
                "000002".into(),
                "Phone A".into(),
                "ios".into(),
                None,
                t0 + 1_999,
            )
            .unwrap_err(),
        StartPairingError::QueueFull
    );
    assert!(
        first_rx.borrow().is_none(),
        "rate-limited retry must not displace existing pending pairing"
    );
    assert_eq!(phones.waiting().len(), 1);
    assert_eq!(phones.waiting()[0].pairing_id, first_id);

    // Once the 2s cooldown elapses, replacement succeeds.
    let (replaced_id, _) = phones
        .start_pairing_at(
            INVITE,
            KEY_A,
            "000003".into(),
            "Phone A".into(),
            "ios".into(),
            None,
            t0 + 2_000,
        )
        .expect("replacement after cooldown");
    assert_ne!(replaced_id, first_id);
    assert_eq!(*first_rx.borrow(), Some(Decision::Refused("replaced")));

    // Fresh invite: per-invite start budget caps total starts at 24 even when declined.
    let phones_budget = Arc::new(Phones::in_memory());
    phones_budget.live_invite_for_test(INVITE);
    let t_budget = now_ms();
    for idx in 0..24 {
        let key = format!("budget-phone-{idx:02}");
        let (pid, _) = phones_budget
            .start_pairing_at(
                INVITE,
                &key,
                format!("{idx:06}"),
                format!("Phone {idx}"),
                "ios".into(),
                None,
                t_budget,
            )
            .expect("within per-invite budget");
        phones_budget.answer(&pid, false).await.unwrap();
    }
    assert_eq!(
        phones_budget
            .start_pairing_at(
                INVITE,
                "budget-phone-overflow",
                "999999".into(),
                "Overflow".into(),
                "ios".into(),
                None,
                t_budget,
            )
            .unwrap_err(),
        StartPairingError::QueueFull
    );
}

/// A phone store write replaces the file and reads back on every platform. Windows refuses to open a
/// folder for sync (ERROR_ACCESS_DENIED), which failed every phone write there after the rename had
/// already landed (docs/design/windows-landmine-audit.md WA-1).
#[test]
fn write_atomic_replaces_the_file_and_reads_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mesh").join("phones.json");
    write_atomic(&path, b"one").unwrap();
    write_atomic(&path, b"two").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"two");
}

/// A reader holding phones.json without delete sharing (a scanner, an indexer, a backup tool) makes
/// Windows refuse the rename over it with ERROR_ACCESS_DENIED; the write waits it out
/// (docs/design/windows-landmine-audit.md atomic-rename-loses-to-scanner).
#[cfg(windows)]
#[test]
fn write_atomic_waits_out_a_reader_without_delete_sharing() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mesh").join("phones.json");
    write_atomic(&path, b"one").unwrap();
    // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE.
    let reader = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1 | 2)
        .open(&path)
        .unwrap();
    let release = std::thread::spawn(move || {
        // discipline-allow: test-fixed-sleep how long the stand-in reader holds the file; no fake child, nothing is read back after it
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(reader);
    });
    let written = write_atomic(&path, b"two");
    release.join().unwrap();
    written.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"two");
}

/// Removed phones are journaled with their removal time for the mesh-wide account room key rotation before the
/// list changes; the journal survives a restart, a Pen that is not there and a Pen without an account room
/// (it answers rotated=false), and it is dropped only after Pen recorded the keys.
#[tokio::test]
async fn removed_phones_are_journaled_until_pen_rotates_the_account_room_key() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A), phone(B, KEY_B)]);
    let phones = Arc::new(Phones::load(dir.path()));
    assert_eq!(
        phones.paired_at(A, KEY_A).as_deref(),
        Some("2026-11-30T09:00:00Z")
    );
    assert_eq!(phones.paired_at(A, KEY_B), None);
    let before = now_ms();
    phones.remove(&[A.into()]).await.unwrap();
    let pending = phones.pending_room_revocations();
    assert_eq!(pending.keys().collect::<Vec<_>>(), [KEY_A]);
    let removed_at = pending[KEY_A];
    assert!(
        removed_at >= before && removed_at <= now_ms(),
        "the removal time travels with the key"
    );
    // a restart (no Pen running here) keeps it
    let restarted = Arc::new(Phones::load(dir.path()));
    assert_eq!(restarted.pending_room_revocations(), pending);
    // Pen refusing, or holding no account room yet, keeps it
    assert!(
        !restarted
            .flush_room_revocations_with(|_| async { false })
            .await
    );
    assert_eq!(restarted.pending_room_revocations(), pending);
    // Pen recording it drops it, with the original removal time
    let seen = Arc::new(Mutex::new(Vec::new()));
    let took = {
        let seen = seen.clone();
        restarted
            .flush_room_revocations_with(move |removed| {
                seen.lock().unwrap().push(removed);
                async { true }
            })
            .await
    };
    assert!(took);
    assert_eq!(*seen.lock().unwrap(), [pending]);
    assert!(restarted.pending_room_revocations().is_empty());
    let journal = dir
        .path()
        .join("mesh")
        .join(room_revocations::ROOM_REVOCATIONS_FILE);
    assert!(!journal.exists());

    // an unreadable journal is moved aside and never blocks a later removal
    std::fs::write(&journal, b"{oops").unwrap();
    restarted.remove(&[B.into()]).await.unwrap();
    assert_eq!(
        restarted
            .pending_room_revocations()
            .keys()
            .collect::<Vec<_>>(),
        [KEY_B]
    );
}

/// A journal that cannot be written never holds a removal back: the phone is removed, the removal reports
/// NotSaved, and the revocation stays pending in memory for Pen.
#[cfg(unix)]
#[tokio::test]
async fn an_unwritable_journal_keeps_the_revocation_in_memory_and_reports_not_saved() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A)]);
    let phones = Arc::new(Phones::load(dir.path()));
    // a folder where the journal file goes: reading it fails, so writing it is never attempted over it
    std::fs::create_dir_all(
        dir.path()
            .join("mesh")
            .join(room_revocations::ROOM_REVOCATIONS_FILE),
    )
    .unwrap();
    assert!(matches!(
        phones.remove(&[A.into()]).await,
        Err(RemoveError::NotSaved)
    ));
    assert!(phones.rows().is_empty(), "removed anyway");
    let held = phones.room_unjournaled.lock().unwrap().clone();
    assert_eq!(held.keys().collect::<Vec<_>>(), [KEY_A]);
    assert!(
        !phones
            .flush_room_revocations_with(|_| async { false })
            .await
    );
    assert!(
        phones.room_unjournaled.lock().unwrap().contains_key(KEY_A),
        "kept while Pen refuses"
    );
    // Pen takes it: dropped from memory (the unreadable journal path still reports the flush incomplete)
    let _ = phones.flush_room_revocations_with(|_| async { true }).await;
    assert!(phones.room_unjournaled.lock().unwrap().is_empty());
}

#[tokio::test]
async fn approval_sign_key_bind_requires_owner_confirmation_is_immutable_and_pushes_pin_to_pen() {
    const KEY_C: &str = "Y2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2M";
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A)]);
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    let initial = lines.recv().await.unwrap();
    assert_eq!(initial["op"], "service.clients");
    assert_eq!(phones.sign_pub_for(A, KEY_A), None);

    // 1. Requesting a bind NEVER auto-binds silently; it only queues a pending LocalUiOnly request.
    let pending = phones
        .request_sign_key_bind(A, KEY_A, KEY_B.into())
        .expect("bind request queued");
    assert!(!pending.bind_id.is_empty());
    assert_eq!(phones.sign_pub_for(A, KEY_A), None);
    assert_eq!(phones.pending_sign_key_binds().len(), 1);

    // 2. A competing attacker bind request replaces the pending queue entry, but denying leaves no pin.
    let attacker_bind = phones
        .request_sign_key_bind(A, KEY_A, KEY_C.into())
        .expect("competing bind queued");
    assert_ne!(attacker_bind.bind_id, pending.bind_id);
    phones
        .answer_sign_key_bind(&attacker_bind.bind_id, false)
        .await
        .expect("deny succeeds");
    assert_eq!(phones.sign_pub_for(A, KEY_A), None);
    assert!(phones.pending_sign_key_binds().is_empty());

    // 3. Legitimate bind approved by Desktop local UI persists to phones.json and pushes signPub to Pen.
    let legit = phones
        .request_sign_key_bind(A, KEY_A, KEY_B.into())
        .expect("legit bind queued");
    let bound = phones
        .answer_sign_key_bind(&legit.bind_id, true)
        .await
        .expect("approve succeeds");
    assert_eq!(bound.sign_pub, KEY_B);
    assert_eq!(phones.sign_pub_for(A, KEY_A).as_deref(), Some(KEY_B));
    let pushed = lines.recv().await.unwrap();
    assert_eq!(pushed["op"], "service.clients");
    assert_eq!(pushed["clients"][0]["signPub"], KEY_B);

    // 4. Reload from disk preserves the pinned signPub.
    let reloaded = Arc::new(Phones::load(dir.path()));
    assert_eq!(reloaded.sign_pub_for(A, KEY_A).as_deref(), Some(KEY_B));

    // 5. Immutability: attempting to overwrite with a different signPub fails with AlreadyBound.
    assert_eq!(
        reloaded.request_sign_key_bind(A, KEY_A, KEY_C.into()),
        Err(SignKeyBindError::AlreadyBound)
    );
}

/// Every events receiver still holds: the next ones, without waiting.
fn drain(events: &mut broadcast::Receiver<PairingEvent>) -> Vec<PairingEvent> {
    let mut seen = Vec::new();
    while let Ok(event) = events.try_recv() {
        seen.push(event);
    }
    seen
}

fn invite_end(invite_id: &str, reason: PhoneInviteEndReason) -> PairingEvent {
    PairingEvent::InviteEnded(InviteEnd {
        invite_id: invite_id.to_owned(),
        reason,
    })
}

/// #5642: a newer invite (another window, goat2 connect invite), a cancel, an accepted pairing and the end of the Pen
/// registration each end the live invite once, after the pairings that waited on it, and say why; the host keeps those
/// ends for a feed that falls behind.
#[tokio::test]
async fn the_live_invite_ending_is_announced_once_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));
    let mut events = phones.pairing_events();

    // replaced: the desktop shows A, the CLI makes B
    let a = phones.create_invite().await.unwrap();
    lines.recv().await.unwrap();
    let (waiting_on_a, _) = phones
        .start_pairing(
            &a.invite_id,
            KEY_A,
            "111111".into(),
            "a".into(),
            "ios".into(),
            None,
        )
        .unwrap();
    drain(&mut events);
    let b = phones.create_invite().await.unwrap();
    lines.recv().await.unwrap();
    assert_eq!(
        drain(&mut events),
        vec![
            PairingEvent::Ended {
                pairing_id: waiting_on_a,
                outcome: PhonePairingOutcome::Expired,
            },
            invite_end(&a.invite_id, PhoneInviteEndReason::Replaced),
        ],
        "the pairing that waited on A ends first, then A"
    );

    // cancelled; a second cancel and a cancel of an id that is not live say nothing more
    phones.cancel_invite(&b.invite_id).await.unwrap();
    phones.cancel_invite(&b.invite_id).await.unwrap();
    phones.cancel_invite(&a.invite_id).await.unwrap();
    assert_eq!(
        drain(&mut events),
        vec![invite_end(&b.invite_id, PhoneInviteEndReason::Cancelled)]
    );
    while lines.try_recv().is_ok() {}

    // used: an accepted pairing burns its invite, announced after the accepted pairing's own end
    let c = phones.create_invite().await.unwrap();
    lines.recv().await.unwrap();
    let (accepted, _) = phones
        .start_pairing(
            &c.invite_id,
            KEY_A,
            "222222".into(),
            "a".into(),
            "ios".into(),
            None,
        )
        .unwrap();
    drain(&mut events);
    phones.answer(&accepted, true).await.unwrap();
    let after_accept = drain(&mut events);
    assert_eq!(
        after_accept.last(),
        Some(&invite_end(&c.invite_id, PhoneInviteEndReason::Used)),
        "{after_accept:?}"
    );
    assert!(matches!(
        after_accept.first(),
        Some(PairingEvent::Ended {
            outcome: PhonePairingOutcome::Accepted,
            ..
        })
    ));
    while lines.try_recv().is_ok() {}

    // ended: the Pen registration goes away with a live invite
    let d = phones.create_invite().await.unwrap();
    lines.recv().await.unwrap();
    drain(&mut events);
    phones.detach();
    assert_eq!(
        drain(&mut events),
        vec![invite_end(&d.invite_id, PhoneInviteEndReason::Ended)]
    );

    let kept: Vec<(String, PhoneInviteEndReason)> = phones
        .recent_invite_ends()
        .into_iter()
        .map(|end| (end.invite_id, end.reason))
        .collect();
    assert_eq!(
        kept,
        vec![
            (a.invite_id, PhoneInviteEndReason::Replaced),
            (b.invite_id, PhoneInviteEndReason::Cancelled),
            (c.invite_id, PhoneInviteEndReason::Used),
            (d.invite_id, PhoneInviteEndReason::Ended),
        ]
    );
}

/// #5642: the expiry timer ends the live invite as expired (after its waiting pairings), and an invite that was
/// already replaced is not announced a second time when its own timer fires.
#[tokio::test(start_paused = true)]
async fn the_expiry_timer_announces_only_a_live_invite() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(node_info(&[RELAY])));
    let mut events = phones.pairing_events();

    let replaced = phones.create_invite().await.unwrap();
    lines.recv().await.unwrap();
    tokio::time::advance(std::time::Duration::from_millis(1_000)).await;
    let live = phones.create_invite().await.unwrap();
    lines.recv().await.unwrap();
    assert_eq!(
        drain(&mut events),
        vec![invite_end(
            &replaced.invite_id,
            PhoneInviteEndReason::Replaced
        )]
    );

    tokio::time::advance(std::time::Duration::from_millis(INVITE_LIFETIME_MS + 1)).await;
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        drain(&mut events),
        vec![invite_end(&live.invite_id, PhoneInviteEndReason::Expired)],
        "the replaced invite's timer says nothing"
    );
}

/// The invite ends a lagged feed sends again are bounded by count.
#[test]
fn the_kept_invite_ends_are_bounded() {
    let mut state = PairingState::default();
    for n in 0..(INVITE_ENDS_KEPT + 10) {
        let id = format!("{n:0>16}");
        state.invite = Some(LiveInvite {
            id: id.clone(),
            expires_at_ms: 0,
            starts: 0,
        });
        assert!(
            state
                .take_live_invite(&id, PhoneInviteEndReason::Replaced, 1_000)
                .is_some()
        );
        assert!(
            state
                .take_live_invite(&id, PhoneInviteEndReason::Replaced, 1_000)
                .is_none(),
            "an invite ends once"
        );
    }
    assert_eq!(state.invite_ends.len(), INVITE_ENDS_KEPT);
    assert_eq!(
        state.invite_ends.front().unwrap().1.invite_id,
        format!("{:0>16}", 10)
    );
    // ends older than an invite's lifetime are dropped when the next one is recorded
    state.invite = Some(LiveInvite {
        id: "late".into(),
        expires_at_ms: 0,
        starts: 0,
    });
    state.take_live_invite(
        "late",
        PhoneInviteEndReason::Expired,
        1_000 + INVITE_LIFETIME_MS + 1,
    );
    assert_eq!(state.invite_ends.len(), 1);
}

/// The listener hears None while the list says nothing about removed phones, and the ids from the first list this host
/// saves itself. A removal is told before it is reported as done.
#[tokio::test]
async fn the_list_listener_hears_every_change() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A)]);
    type Heard = Arc<Mutex<Vec<Option<Vec<String>>>>>;
    let listen = |phones: &Phones| {
        let heard: Heard = Heard::default();
        let to = heard.clone();
        phones.on_list_change(Box::new(move |ids| {
            let ids = ids.map(|ids| ids.iter().cloned().collect());
            to.lock().unwrap().push(ids);
        }));
        heard
    };

    let phones = Arc::new(Phones::load(dir.path()));
    let heard = listen(&phones);
    assert_eq!(*heard.lock().unwrap(), [Some(vec![A.to_owned()])]);
    let _ = phones.remove(&[A.to_owned()]).await;
    assert_eq!(heard.lock().unwrap().last(), Some(&Some(vec![])));

    std::fs::write(dir.path().join("mesh/phones.json"), b"{not json").unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    let heard = listen(&phones);
    assert_eq!(*heard.lock().unwrap(), [None]);
    phones.save().unwrap();
    assert_eq!(*heard.lock().unwrap(), [None, Some(vec![])]);
}

#[tokio::test(start_paused = true)]
async fn connect_and_disconnect_persist_last_seen_at_with_throttle() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A)]);
    let path = dir.path().join("mesh/phones.json");
    let phones = Arc::new(Phones::load(dir.path()));

    let read_last_seen = || -> Option<String> {
        let bytes = std::fs::read(&path).unwrap();
        let file: PhonesFile = serde_json::from_slice(&bytes).unwrap();
        file.phones
            .into_iter()
            .find(|p| p.id == A)
            .and_then(|p| p.last_seen_at)
    };
    assert_eq!(read_last_seen(), None);

    // 1. Initial connect persists lastSeenAt promptly.
    let g1 = phones.connect(A, KEY_A).expect("listed phone connects");
    let flushes = phones.wait_last_seen_flush_after(0).await;
    assert_eq!(flushes, 1);
    let persisted_first = read_last_seen().expect("first connect must persist lastSeenAt to disk");

    // 2. Second connect within 60s is throttled (no immediate rewrite of phones.json).
    let raw_after_first = std::fs::read(&path).unwrap();
    tokio::time::advance(std::time::Duration::from_secs(10)).await;
    let g2 = phones.connect(A, KEY_A).expect("second stream connects");
    // Drop non-final stream while g1 stays open: still throttled.
    drop(g2);
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert_eq!(phones.last_seen_flush_count(), 1);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        raw_after_first,
        "connect/non-final disconnect inside 60s throttle window must not rewrite phones.json immediately"
    );

    // 3. Advancing past the 60s throttle window flushes the deferred lastSeenAt update.
    // Replace disk lastSeenAt with a sentinel so we prove the trailing flush rewrote phones.json.
    {
        let mut file: PhonesFile = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        file.phones
            .iter_mut()
            .find(|p| p.id == A)
            .unwrap()
            .last_seen_at = Some("2020-01-01T00:00:00.000Z".into());
        std::fs::write(&path, serde_json::to_vec_pretty(&file).unwrap()).unwrap();
    }
    tokio::time::advance(std::time::Duration::from_secs(55)).await;
    let flushes = phones.wait_last_seen_flush_after(flushes).await;
    assert_eq!(flushes, 2);
    let persisted_second =
        read_last_seen().expect("trailing flush after 60s must persist lastSeenAt");
    assert_ne!(
        persisted_second, "2020-01-01T00:00:00.000Z",
        "trailing flush after 60s must rewrite phones.json with fresh lastSeenAt"
    );
    let _ = persisted_first;

    // 4. Final disconnect (connected -> 0) persists immediately even inside the new 60s window.
    tokio::time::advance(std::time::Duration::from_secs(5)).await;
    {
        let mut file: PhonesFile = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        file.phones
            .iter_mut()
            .find(|p| p.id == A)
            .unwrap()
            .last_seen_at = Some("2020-01-02T00:00:00.000Z".into());
        std::fs::write(&path, serde_json::to_vec_pretty(&file).unwrap()).unwrap();
    }
    drop(g1);
    let flushes = phones.wait_last_seen_flush_after(flushes).await;
    assert_eq!(flushes, 3);
    let persisted_disconnect = read_last_seen().expect("final disconnect must persist lastSeenAt");
    assert_ne!(
        persisted_disconnect, "2020-01-02T00:00:00.000Z",
        "final disconnect must flush fresh lastSeenAt to phones.json"
    );
}

#[tokio::test(start_paused = true)]
async fn unreadable_moved_aside_phones_list_never_flips_own_list_on_connect_or_disconnect() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(dir.path().join("mesh/phones.json"), b"{not json").unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    assert!(!phones.own_list.load(Ordering::SeqCst));
    phones.add_phone_for_test(A, KEY_A);
    let g = phones.connect(A, KEY_A).expect("test phone connects");
    drop(g);
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !phones.own_list.load(Ordering::SeqCst),
        "connect/disconnect must never flip own_list to true after an unreadable phones.json was moved aside"
    );
    assert!(
        !dir.path().join("mesh/phones.json").exists(),
        "phones.json must not be created while own_list is false"
    );
}
