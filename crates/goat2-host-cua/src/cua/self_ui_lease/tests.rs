use serde_json::json;

use super::*;

pub(crate) const ROUTE: &str = "settings/appearance";
pub(crate) const FRAME: &str = "sidebar";
const WINDOW: u64 = 7;

/// A host whose window shows whatever the test sets.
pub(crate) struct FakeWindows(pub Mutex<SelfUiReading>);

impl FakeWindows {
    pub(crate) fn isolated(offer_id: &str) -> Arc<Self> {
        Arc::new(Self(Mutex::new(SelfUiReading::Surface(SelfUiSurface {
            window: SelfUiWindowIdentity {
                pid: 43,
                process_start_us: 1_000,
                window_id: WINDOW,
            },
            role: SelfUiWindowRole::LeaseIsolated {
                offer_id: offer_id.to_owned(),
            },
            route: ROUTE.to_owned(),
            frames: vec![FRAME.to_owned()],
        }))))
    }

    pub(crate) fn change(&self, change: impl FnOnce(&mut SelfUiSurface)) {
        match &mut *self.0.lock().unwrap() {
            SelfUiReading::Surface(surface) => change(surface),
            other => panic!("the test window is {other:?}"),
        }
    }

    pub(crate) fn show(&self, route: &str, frames: &[&str]) {
        self.change(|surface| {
            surface.route = route.to_owned();
            surface.frames = frames.iter().map(|&frame| frame.to_owned()).collect();
        });
    }
}

impl SelfUiSurfaceSource for FakeWindows {
    fn read(&self, window_id: u64) -> SelfUiReading {
        if window_id == WINDOW {
            self.0.lock().unwrap().clone()
        } else {
            SelfUiReading::NotGoat
        }
    }
}

#[derive(Default)]
pub(crate) struct Recorded(pub Mutex<Vec<SelfUiFallbackTelemetry>>);

impl SelfUiTelemetrySink for Recorded {
    fn record(&self, event: &SelfUiFallbackTelemetry) {
        self.0.lock().unwrap().push(event.clone());
    }
}

/// One route or frame per item the brief lists for each zone, and GOAT's own settings pages.
pub(crate) const HARD_IDS: &[(SelfUiZone, &[&str])] = &[
    (
        SelfUiZone::ApprovalsAndLeases,
        &[
            "needs-you",
            "inbox",
            "approval-card",
            "lease/create",
            "lease/extend",
            "self-ui-lease",
        ],
    ),
    (
        SelfUiZone::SecretsAndVault,
        &[
            "settings/vault",
            "settings/secrets",
            "api-key-input",
            "reveal-secret",
            "copy-secret",
            "settings/providers",
        ],
    ),
    (
        SelfUiZone::AuthAndCredentials,
        &[
            "oauth/callback",
            "otp",
            "passkey",
            "recovery-codes",
            "sign-in",
            "settings/account",
        ],
    ),
    (
        SelfUiZone::TrustRootsAndPairing,
        &[
            "device-pairing",
            "join",
            "approver-key/add",
            "approver-key/remove",
            "pen-lock",
            "sas",
            "host-keys",
            "settings/machines",
        ],
    ),
    (
        SelfUiZone::PermissionEscalation,
        &[
            "full-access-switch",
            "sandbox",
            "settings/computer-use",
            "settings/permissions",
        ],
    ),
    (
        SelfUiZone::CodeExecutionAndTerminals,
        &[
            "hooks",
            "gate-scripts",
            "mcp/exec",
            "settings/skills-mcp",
            "terminals",
            "threads/terminal",
        ],
    ),
    (
        SelfUiZone::DestructiveAndAudit,
        &[
            "thread/delete",
            "uninstall",
            "factory-reset",
            "audit-log",
            "updater",
            "settings/about",
        ],
    ),
    (
        SelfUiZone::ExternalAndPayments,
        &["payments", "billing", "outbound/send", "checkout"],
    ),
    (
        SelfUiZone::OsEscapeAndShortcuts,
        &[
            "os-permission-sheet",
            "clipboard",
            "file-picker",
            "global-shortcuts",
        ],
    ),
];

fn at(ms: i64) -> SelfUiNow {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    SelfUiNow {
        wall_ms: 1_000_000 + ms,
        steady: *START + Duration::from_millis(u64::try_from(ms).unwrap()),
    }
}

fn thread() -> ThreadId {
    ThreadId::new("thread-a")
}

struct Setup {
    boundary: SelfUiLeaseBoundary,
    windows: Arc<FakeWindows>,
    events: Arc<Recorded>,
}

impl Setup {
    fn on() -> Self {
        let events = Arc::new(Recorded::default());
        let windows = FakeWindows::isolated("offer-1");
        let boundary = SelfUiLeaseBoundary::with_telemetry(events.clone());
        boundary.turn_on(windows.clone());
        Self {
            boundary,
            windows,
            events,
        }
    }

    fn offer(
        &self,
        routes: &[&str],
        frames: &[&str],
    ) -> Result<SelfUiLeaseOffer, SelfUiGrantError> {
        self.boundary.prepare_offer(
            "offer-1",
            &thread(),
            WINDOW,
            routes,
            frames,
            Duration::from_secs(60),
            at(0),
        )
    }

    /// A valid lease from 0 to 60 s for the shown route and frame.
    fn leased() -> (Self, SelfUiLease) {
        let setup = Self::on();
        let offer = setup.offer(&[ROUTE], &[FRAME]).unwrap();
        let lease = setup
            .boundary
            .grant("offer-1", &offer.hash(), at(0))
            .unwrap();
        (setup, lease)
    }

    fn call(
        &self,
        method: AppMethod,
        args: Value,
        now: SelfUiNow,
    ) -> Option<Result<(), SelfUiRefusal>> {
        let call = SelfUiCall {
            thread: &thread(),
            window_id: WINDOW,
            method,
            args: &args,
        };
        self.boundary.judge(&call, now)
    }

    fn click(&self, now: SelfUiNow) -> Option<Result<(), SelfUiRefusal>> {
        self.call(AppMethod::Click, json!({"x": 1, "y": 1}), now)
    }
}

fn excluded(zone: SelfUiZone) -> Option<Result<(), SelfUiRefusal>> {
    Some(Err(SelfUiRefusal::HardExcluded(SelfUiHardExcluded {
        zone,
    })))
}

#[test]
fn off_by_default_nothing_is_offered_granted_or_judged() {
    let events = Arc::new(Recorded::default());
    let boundary = SelfUiLeaseBoundary::with_telemetry(events.clone());
    assert!(!boundary.is_on());
    assert!(!SelfUiLeaseBoundary::default().is_on());
    let offer = boundary.prepare_offer(
        "offer-1",
        &thread(),
        WINDOW,
        &[ROUTE],
        &[],
        Duration::from_secs(60),
        at(0),
    );
    assert_eq!(offer, Err(SelfUiGrantError::Off));
    assert_eq!(
        boundary.grant("offer-1", "", at(0)),
        Err(SelfUiGrantError::Off)
    );
    let args = json!({});
    let call = SelfUiCall {
        thread: &thread(),
        window_id: WINDOW,
        method: AppMethod::Click,
        args: &args,
    };
    assert_eq!(boundary.judge(&call, at(0)), None);
    assert!(events.0.lock().unwrap().is_empty());
}

#[test]
fn a_valid_lease_covers_only_the_window_thread_routes_and_frames_it_names() {
    let (setup, lease) = Setup::leased();
    assert_eq!(lease.window_id, WINDOW);
    assert_eq!(lease.expires_at_ms, at(60_000).wall_ms);
    assert!(!lease.revoked);
    assert_eq!(setup.click(at(1)), Some(Ok(())));

    let args = json!({});
    let other_thread = ThreadId::new("thread-b");
    let call = SelfUiCall {
        thread: &other_thread,
        window_id: WINDOW,
        method: AppMethod::Click,
        args: &args,
    };
    assert_eq!(
        setup.boundary.judge(&call, at(1)),
        Some(Err(SelfUiRefusal::LeaseMissing))
    );
    let call = SelfUiCall {
        thread: &thread(),
        window_id: 8,
        method: AppMethod::Click,
        args: &args,
    };
    assert_eq!(
        setup.boundary.judge(&call, at(1)),
        None,
        "a window that is not GOAT's"
    );

    setup.windows.show("threads", &[FRAME]);
    assert_eq!(setup.click(at(1)), Some(Err(SelfUiRefusal::NotOffered)));
    setup.windows.show("threads/list", &[FRAME]);
    assert_eq!(
        setup.click(at(1)),
        Some(Err(SelfUiRefusal::NotOffered)),
        "no prefixes"
    );
    setup.windows.show(ROUTE, &[FRAME, "composer"]);
    assert_eq!(setup.click(at(1)), Some(Err(SelfUiRefusal::NotOffered)));
    setup.windows.show("/Settings/Appearance", &[FRAME]);
    assert_eq!(setup.click(at(1)), Some(Ok(())), "one comparable form");
}

#[test]
fn every_zone_refuses_as_a_route_and_as_a_frame_under_a_valid_lease() {
    let (setup, _) = Setup::leased();
    let zones: Vec<SelfUiZone> = HARD_IDS.iter().map(|(zone, _)| *zone).collect();
    assert_eq!(zones, SelfUiZone::ALL, "every zone has cases");
    for (zone, ids) in HARD_IDS {
        for id in *ids {
            setup.windows.show(id, &[FRAME]);
            assert_eq!(setup.click(at(1)), excluded(*zone), "route {id}");
            setup.windows.show(ROUTE, &[FRAME, id]);
            assert_eq!(setup.click(at(1)), excluded(*zone), "frame {id}");
        }
    }
    setup.windows.show(ROUTE, &[FRAME]);
    assert_eq!(
        setup.click(at(1)),
        Some(Ok(())),
        "the lease was valid all along"
    );
}

#[test]
fn a_lease_that_names_a_zone_by_force_still_refuses_it() {
    for (zone, ids) in HARD_IDS {
        let (setup, _) = Setup::leased();
        {
            let mut state = setup.boundary.state();
            let lease = &mut state.leases[0];
            lease.offer.routes = ids.iter().map(|&id| id.to_owned()).collect();
            lease.offer_hash = lease.offer.hash();
        }
        for id in *ids {
            setup.windows.show(id, &[FRAME]);
            assert_eq!(setup.click(at(1)), excluded(*zone), "{id}");
        }
    }
}

#[test]
fn a_zone_is_recognised_however_its_id_is_spelled() {
    let (setup, _) = Setup::leased();
    for (id, zone) in [
        ("SETTINGS/VAULT", SelfUiZone::SecretsAndVault),
        ("settings/va-ult", SelfUiZone::SecretsAndVault),
        ("settings/v%61ult", SelfUiZone::SecretsAndVault),
        ("settings/v%2561ult", SelfUiZone::SecretsAndVault),
        ("settings/va\u{200b}ult", SelfUiZone::SecretsAndVault),
        (
            "settings/\u{ff56}\u{ff41}\u{ff55}\u{ff4c}\u{ff54}",
            SelfUiZone::SecretsAndVault,
        ),
        (
            "settings/appearance?panel=vault",
            SelfUiZone::SecretsAndVault,
        ),
        ("settings/appearance#/vault", SelfUiZone::SecretsAndVault),
        ("settings/appearance/../vault", SelfUiZone::SecretsAndVault),
        ("FullAccessSwitch", SelfUiZone::PermissionEscalation),
        ("full_access", SelfUiZone::PermissionEscalation),
        ("needsYou", SelfUiZone::ApprovalsAndLeases),
        ("OTPInput", SelfUiZone::AuthAndCredentials),
        ("step2Otp", SelfUiZone::AuthAndCredentials),
        ("enable2FA", SelfUiZone::AuthAndCredentials),
        ("tab1Mcp", SelfUiZone::CodeExecutionAndTerminals),
        ("panel2Lease", SelfUiZone::ApprovalsAndLeases),
        ("Step2Token", SelfUiZone::SecretsAndVault),
        ("MFASetup", SelfUiZone::AuthAndCredentials),
        ("SASVerify", SelfUiZone::TrustRootsAndPairing),
        ("dialogMCP", SelfUiZone::CodeExecutionAndTerminals),
        ("sheetOtp", SelfUiZone::AuthAndCredentials),
        ("devicePairJoin", SelfUiZone::TrustRootsAndPairing),
    ] {
        setup.windows.show(id, &[FRAME]);
        assert_eq!(setup.click(at(1)), excluded(zone), "{id}");
    }
}

#[test]
fn an_id_that_cannot_be_read_refuses() {
    let (setup, _) = Setup::leased();
    let long = "a".repeat(257);
    for id in [
        "",
        "/",
        "a//b",
        "a/../b",
        "a b",
        "caf\u{e9}",
        "a%zz",
        "%25252525252561",
        "a\\b",
        "a?b=c",
        &long,
    ] {
        setup.windows.show(id, &[FRAME]);
        assert_eq!(
            setup.click(at(1)),
            Some(Err(SelfUiRefusal::SurfaceUnreadable)),
            "route {id:?}"
        );
        setup.windows.show(ROUTE, &[id]);
        assert_eq!(
            setup.click(at(1)),
            Some(Err(SelfUiRefusal::SurfaceUnreadable)),
            "frame {id:?}"
        );
    }
    *setup.windows.0.lock().unwrap() = SelfUiReading::Unreadable;
    assert_eq!(
        setup.click(at(1)),
        Some(Err(SelfUiRefusal::SurfaceUnreadable))
    );
    *setup.windows.0.lock().unwrap() = SelfUiReading::NotGoat;
    assert_eq!(setup.click(at(1)), None);
}

#[test]
fn calls_that_reach_past_the_window_are_in_a_zone_whatever_it_shows() {
    let (setup, _) = Setup::leased();
    let os = SelfUiZone::OsEscapeAndShortcuts;
    for (method, args, zone) in [
        (
            AppMethod::FillSecret,
            json!({}),
            SelfUiZone::SecretsAndVault,
        ),
        (
            AppMethod::FillLogin,
            json!({}),
            SelfUiZone::AuthAndCredentials,
        ),
        (AppMethod::InvokeMenu, json!({"path": ["Edit", "Copy"]}), os),
        (AppMethod::ListMenuBarExtras, json!({}), os),
        (AppMethod::RightClick, json!({"x": 1, "y": 1}), os),
        (AppMethod::LaunchApp, json!({}), os),
        (AppMethod::BringToFront, json!({}), os),
        (AppMethod::PressKey, json!({"key": "cmd+c"}), os),
        (AppMethod::PressKey, json!({"key": "f12"}), os),
        (
            AppMethod::PressKey,
            json!({"key": "tab", "modifiers": ["cmd"]}),
            os,
        ),
        (
            AppMethod::PressKey,
            json!({"key": "tab", "modifiers": "cmd"}),
            os,
        ),
        (
            AppMethod::PressKey,
            json!({"key": "tab", "keys": ["cmd", "c"]}),
            os,
        ),
        (AppMethod::PressKey, json!({}), os),
        (
            AppMethod::Click,
            json!({"x": 1, "y": 1, "modifiers": ["cmd"]}),
            os,
        ),
        (AppMethod::Click, json!({"delivery_mode": "foreground"}), os),
        (AppMethod::Click, json!({"action": "show_menu"}), os),
        (AppMethod::Click, json!({"action": "AXShowMenu"}), os),
        (AppMethod::Click, json!({"action": "showMenu"}), os),
        (AppMethod::Click, json!({"action": "open"}), os),
        (AppMethod::Click, json!({"action": ["press"]}), os),
        (
            AppMethod::Click,
            json!({"x": 1, "y": 1, "button": "right"}),
            os,
        ),
        (
            AppMethod::TypeText,
            json!({"text": "a", "foreground": true}),
            os,
        ),
    ] {
        assert_eq!(
            setup.call(method, args.clone(), at(1)),
            excluded(zone),
            "{method:?} {args}"
        );
    }
    for (method, args) in [
        (AppMethod::PressKey, json!({"key": "Enter"})),
        (AppMethod::Click, json!({"action": "press"})),
        (
            AppMethod::Click,
            json!({"action": "AXPress", "button": "left"}),
        ),
        (
            AppMethod::PressKey,
            json!({"key": "tab", "modifiers": ["shift"]}),
        ),
        (AppMethod::TypeText, json!({"text": "hello"})),
        (AppMethod::Screenshot, json!({})),
        (AppMethod::GetWindowState, json!({})),
    ] {
        assert_eq!(
            setup.call(method, args.clone(), at(1)),
            Some(Ok(())),
            "{method:?} {args}"
        );
    }
}

#[test]
fn a_person_is_never_asked_to_accept_a_zone_an_unreadable_id_or_a_wrong_time() {
    let setup = Setup::on();
    for (zone, ids) in HARD_IDS {
        for id in *ids {
            let refused = Err(SelfUiGrantError::HardExcluded(SelfUiHardExcluded {
                zone: *zone,
            }));
            assert_eq!(setup.offer(&[id], &[]), refused, "route {id}");
            assert_eq!(setup.offer(&[ROUTE], &[id]), refused, "frame {id}");
        }
    }
    assert_eq!(
        setup.offer(&[], &[FRAME]),
        Err(SelfUiGrantError::UnreadableScope)
    );
    assert_eq!(
        setup.offer(&["settings/*"], &[]),
        Err(SelfUiGrantError::UnreadableScope)
    );
    for lasts in [Duration::ZERO, MAX_SELF_UI_LEASE + Duration::from_millis(1)] {
        let offer =
            setup
                .boundary
                .prepare_offer("offer-1", &thread(), WINDOW, &[ROUTE], &[], lasts, at(0));
        assert_eq!(offer, Err(SelfUiGrantError::TimeOutOfRange), "{lasts:?}");
    }
}

#[test]
fn the_persons_own_window_is_never_leased() {
    let setup = Setup::on();
    setup
        .windows
        .change(|surface| surface.role = SelfUiWindowRole::Primary);
    assert_eq!(
        setup.offer(&[ROUTE], &[FRAME]),
        Err(SelfUiGrantError::PrimaryWindow)
    );

    // Between the offer and the answer, and after the lease was given.
    let setup = Setup::on();
    let offer = setup.offer(&[ROUTE], &[FRAME]).unwrap();
    setup
        .windows
        .change(|surface| surface.role = SelfUiWindowRole::Primary);
    assert_eq!(
        setup.boundary.grant("offer-1", &offer.hash(), at(0)),
        Err(SelfUiGrantError::PrimaryWindow)
    );
    let (setup, _) = Setup::leased();
    setup
        .windows
        .change(|surface| surface.role = SelfUiWindowRole::Primary);
    assert_eq!(setup.click(at(1)), Some(Err(SelfUiRefusal::PrimaryWindow)));
}

#[test]
fn another_window_or_process_is_not_the_one_that_was_accepted() {
    let setup = Setup::on();
    setup.windows.change(|surface| {
        surface.role = SelfUiWindowRole::LeaseIsolated {
            offer_id: "offer-2".into(),
        };
    });
    assert_eq!(
        setup.offer(&[ROUTE], &[]),
        Err(SelfUiGrantError::OtherWindow)
    );

    let changes: [fn(&mut SelfUiSurface); 3] = [
        |s| {
            s.role = SelfUiWindowRole::LeaseIsolated {
                offer_id: "offer-2".into(),
            }
        },
        |s| s.window.pid = 44,
        |s| s.window.process_start_us = 2_000,
    ];
    for change in changes {
        let (setup, _) = Setup::leased();
        setup.windows.change(change);
        assert_eq!(setup.click(at(1)), Some(Err(SelfUiRefusal::OfferMismatch)));
        let setup = Setup::on();
        let offer = setup.offer(&[ROUTE], &[FRAME]).unwrap();
        setup.windows.change(change);
        assert_eq!(
            setup.boundary.grant("offer-1", &offer.hash(), at(0)),
            Err(SelfUiGrantError::OtherWindow)
        );
    }
}

#[test]
fn a_lease_ends_by_whichever_clock_gets_there_first() {
    let (setup, _) = Setup::leased();
    assert_eq!(setup.click(at(59_999)), Some(Ok(())));
    assert_eq!(
        setup.click(at(60_000)),
        Some(Err(SelfUiRefusal::LeaseExpired))
    );
    let clocks = |wall: i64, steady: i64| SelfUiNow {
        wall_ms: at(wall).wall_ms,
        steady: at(steady).steady,
    };
    assert_eq!(
        setup.click(clocks(1, 60_000)),
        Some(Err(SelfUiRefusal::LeaseExpired)),
        "wall set back"
    );
    assert_eq!(
        setup.click(clocks(60_000, 1)),
        Some(Err(SelfUiRefusal::LeaseExpired)),
        "steady paused by sleep"
    );
    let before = SelfUiNow {
        wall_ms: at(0).wall_ms - 1,
        steady: at(1).steady,
    };
    assert_eq!(
        setup.click(before),
        Some(Err(SelfUiRefusal::LeaseExpired)),
        "before it was given"
    );
}

#[test]
fn a_revoked_lease_refuses_the_very_next_call() {
    let revoke: [fn(&SelfUiLeaseBoundary, &SelfUiLease); 3] = [
        |b, lease| assert!(b.revoke(&lease.lease_id)),
        |b, _| b.revoke_thread(&thread()),
        |b, _| b.revoke_all(),
    ];
    for revoke in revoke {
        let (setup, lease) = Setup::leased();
        assert_eq!(setup.click(at(1)), Some(Ok(())));
        revoke(&setup.boundary, &lease);
        assert_eq!(setup.click(at(1)), Some(Err(SelfUiRefusal::LeaseRevoked)));
        assert!(!setup.boundary.revoke(&lease.lease_id), "already revoked");
    }
    let (setup, _) = Setup::leased();
    setup.boundary.revoke_thread(&ThreadId::new("thread-b"));
    assert_eq!(setup.click(at(1)), Some(Ok(())), "another thread's leases");

    setup.boundary.turn_off();
    assert_eq!(setup.click(at(1)), None);
    setup.boundary.turn_on(setup.windows.clone());
    assert_eq!(
        setup.click(at(1)),
        Some(Err(SelfUiRefusal::LeaseMissing)),
        "nothing carries over"
    );
}

#[test]
fn an_answer_that_arrives_after_a_revocation_gives_no_lease() {
    let revoke: [fn(&SelfUiLeaseBoundary); 2] =
        [|b| b.revoke_all(), |b| b.revoke_thread(&thread())];
    for revoke in revoke {
        let setup = Setup::on();
        let offer = setup.offer(&[ROUTE], &[FRAME]).unwrap();
        revoke(&setup.boundary);
        assert_eq!(
            setup.boundary.grant("offer-1", &offer.hash(), at(1)),
            Err(SelfUiGrantError::NoOffer)
        );
    }
}

/// The person's answer and a stop at the same moment: the stop lands while the window is being read.
#[test]
fn a_revocation_while_the_answer_is_checked_gives_no_lease() {
    struct StopsOnRead {
        windows: Arc<FakeWindows>,
        boundary: Mutex<std::sync::Weak<SelfUiLeaseBoundary>>,
    }
    impl SelfUiSurfaceSource for StopsOnRead {
        fn read(&self, window_id: u64) -> SelfUiReading {
            if let Some(boundary) = self.boundary.lock().unwrap().upgrade() {
                boundary.revoke_all();
            }
            self.windows.read(window_id)
        }
    }
    let source = Arc::new(StopsOnRead {
        windows: FakeWindows::isolated("offer-1"),
        boundary: Mutex::default(),
    });
    let boundary = Arc::new(SelfUiLeaseBoundary::default());
    boundary.turn_on(source.clone());
    let offer = boundary
        .prepare_offer(
            "offer-1",
            &thread(),
            WINDOW,
            &[ROUTE],
            &[],
            Duration::from_secs(60),
            at(0),
        )
        .unwrap();
    *source.boundary.lock().unwrap() = Arc::downgrade(&boundary);
    assert_eq!(
        boundary.grant("offer-1", &offer.hash(), at(0)),
        Err(SelfUiGrantError::NoOffer)
    );
}

#[test]
fn only_the_accepted_offer_becomes_a_lease_and_only_once() {
    let setup = Setup::on();
    let offer = setup.offer(&[ROUTE], &[FRAME]).unwrap();
    let hash = offer.hash();
    assert_eq!(
        setup.offer(&[ROUTE], &[]),
        Err(SelfUiGrantError::OfferInUse)
    );
    let changes: [fn(&mut SelfUiLeaseOffer); 8] = [
        |o| o.offer_id.push('x'),
        |o| o.thread = ThreadId::new("thread-b"),
        |o| o.window.pid += 1,
        |o| o.window.process_start_us += 1,
        |o| o.window.window_id += 1,
        |o| o.lasts += Duration::from_millis(1),
        |o| {
            o.routes.insert("threads".into());
        },
        |o| {
            let frames = std::mem::take(&mut o.frames);
            o.routes.extend(frames);
        },
    ];
    for (i, change) in changes.iter().enumerate() {
        let mut other = offer.clone();
        change(&mut other);
        assert_ne!(other.hash(), hash, "change {i}");
    }
    assert_eq!(
        setup.boundary.grant("offer-1", &"0".repeat(64), at(0)),
        Err(SelfUiGrantError::HashMismatch)
    );
    assert_eq!(
        setup.boundary.grant("offer-1", &hash, at(0)),
        Err(SelfUiGrantError::NoOffer),
        "a wrong answer spends it"
    );

    let (setup, lease) = Setup::leased();
    assert_eq!(
        setup.boundary.grant("offer-1", &lease.offer_hash, at(0)),
        Err(SelfUiGrantError::NoOffer)
    );
    assert_eq!(
        setup.offer(&[ROUTE], &[FRAME]),
        Err(SelfUiGrantError::OfferInUse)
    );

    let setup = Setup::on();
    let offer = setup.offer(&[ROUTE], &[FRAME]).unwrap();
    assert_eq!(
        setup.boundary.grant("offer-1", &offer.hash(), at(600_000)),
        Err(SelfUiGrantError::NoOffer),
        "an old offer"
    );
}

#[test]
fn a_window_has_one_running_lease() {
    let (setup, _) = Setup::leased();
    let isolated = |offer: &str| SelfUiWindowRole::LeaseIsolated {
        offer_id: offer.to_owned(),
    };
    setup
        .windows
        .change(|surface| surface.role = isolated("offer-2"));
    let next = |now| {
        setup.boundary.prepare_offer(
            "offer-2",
            &thread(),
            WINDOW,
            &[ROUTE],
            &[FRAME],
            Duration::from_secs(60),
            now,
        )
    };
    let hash = next(at(1)).unwrap().hash();
    assert_eq!(
        setup.boundary.grant("offer-2", &hash, at(1)),
        Err(SelfUiGrantError::AlreadyLeased)
    );
    let hash = next(at(60_000)).unwrap().hash();
    assert!(
        setup.boundary.grant("offer-2", &hash, at(60_000)).is_ok(),
        "the first one is over"
    );
    assert_eq!(setup.click(at(60_001)), Some(Ok(())));
}

#[test]
fn a_lease_changed_after_it_was_given_refuses() {
    let (setup, _) = Setup::leased();
    setup.boundary.state().leases[0]
        .offer
        .routes
        .insert("threads".into());
    setup.windows.show("threads", &[FRAME]);
    assert_eq!(setup.click(at(1)), Some(Err(SelfUiRefusal::OfferMismatch)));
}

#[test]
fn every_judged_call_is_reported_once_without_what_the_window_shows() {
    let (setup, lease) = Setup::leased();
    setup.click(at(1));
    setup
        .windows
        .show("settings/vault/bank-of-example", &[FRAME]);
    setup.click(at(2));
    setup.windows.show("threads/my-private-title", &[FRAME]);
    setup.click(at(3));
    setup.boundary.revoke_all();
    setup.click(at(4));
    let events = setup.events.0.lock().unwrap();
    let seen: Vec<_> = events
        .iter()
        .map(|e| {
            (
                e.outcome,
                e.zone,
                e.offered_route.as_deref(),
                e.at_ms - at(0).wall_ms,
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("in_scope", None, Some(ROUTE), 1),
            ("hard_excluded", Some(SelfUiZone::SecretsAndVault), None, 2),
            ("not_offered", None, None, 3),
            ("lease_revoked", None, None, 4),
        ]
    );
    for event in events.iter() {
        assert_eq!(event.event, SELF_UI_MISSING_CONTROL_EVENT);
        assert_eq!(event.lease_id.as_deref(), Some(lease.lease_id.as_str()));
        assert_eq!((event.window_id, event.method), (WINDOW, "click"));
        let written = serde_json::to_string(event).unwrap();
        assert!(
            !written.contains("bank-of-example") && !written.contains("private-title"),
            "{written}"
        );
    }
}

/// Every settings path of the app (apps/web SETTINGS_*_PATH and the channel links): its zone, or None for a
/// page an offer may name. A page with neither stays refused until someone clears it.
#[test]
fn every_settings_page_is_in_a_zone_cleared_or_refused() {
    use SelfUiZone::*;
    for (page, zone) in [
        ("about", DestructiveAndAudit),
        ("account", AuthAndCredentials),
        ("apps/authorizations", AuthAndCredentials),
        ("archived", DestructiveAndAudit),
        ("bots-channels", SecretsAndVault),
        ("channels", SecretsAndVault),
        ("channels/slack", SecretsAndVault),
        ("computer-use", PermissionEscalation),
        ("connectors", SecretsAndVault),
        ("decision-inbox", ApprovalsAndLeases),
        ("developer", CodeExecutionAndTerminals),
        ("devices", TrustRootsAndPairing),
        ("discord", SecretsAndVault),
        ("fleet", TrustRootsAndPairing),
        ("goat-bot", SecretsAndVault),
        ("integrations", CodeExecutionAndTerminals),
        ("keybindings", OsEscapeAndShortcuts),
        ("machines", TrustRootsAndPairing),
        ("memory-storage", DestructiveAndAudit),
        ("permissions", PermissionEscalation),
        ("providers", SecretsAndVault),
        ("secrets", SecretsAndVault),
        ("security-system", PermissionEscalation),
        ("shortcuts", OsEscapeAndShortcuts),
        ("skills-mcp", CodeExecutionAndTerminals),
        ("slack", SecretsAndVault),
        ("storage", DestructiveAndAudit),
        ("telegram", SecretsAndVault),
        ("vault", SecretsAndVault),
        ("voice", SecretsAndVault),
        ("general/voice", SecretsAndVault),
        ("general/shortcuts", OsEscapeAndShortcuts),
    ] {
        assert_eq!(
            classify(&format!("/settings/{page}")),
            SurfaceId::Hard(zone),
            "{page}"
        );
    }
    assert_eq!(
        classify("/settings/appearance"),
        SurfaceId::Plain("settings/appearance".into())
    );
    // General shows the shortcuts and voice pages in a tab, memory is a tab of the storage page.
    for page in [
        "",
        "/",
        "/appearance/fonts",
        "/browser",
        "/control",
        "/general",
        "/general/general",
        "/memory",
        "/notifications",
        "/projects-git",
        "/routines",
        "/snap-shot",
        "/new-page",
    ] {
        assert_eq!(
            classify(&format!("/settings{page}")),
            SurfaceId::Unreadable,
            "{page}"
        );
    }
    for (id, zone) in [
        ("sso", AuthAndCredentials),
        ("totp-input", AuthAndCredentials),
        ("auth", AuthAndCredentials),
        ("2FA", AuthAndCredentials),
        ("authtoken-field", SecretsAndVault),
        ("passcode", SecretsAndVault),
        ("passphrase", SecretsAndVault),
        ("private-key", SecretsAndVault),
        ("hotkeys", OsEscapeAndShortcuts),
        ("file-chooser", OsEscapeAndShortcuts),
    ] {
        assert_eq!(classify(id), SurfaceId::Hard(zone), "{id}");
    }
}

#[test]
fn an_answer_to_a_dropped_offer_does_not_fit_a_new_one_with_the_same_terms() {
    let setup = Setup::on();
    let dropped = setup.offer(&[ROUTE], &[FRAME]).unwrap();
    setup.boundary.revoke_all();
    let again = setup.offer(&[ROUTE], &[FRAME]).unwrap();
    assert_ne!(dropped.hash(), again.hash());
    assert_eq!(
        setup.boundary.grant("offer-1", &dropped.hash(), at(1)),
        Err(SelfUiGrantError::HashMismatch)
    );
}

#[test]
fn a_waiting_offer_ends_by_whichever_clock_gets_there_first() {
    let clocks = |wall: i64, steady: i64| SelfUiNow {
        wall_ms: at(wall).wall_ms,
        steady: at(steady).steady,
    };
    for (now, waits) in [
        (at(599_999), true),
        (clocks(600_000, 1), false),
        (clocks(1, 600_000), false),
    ] {
        let setup = Setup::on();
        let offer = setup.offer(&[ROUTE], &[FRAME]).unwrap();
        let lease = setup.boundary.grant("offer-1", &offer.hash(), now);
        assert_eq!(lease.is_ok(), waits, "{lease:?}");
    }
}

/// A stop that lands while an offer is being made leaves no offer behind.
#[test]
fn an_offer_made_during_a_revocation_is_dropped() {
    type Event = fn(&Arc<SelfUiLeaseBoundary>);
    struct DuringRead(
        Arc<FakeWindows>,
        std::sync::OnceLock<(std::sync::Weak<SelfUiLeaseBoundary>, Event)>,
    );
    impl SelfUiSurfaceSource for DuringRead {
        fn read(&self, window_id: u64) -> SelfUiReading {
            if let Some((boundary, event)) = self.1.get() {
                event(&boundary.upgrade().unwrap());
            }
            self.0.read(window_id)
        }
    }
    let events: [Event; 3] = [
        |b| b.revoke_all(),
        |b| b.revoke_thread(&thread()),
        |b| {
            b.turn_off();
            b.turn_on(FakeWindows::isolated("offer-1"));
        },
    ];
    for event in events {
        let source = Arc::new(DuringRead(
            FakeWindows::isolated("offer-1"),
            Default::default(),
        ));
        let boundary = Arc::new(SelfUiLeaseBoundary::default());
        boundary.turn_on(source.clone());
        assert!(source.1.set((Arc::downgrade(&boundary), event)).is_ok());
        let offer = boundary.prepare_offer(
            "offer-1",
            &thread(),
            WINDOW,
            &[ROUTE],
            &[],
            Duration::from_secs(60),
            at(0),
        );
        assert_eq!(offer, Err(SelfUiGrantError::Revoked));
    }
}

/// Two offers prepared at once: the one that read the clock first must not drop the other.
#[test]
fn an_earlier_clock_reading_keeps_the_other_waiting_offer() {
    let setup = Setup::on();
    let prepare = |offer: &str, now| {
        setup.windows.change(|surface| {
            surface.role = SelfUiWindowRole::LeaseIsolated {
                offer_id: offer.to_owned(),
            };
        });
        setup.boundary.prepare_offer(
            offer,
            &thread(),
            WINDOW,
            &[ROUTE],
            &[],
            Duration::from_secs(60),
            now,
        )
    };
    let first = prepare("offer-1", at(5)).unwrap();
    prepare("offer-2", at(4)).unwrap();
    setup.windows.change(|surface| {
        surface.role = SelfUiWindowRole::LeaseIsolated {
            offer_id: "offer-1".into(),
        };
    });
    assert!(
        setup
            .boundary
            .grant("offer-1", &first.hash(), at(6))
            .is_ok()
    );
}

/// The engine reads a modifier list under either name, and foreground delivery under several. A call may
/// not hide one behind an empty or harmless other.
#[test]
fn every_name_the_engine_reads_for_a_modifier_or_the_foreground_is_a_zone() {
    let (setup, _) = Setup::leased();
    let os = excluded(SelfUiZone::OsEscapeAndShortcuts);
    let held = [
        json!({"modifier": ["cmd"]}),
        json!({"modifiers": [], "modifier": ["command"]}),
        json!({"modifiers": ["shift"], "modifier": ["ctrl"]}),
        json!({"modifiers": null, "modifier": ["alt"]}),
        json!({"modifiers": ["cmd"], "modifier": []}),
        json!({"modifier": "cmd"}),
        json!({"modifier": [null]}),
        json!({"dispatch": "foreground"}),
        json!({"deliveryMode": "foreground"}),
        json!({"delivery_mode": "Foreground"}),
        json!({"headed": true}),
        json!({"options": {"allow_foreground": true}}),
    ];
    for extra in held {
        for (method, base) in [
            (AppMethod::PressKey, json!({"key": "tab"})),
            (AppMethod::Click, json!({"x": 1, "y": 1})),
        ] {
            let mut args = base;
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert_eq!(
                setup.call(method, args.clone(), at(1)),
                os,
                "{method:?} {args}"
            );
        }
    }
    for args in [
        json!({"key": "tab", "modifier": ["shift"]}),
        json!({"key": "tab", "modifiers": [], "modifier": []}),
        json!({"key": "tab", "modifiers": ["shift"], "modifier": ["shift"]}),
        json!({"key": "tab", "delivery_mode": "background", "foreground": false}),
    ] {
        assert_eq!(
            setup.call(AppMethod::PressKey, args.clone(), at(1)),
            Some(Ok(())),
            "{args}"
        );
    }
}
