//! A member node with a bound mesh in memory: its account lane built directly (no daemon, so D7a's start refusal does
//! not apply), the record set it admits through, a login key, and assertions signed by it.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use goat2_pen_net::conn::{BoxConn, pipe};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::login::login_kid;
use goat2_pen_proto::mesh::record::{
    Account as MeshAccount, LoginKey, RecordFields, TYPE_ACCOUNT, TYPE_LOCK, TYPE_REVOKE,
};
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_proto::strictjson::{self, Value};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::config::Config;
use goat2_pen_store::dirs::Home;
use goat2_pen_store::mesh_file::MeshFile;
use sha2::{Digest, Sha256};

use super::super::store::{AccountStore, SetStore};
use crate::account::{Account, AccountOptions, Hooks, Shared};
use crate::runtime::{Core, NodeKeys, Options};

pub(super) const LOGIN: &str = "https://login.example";
pub(super) const SUB: &str = "1001";
pub(super) const EMAIL: &str = "a@example.com";
/// The test clock's start, Unix ms.
pub(super) const T0: i64 = 1_800_000_000_000;

/// A deterministic identity (node 1 is the member, 2 and up joiners, 9 the login key, 8 a phone).
pub(super) fn ident(n: u8) -> PenIdentity {
    PenIdentity::from_seeds([n; 32], [n.wrapping_add(100); 32]).unwrap()
}

pub(super) fn binding_of(login: &PenIdentity, sub: &str) -> MeshAccount {
    MeshAccount {
        login_url: LOGIN.into(),
        login_key: LoginKey {
            kid: login_kid(login.sign_pub()),
            pub_key: login.sign_pub_b64(),
        },
        sub: sub.into(),
        account_id: String::new(),
        provider: String::new(),
    }
}

/// An assertion of the login key for `joiner`'s keys, issued at `iat_ms`, as its wire JSON.
pub(super) fn assertion(
    login: &PenIdentity,
    joiner: &PenIdentity,
    sub: &str,
    iat_ms: i64,
) -> Value {
    assertion_of(login, joiner, sub, EMAIL, iat_ms)
}

/// [assertion] for an account with this email.
pub(super) fn assertion_of(
    login: &PenIdentity,
    joiner: &PenIdentity,
    sub: &str,
    email: &str,
    iat_ms: i64,
) -> Value {
    let iat = iat_ms / 1000;
    let body = serde_json::to_vec(&serde_json::json!({
        "v": 1, "iss": LOGIN, "kid": login_kid(login.sign_pub()), "sub": sub, "email": email,
        "signPub": joiner.sign_pub_b64(), "noisePub": joiner.noise_pub_b64(), "iat": iat, "exp": iat + 600,
    }))
    .unwrap();
    let mut digest = b"pen-login/1 assertion".to_vec();
    digest.extend_from_slice(&Sha256::digest(&body));
    let sig = login.sign_ed25519(&digest).unwrap();
    let raw = format!(
        "{{\"body\":\"{}\",\"sig\":\"{}\"}}",
        encode_b64url(&body),
        encode_b64url(&sig)
    );
    strictjson::parse(raw.as_bytes()).unwrap()
}

/// One member node (see the module docs).
pub(super) struct Fx {
    pub _dir: tempfile::TempDir,
    pub home: Home,
    pub acct: Arc<Account>,
    pub store: Arc<SetStore>,
    pub clock: Arc<AtomicI64>,
    pub log: Arc<Mutex<Vec<String>>>,
}

pub(super) struct Setup {
    pub bound: bool,
    pub unlocked: bool,
    pub opts: super::super::Options,
    /// The clock's start, Unix ms (the records are signed shortly before it).
    pub at: i64,
    /// The account binding (none: the fixture's login key 9 and `SUB`).
    pub binding: Option<MeshAccount>,
}

impl Default for Setup {
    fn default() -> Self {
        Setup {
            bound: true,
            unlocked: true,
            opts: super::super::Options::default(),
            at: T0,
            binding: None,
        }
    }
}

impl Fx {
    pub(super) fn new(s: Setup) -> Fx {
        let dir = tempfile::Builder::new()
            .prefix("p2g-adm-")
            .tempdir()
            .unwrap();
        let home = Home::open_dir_with(
            ChannelTag::Release,
            &dir.path().join("pen"),
            Some(dir.path()),
        )
        .unwrap();
        let a = ident(1);
        let mut set = MeshFile::found(&home, 1, &a, "node-a", s.at - 10_000)
            .unwrap()
            .set;
        if s.bound {
            set.append(
                &a,
                TYPE_ACCOUNT,
                s.at - 9_000,
                &RecordFields {
                    bind: Some(
                        s.binding
                            .clone()
                            .unwrap_or_else(|| binding_of(&ident(9), SUB)),
                    ),
                    ..RecordFields::default()
                },
            )
            .unwrap();
        }
        if s.unlocked {
            set.append(&a, TYPE_LOCK, s.at - 8_000, &RecordFields::default())
                .unwrap();
        }
        let clock = Arc::new(AtomicI64::new(s.at));
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut o = Options::new(home.clone());
        let c = Arc::clone(&clock);
        o.now =
            Arc::new(move || UNIX_EPOCH + Duration::from_millis(c.load(Ordering::SeqCst) as u64));
        let l = Arc::clone(&log);
        o.log = Arc::new(move |m: &str| l.lock().unwrap().push(m.to_owned()));
        let keys = NodeKeys {
            node_id: a.node_id(),
            sign_pub: a.sign_pub_b64(),
            noise_pub: a.noise_pub_b64(),
            fingerprint: a.fingerprint(),
        };
        let core = Arc::new(Core::new(
            &o,
            keys,
            Config::default(),
            MeshFile::new(set.clone()),
        ));
        let opts = AccountOptions {
            admission: s.opts,
            ..AccountOptions::default()
        };
        let entitlement = Arc::new(crate::account::local::EntitlementCell::default());
        let acct = Arc::new(Account {
            local: crate::account::local::Part::new(&core, &opts.local, entitlement).unwrap(),
            admission: super::super::Part::new(&core, &opts.admission).unwrap(),
            joiner: crate::account::joiner::Part::new(&core, &opts.joiner, &a).unwrap(),
            codes: crate::account::codes::Part::new(&core, &opts.codes, &a).unwrap(),
            core,
            id: a,
            opts,
            hooks: Arc::new(Hooks::default()),
            shared: Shared::default(),
        });
        let store = Arc::new(SetStore::new(set));
        let dynstore: Arc<dyn AccountStore> = Arc::clone(&store) as Arc<dyn AccountStore>;
        assert!(acct.admission.test_store.set(dynstore).is_ok());
        Fx {
            _dir: dir,
            home,
            acct,
            store,
            clock,
            log,
        }
    }

    pub(super) fn now(&self) -> i64 {
        self.clock.load(Ordering::SeqCst)
    }

    /// Signs a record of the member into the set (a merge from elsewhere, for the decisions under test).
    pub(super) fn sign(&self, typ: &str, f: &RecordFields) {
        let at = self.now();
        self.store
            .0
            .lock()
            .unwrap()
            .append(&ident(1), typ, at, f)
            .unwrap();
    }

    pub(super) fn revoke(&self, sign_pub: &str) {
        self.sign(
            TYPE_REVOKE,
            &RecordFields {
                subjects: Some(vec![sign_pub.to_owned()]),
                ..RecordFields::default()
            },
        );
    }

    pub(super) fn set(&self) -> RecordSet {
        self.store.0.lock().unwrap().clone()
    }

    pub(super) fn logged(&self, needle: &str) -> bool {
        self.log.lock().unwrap().iter().any(|l| l.contains(needle))
    }
}

/// An in-memory link pair: (the member's end, the joiner's end).
pub(super) fn link_pair() -> (BoxConn, BoxConn) {
    pipe()
}

/// Waits (bounded, polling) until `f` holds.
pub(super) async fn until(mut f: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition not reached in time"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
