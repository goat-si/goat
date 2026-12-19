use super::*;

struct NoopRoomEvents;
impl PenAccountRoomEvents for NoopRoomEvents {
    fn on_presence(&self, _: String, _: String) {}
    fn on_state(&self, _: String, _: String) {}
    fn on_error(&self, _: String, _: String) {}
}

#[test]
fn account_room_table_enforces_max_open_rooms_cap() {
    let mut cfg = default_pen_pairing_config();
    cfg.allow_loopback = true;
    cfg.enforce_relay_allowlist = false;
    let svc = PenPairingService::new(cfg);
    let id = pen_pairing_new_identity().expect("id");
    let noise_key = id.noise_key_b64.expect("noise key");
    let room_key = encode_b64url(&[7u8; 32]);
    let sink: Arc<dyn PenAccountRoomEvents> = Arc::new(NoopRoomEvents);

    let mut rooms = Vec::new();
    for i in 0..MAX_OPEN_ACCOUNT_ROOMS {
        let rid = svc
            .subscribe_account_room(
                noise_key.clone(),
                format!("acct-{i}"),
                room_key.clone(),
                "http://127.0.0.1:9".into(),
                String::new(),
                Arc::clone(&sink),
            )
            .unwrap_or_else(|e| panic!("room #{i} should subscribe within cap: {e:?}"));
        rooms.push(rid);
    }
    let err = svc
        .subscribe_account_room(
            noise_key,
            "acct-overflow".into(),
            room_key,
            "http://127.0.0.1:9".into(),
            String::new(),
            sink,
        )
        .unwrap_err();
    assert_eq!(err.code(), codes::ACCOUNT_ROOM);
    for rid in rooms {
        svc.stop_account_room(rid);
    }
    svc.shutdown();
}
