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

/// Runs one call whose request ends with `outcome` after the shutdown began, in the poll that had seen no stop yet.
/// That is the order in which a dying runtime makes the request itself fail.
fn shut_down_inside_the_request<T>(
    outcome: impl FnOnce() -> Result<T, PenServiceError>,
) -> Result<T, PenServiceError> {
    let svc = PenPairingService::new(default_pen_pairing_config());
    svc.guarded(|| {
        svc.block(async {
            svc.close_all();
            outcome()
        })
    })
}

#[test]
fn a_request_that_ends_during_shutdown_reports_the_shutdown() {
    let failed = shut_down_inside_the_request(|| {
        Err::<String, _>(PenServiceError::new(codes::ACCOUNT_LOGIN, "login: lost"))
    });
    assert_eq!(failed.unwrap_err().code(), codes::RS_SHUT_DOWN);

    // A probe turns every failure into "not issued", which a shutdown did not find out.
    let probed = shut_down_inside_the_request(|| Ok(false));
    assert_eq!(probed.unwrap_err().code(), codes::RS_SHUT_DOWN);
}

#[test]
fn a_lookup_in_tables_the_shutdown_emptied_reports_the_shutdown() {
    let svc = PenPairingService::new(default_pen_pairing_config());
    let pairing = svc.guarded(|| {
        svc.close_all();
        svc.pairing("pp-1").map(|_| ())
    });
    assert_eq!(pairing.unwrap_err().code(), codes::RS_SHUT_DOWN);

    let svc = PenPairingService::new(default_pen_pairing_config());
    let room = svc.guarded(|| {
        svc.close_all();
        svc.room("ar-1").map(|_| ())
    });
    assert_eq!(room.unwrap_err().code(), codes::RS_SHUT_DOWN);
}

#[test]
fn a_request_that_fails_without_a_shutdown_keeps_its_own_code() {
    let svc = PenPairingService::new(default_pen_pairing_config());
    let failed = svc.guarded(|| {
        svc.block(async { Err::<(), _>(PenServiceError::new(codes::ACCOUNT_LOGIN, "login: lost")) })
    });
    assert_eq!(failed.unwrap_err().code(), codes::ACCOUNT_LOGIN);
    let unknown = svc.guarded(|| svc.pairing("pp-1").map(|_| ()));
    assert_eq!(unknown.unwrap_err().code(), codes::PAIR_REQUEST);
    svc.shutdown();
}
