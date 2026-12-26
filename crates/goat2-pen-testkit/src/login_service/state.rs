//! The service's state, the device flow and the routes (Go `logintest.go`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_pen_proto::identity::{
    PenIdentity, decode_b64url, decode_key_32, encode_b64url, fill_random, valid_node_name,
    verify_ed25519,
};
use goat2_pen_proto::login::{
    self, Assertion, LoginKey, PROVIDER_GITHUB, PROVIDER_GOOGLE, login_kid,
};
use goat2_pen_proto::strictjson::{self, Fields};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::LoginOptions;
use super::http::Request;

/// `login.IntentFleetReset`.
const INTENT_FLEET_RESET: &str = "fleet_reset";
/// `Server.MinPoll`: the shortest gap between two polls of one sign-in.
const MIN_POLL: Duration = Duration::from_secs(2);
/// `login.ForgetWindow`: how far a proof's time may be from the service's clock.
const PROOF_WINDOW_MS: i64 = 2 * 60 * 1000;
const SIGN_IN_LIFETIME: Duration = Duration::from_secs(600);

pub type Answer = (u16, Value);

/// An answer that only names its error.
pub fn error(code: u16, reason: &str) -> Answer {
    (code, json!({ "error": reason }))
}

#[derive(Debug, Clone, Default)]
pub struct Account {
    pub sub: String,
    pub email: String,
    pub account_id: String,
}

impl Account {
    /// `logintest.SplitAccount`: `sub,email[,accountId]`.
    fn parse(s: &str) -> Option<Self> {
        let (sub, rest) = s.split_once(',')?;
        let (email, account_id) = rest.split_once(',').unwrap_or((rest, ""));
        (!sub.is_empty()).then(|| Self {
            sub: sub.to_owned(),
            email: email.to_owned(),
            account_id: account_id.to_owned(),
        })
    }

    /// `Account.CanonicalAccountID`.
    fn canonical_id(&self) -> &str {
        if self.account_id.is_empty() {
            &self.sub
        } else {
            &self.account_id
        }
    }

    fn json(&self) -> Value {
        let mut v = json!({ "sub": self.sub, "email": self.email });
        if !self.account_id.is_empty() {
            v["accountId"] = json!(self.account_id);
        }
        v
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Pending,
    Approved,
    Done,
}

struct Device {
    name: String,
    provider: String,
    sign_pub: [u8; 32],
    noise_pub: [u8; 32],
    created: SystemTime,
    intent: String,
    last_poll: Option<SystemTime>,
    state: Flow,
}

/// A registered machine (`login.OfferedMember`).
#[derive(Clone)]
pub struct Member {
    pub sign_pub: String,
    pub noise_pub: String,
    pub name: String,
}

/// An account's mesh.
#[derive(Default)]
pub struct Entry {
    pub mesh_id: String,
    pub nodes: BTreeMap<String, Member>,
    /// Node id to the voucher's, for the machines that never registered themselves.
    pub vouched_by: HashMap<String, String>,
}

impl Entry {
    fn json(&self) -> Value {
        let members: Vec<Value> = self
            .nodes
            .iter()
            .map(|(id, m)| {
                json!({ "nodeId": id, "signPub": m.sign_pub, "noisePub": m.noise_pub, "name": m.name })
            })
            .collect();
        json!({ "meshId": self.mesh_id, "members": members })
    }
}

/// What a fleet reset left for a machine it took off the account.
#[derive(Clone)]
pub struct Displaced {
    pub at_ms: i64,
    pub actor: String,
}

#[derive(Default)]
pub struct State {
    devices: HashMap<String, Device>,
    pub registry: HashMap<String, Entry>,
    pub forgot_at: HashMap<String, i64>,
    /// Hashes of the assertions that registered or reset.
    pub used: HashSet<String>,
    /// Hashes of the assertions of fleet reset sign-ins.
    pub reset_for: HashSet<String>,
    pub reset_at: HashMap<String, SystemTime>,
    pub displaced: HashMap<String, Displaced>,
    /// Assertion hash to device name.
    pub names: HashMap<String, String>,
    pub deleted: HashSet<String>,
    pub fleet_resets: u64,
}

pub struct Service {
    pub url: String,
    key: PenIdentity,
    approve: Option<Account>,
    pub options: LoginOptions,
    pub state: Mutex<State>,
}

impl Service {
    pub fn new(url: String, key: PenIdentity, options: LoginOptions) -> Self {
        let approve = options
            .approve
            .as_deref()
            .map(|a| Account::parse(a).expect("approve wants sub,email"));
        Self {
            url,
            key,
            approve,
            options,
            state: Mutex::default(),
        }
    }

    pub fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("no login service thread panicked")
    }

    pub fn login_key(&self) -> LoginKey {
        LoginKey {
            kid: login_kid(self.key.sign_pub()),
            pub_b64: self.key.sign_pub_b64(),
        }
    }

    fn key_json(&self) -> Value {
        let key = self.login_key();
        json!({ "kid": key.kid, "pub": key.pub_b64 })
    }

    /// Go's `ServeHTTP`.
    pub fn answer(&self, r: &Request) -> Answer {
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/v1/keys") => (200, json!({ "keys": [self.key_json()] })),
            ("DELETE", "/v1/account") => self.delete_account(&r.body),
            ("POST", "/v1/device/start") => self.start(&r.body),
            ("POST", "/v1/device/token") => self.token(&r.body),
            ("POST", "/v1/apple/signin") => apple_sign_in(&r.body),
            ("POST", "/v1/account/fleet/reset") => self.fleet_reset(&r.body),
            ("POST", "/v1/mesh/register") => self.register(&r.body),
            ("POST", "/v1/mesh/vouch") => self.vouch(&r.body),
            ("POST", "/v1/mesh/forget") => self.forget(&r.body),
            ("POST", "/v1/entitlement/refresh") => {
                self.refresh_entitlement(&r.authorization, &r.body)
            }
            ("GET", "/v1/early-access/status") => match bearer(&r.authorization) {
                "" => error(401, "missing_bearer"),
                _ => error(401, "invalid_bearer"),
            },
            ("POST", "/v1/early-access/redeem") => {
                self.redeem_early_access(bearer(&r.authorization), &r.body)
            }
            (_, p) if p.starts_with("/v1/web/") => {
                error(501, "the test login service does not port this route")
            }
            // Go's text page; no client reads it
            _ => (404, Value::Null),
        }
    }

    fn start(&self, body: &[u8]) -> Answer {
        const NAMES: [&str; 6] = ["signPub", "noisePub", "name", "proof", "provider", "intent"];
        let Some(input) = Input::read(body, &NAMES, &[]) else {
            return error(400, "bad request");
        };
        let intent = input.text("intent");
        if !intent.is_empty() && (intent != INTENT_FLEET_RESET || !self.options.fleet_reset) {
            return error(400, "bad request");
        }
        let provider = input.text("provider");
        if !["", PROVIDER_GOOGLE, PROVIDER_GITHUB].contains(&provider) {
            return error(400, "unsupported provider");
        }
        let name = input.text("name");
        let (Some(sign_pub), Some(noise_pub)) = (input.key("signPub"), input.key("noisePub"))
        else {
            return error(400, "bad proof");
        };
        let message = login::start_message(&sign_pub, &noise_pub, name);
        if !valid_node_name(name) || !input.proven(&sign_pub, &message) {
            return error(400, "bad proof");
        }
        let code = encode_b64url(&random::<32>());
        let user = user_code();
        let device = Device {
            name: name.to_owned(),
            provider: provider.to_owned(),
            sign_pub,
            noise_pub,
            created: SystemTime::now(),
            intent: intent.to_owned(),
            last_poll: None,
            state: if self.approve.is_some() {
                Flow::Approved
            } else {
                Flow::Pending
            },
        };
        self.lock().devices.insert(code.clone(), device);
        let mut answer = json!({
            "deviceCode": code, "userCode": user, "verificationUri": format!("{}/device", self.url),
            "interval": 2, "expiresIn": 600,
        });
        if provider == PROVIDER_GITHUB {
            let uri = format!("{}/github/device", self.url);
            answer["verificationUriComplete"] = json!(format!("{uri}?user_code={user}"));
            answer["verificationUri"] = json!(uri);
        }
        if !provider.is_empty() {
            answer["provider"] = json!(provider);
        }
        (200, answer)
    }

    fn token(&self, body: &[u8]) -> Answer {
        let Some(input) = Input::read(body, &["deviceCode", "proof"], &[]) else {
            return error(400, "bad request");
        };
        let code = input.text("deviceCode");
        let now = SystemTime::now();
        let mut guard = self.lock();
        let s = &mut *guard;
        let Some(d) = s
            .devices
            .get_mut(code)
            .filter(|d| input.proven(&d.sign_pub, &login::poll_message(code)))
        else {
            return error(400, "bad proof");
        };
        if d.last_poll
            .replace(now)
            .is_some_and(|at| since(now, at) < MIN_POLL)
        {
            return (429, json!({ "status": "slow_down" }));
        }
        if since(now, d.created) >= SIGN_IN_LIFETIME || d.state == Flow::Done {
            return (410, json!({ "status": "expired" }));
        }
        let account = match (&self.approve, d.state) {
            (Some(a), Flow::Approved) => a,
            _ => return (428, json!({ "status": "pending" })),
        };
        if s.reset_at
            .get(&account.account_id)
            .is_some_and(|at| d.created <= *at)
        {
            return (
                410,
                json!({ "status": "expired", "error": "fleet_reset_superseded" }),
            );
        }
        d.state = Flow::Done;
        let assertion = self.issue(account, &d.provider, &d.sign_pub, &d.noise_pub, now);
        let hash = assertion.hash();
        s.names.insert(hash.clone(), d.name.clone());
        if d.intent == INTENT_FLEET_RESET {
            s.reset_for.insert(hash);
        }
        let mesh = s
            .registry
            .get(account.canonical_id())
            .or_else(|| s.registry.get(&account.sub))
            .map(Entry::json);
        let mut answer = json!({
            "assertion": assertion, "account": account.json(), "loginKey": self.key_json(), "mesh": mesh,
        });
        if self.options.fleet_reset {
            answer["capabilities"] = json!({ "fleetReset": true });
        }
        (200, answer)
    }

    /// `login.IssueWithAccount`: the body's members in Go's order, signed by the login key.
    fn issue(
        &self,
        account: &Account,
        provider: &str,
        sign_pub: &[u8; 32],
        noise_pub: &[u8; 32],
        now: SystemTime,
    ) -> Assertion {
        let iat = millis(now) / 1000;
        let quoted = |s: &str| Value::from(s).to_string();
        let mut body = format!(
            "{{\"v\":1,\"iss\":{},\"kid\":{},\"sub\":{},\"email\":{},\"signPub\":{},\"noisePub\":{},\"iat\":{iat},\"exp\":{}",
            quoted(&self.url),
            quoted(&self.login_key().kid),
            quoted(&account.sub),
            quoted(&account.email),
            quoted(&encode_b64url(sign_pub)),
            quoted(&encode_b64url(noise_pub)),
            iat + login::ASSERTION_LIFETIME_SECS,
        );
        for (name, value) in [
            ("accountId", account.account_id.as_str()),
            ("provider", provider),
        ] {
            if !value.is_empty() {
                body.push_str(&format!(",\"{name}\":{}", quoted(value)));
            }
        }
        body.push('}');
        let mut message = b"pen-login/1 assertion".to_vec();
        message.extend_from_slice(&Sha256::digest(body.as_bytes()));
        let sig = self.key.sign_ed25519(&message).expect("a login key signs");
        Assertion::parse_b64(&encode_b64url(body.as_bytes()), &encode_b64url(&sig))
            .expect("an assertion this service wrote")
    }
}

/// No identity token is known to the command's service: a proven request is denied.
fn apple_sign_in(body: &[u8]) -> Answer {
    const NAMES: [&str; 7] = [
        "signPub",
        "noisePub",
        "name",
        "identityToken",
        "authorizationCode",
        "nonce",
        "proof",
    ];
    let Some(input) =
        Input::read(body, &NAMES, &[]).filter(|i| !i.text("identityToken").is_empty())
    else {
        return error(400, "bad request");
    };
    let name = input.text("name");
    let proven = match (input.key("signPub"), input.key("noisePub")) {
        (Some(sign), Some(noise)) => {
            let (token, nonce) = (input.text("identityToken"), input.text("nonce"));
            valid_node_name(name)
                && input.proven(
                    &sign,
                    &login::apple_signin_message(&sign, &noise, name, token, nonce),
                )
        }
        _ => false,
    };
    if proven {
        error(403, "denied")
    } else {
        error(400, "bad proof")
    }
}

/// `extractBearer`: the token of a `Bearer` authorization, else nothing.
fn bearer(authorization: &str) -> &str {
    match authorization.trim().split_at_checked(7) {
        Some((scheme, token)) if scheme.eq_ignore_ascii_case("bearer ") => token.trim(),
        _ => "",
    }
}

/// A request body read as Go's `decode` reads it: exact member names, each once, and typed values.
pub struct Input {
    texts: HashMap<String, String>,
    pub ts: u64,
    pub assertion: Option<Assertion>,
}

impl Input {
    /// `extra` names the members that are not strings: `ts` and `assertion`.
    pub fn read(body: &[u8], texts: &[&str], extra: &[&str]) -> Option<Self> {
        let names: Vec<&str> = texts.iter().chain(extra).copied().collect();
        let object = strictjson::unmarshal_exact(body, &names).ok()?;
        let fields = Fields::of(&object, &names).ok()?;
        let texts = texts
            .iter()
            .map(|n| Some(((*n).to_owned(), fields.string(n).ok()?)))
            .collect::<Option<_>>()?;
        let assertion = if extra.contains(&"assertion") {
            let v: Value = serde_json::from_slice(body).ok()?;
            match v.get("assertion") {
                None | Some(Value::Null) => None,
                Some(a) => Some(serde_json::from_value(a.clone()).ok()?),
            }
        } else {
            None
        };
        Some(Self {
            texts,
            ts: fields.u64("ts").ok()?,
            assertion,
        })
    }

    pub fn text(&self, name: &str) -> &str {
        self.texts.get(name).map_or("", String::as_str)
    }

    pub fn key(&self, name: &str) -> Option<[u8; 32]> {
        decode_key_32(self.text(name)).ok()
    }

    /// The `proof` member signs `message` with `key`.
    pub fn proven(&self, key: &[u8; 32], message: &[u8]) -> bool {
        decode_b64url(self.text("proof")).is_ok_and(|p| verify_ed25519(key, message, &p).is_ok())
    }

    /// The request's time is within the proof window.
    pub fn fresh(&self, now_ms: i64) -> bool {
        i64::try_from(self.ts).is_ok_and(|ts| (now_ms - ts).abs() <= PROOF_WINDOW_MS)
    }
}

pub fn millis(t: SystemTime) -> i64 {
    let since = t.duration_since(UNIX_EPOCH).expect("a clock after 1970");
    i64::try_from(since.as_millis()).expect("a time in milliseconds")
}

fn since(now: SystemTime, then: SystemTime) -> Duration {
    now.duration_since(then).unwrap_or_default()
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    fill_random(&mut b).expect("the system's randomness");
    b
}

/// Eight Crockford base32 characters in two groups.
fn user_code() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut code: String = random::<8>()
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(b % 32)]))
        .collect();
    code.insert(4, '-');
    code
}
