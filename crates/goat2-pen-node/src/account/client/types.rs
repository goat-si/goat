//! The login service's answer types with Go's JSON shapes (`pen/internal/login/client.go:62-122, 557-613, 651-656,
//! 713-744`, `login.go:116-120`, `vouch.go:16-26`): decoded with `json.Unmarshal`'s rules ([`super::godec`]) and
//! encoded as `json.Marshal` writes them (field order, `omitempty`). Credentials (device codes, entitlement JWTs) are
//! [`Secret`]s: wiped on drop, redacted in Debug.
//!
//! Owner: lane P2-G (account), part `local`.

use goat2_pen_proto::control::Secret;
use goat2_pen_proto::control::answers;
use goat2_pen_proto::login::{Assertion, LoginKey};
use goat2_pen_proto::strictjson::{self, Value};
use serde::Serialize;

use super::godec::{Dec, GoJson};

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(n: &i64) -> bool {
    *n == 0
}
fn is_zero_u(n: &u64) -> bool {
    *n == 0
}

fn secret(d: &mut Dec, f: &strictjson::Fields<'_>, name: &'static str, dst: &mut Secret) {
    let mut s = String::new();
    s.push_str(dst);
    d.string(f, name, &mut s);
    *dst = Secret::from(s);
}

/// `Start`: the device/start answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Start {
    #[serde(rename = "deviceCode")]
    pub device_code: Secret,
    #[serde(rename = "userCode")]
    pub user_code: Secret,
    #[serde(rename = "verificationUri")]
    pub verification_uri: String,
    #[serde(
        rename = "verificationUriComplete",
        skip_serializing_if = "String::is_empty"
    )]
    pub verification_uri_complete: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub provider: String,
    /// Go `int` (seconds).
    pub interval: i64,
    /// Go `int` (seconds).
    #[serde(rename = "expiresIn")]
    pub expires_in: i64,
}

impl GoJson for Start {
    const NAME: &'static str = "login.Start";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "deviceCode",
                "userCode",
                "verificationUri",
                "verificationUriComplete",
                "provider",
                "interval",
                "expiresIn",
            ],
        );
        secret(d, &f, "deviceCode", &mut self.device_code);
        secret(d, &f, "userCode", &mut self.user_code);
        d.string(&f, "verificationUri", &mut self.verification_uri);
        d.string(
            &f,
            "verificationUriComplete",
            &mut self.verification_uri_complete,
        );
        d.string(&f, "provider", &mut self.provider);
        d.int(&f, "interval", "int", &mut self.interval);
        d.int(&f, "expiresIn", "int", &mut self.expires_in);
    }
}

/// `Key` (`login.go:116-120`): a login key, `{"kid","pub"}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Key {
    pub kid: String,
    #[serde(rename = "pub")]
    pub public: String,
}

impl Key {
    /// The protocol crate's key, for [`Assertion::verify`].
    pub fn login_key(&self) -> LoginKey {
        LoginKey {
            kid: self.kid.clone(),
            pub_b64: self.public.clone(),
        }
    }

    /// The key as a mesh account binding carries it (`mesh.Account.LoginKey`).
    pub fn mesh_key(&self) -> goat2_pen_proto::mesh::record::LoginKey {
        goat2_pen_proto::mesh::record::LoginKey {
            kid: self.kid.clone(),
            pub_key: self.public.clone(),
        }
    }

    fn apply_members(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["kid", "pub"]);
        d.string(&f, "kid", &mut self.kid);
        d.string(&f, "pub", &mut self.public);
    }
}

impl GoJson for Key {
    const NAME: &'static str = "login.Key";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        self.apply_members(d, v);
    }
}

/// `AccountIdentity`: one linked external identity under a canonical account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AccountIdentity {
    pub provider: String,
    #[serde(rename = "providerSub")]
    pub provider_sub: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(rename = "displayName", skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(skip_serializing_if = "is_false")]
    pub verified: bool,
    /// Unix ms (Go `int64`).
    #[serde(rename = "linkedAt", skip_serializing_if = "is_zero")]
    pub linked_at: i64,
}

impl AccountIdentity {
    pub(crate) fn apply_members(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "provider",
                "providerSub",
                "email",
                "displayName",
                "verified",
                "linkedAt",
            ],
        );
        d.string(&f, "provider", &mut self.provider);
        d.string(&f, "providerSub", &mut self.provider_sub);
        d.string(&f, "email", &mut self.email);
        d.string(&f, "displayName", &mut self.display_name);
        d.boolean(&f, "verified", &mut self.verified);
        d.int(&f, "linkedAt", "int64", &mut self.linked_at);
    }

    /// The control answer's identity.
    pub fn to_answer(&self) -> answers::AccountIdentity {
        answers::AccountIdentity {
            provider: self.provider.clone(),
            provider_sub: self.provider_sub.clone(),
            email: self.email.clone(),
            display_name: self.display_name.clone(),
            verified: self.verified,
            linked_at: self.linked_at,
        }
    }

    /// The identity as `json.Marshal` writes it, for the state files.
    pub(crate) fn to_value(&self) -> Value {
        let mut m = vec![
            ("provider".to_owned(), Value::str(&self.provider)),
            ("providerSub".to_owned(), Value::str(&self.provider_sub)),
        ];
        if !self.email.is_empty() {
            m.push(("email".into(), Value::str(&self.email)));
        }
        if !self.display_name.is_empty() {
            m.push(("displayName".into(), Value::str(&self.display_name)));
        }
        if self.verified {
            m.push(("verified".into(), Value::Bool(true)));
        }
        if self.linked_at != 0 {
            m.push(("linkedAt".into(), Value::int(self.linked_at)));
        }
        Value::Object(m)
    }
}

/// `Account`: the signed-in account, with its canonical id and linked identities.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Account {
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    pub sub: String,
    pub email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(rename = "displayName", skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(rename = "account_identities", skip_serializing_if = "Vec::is_empty")]
    pub identities: Vec<AccountIdentity>,
}

impl Account {
    /// `CanonicalAccountID`: the account id, else the subject (legacy answers).
    pub fn canonical_account_id(&self) -> &str {
        if self.account_id.is_empty() {
            &self.sub
        } else {
            &self.account_id
        }
    }

    fn apply_members(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "accountId",
                "sub",
                "email",
                "provider",
                "displayName",
                "account_identities",
            ],
        );
        d.string(&f, "accountId", &mut self.account_id);
        d.string(&f, "sub", &mut self.sub);
        d.string(&f, "email", &mut self.email);
        d.string(&f, "provider", &mut self.provider);
        d.string(&f, "displayName", &mut self.display_name);
        let mut ids = (!self.identities.is_empty()).then(|| self.identities.clone());
        d.list(
            &f,
            "account_identities",
            "login.AccountIdentity",
            &mut ids,
            |d, v, x| x.apply_members(d, v),
        );
        self.identities = ids.unwrap_or_default();
    }
}

impl GoJson for Account {
    const NAME: &'static str = "login.Account";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        self.apply_members(d, v);
    }
}

/// `OfferedMember`: a node the registry lists under the account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct OfferedMember {
    #[serde(rename = "nodeId")]
    pub node_id: String,
    #[serde(rename = "signPub")]
    pub sign_pub: String,
    #[serde(rename = "noisePub")]
    pub noise_pub: String,
    pub name: String,
    /// `host` or `phone`; a service that does not say lists machines only.
    #[serde(rename = "deviceKind", skip_serializing_if = "String::is_empty")]
    pub device_kind: String,
}

impl OfferedMember {
    /// Whether the entry is a machine that can admit another one (a phone cannot).
    pub fn is_host(&self) -> bool {
        self.device_kind.is_empty() || self.device_kind == "host"
    }

    fn apply_members(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["nodeId", "signPub", "noisePub", "name", "deviceKind"]);
        d.string(&f, "nodeId", &mut self.node_id);
        d.string(&f, "signPub", &mut self.sign_pub);
        d.string(&f, "noisePub", &mut self.noise_pub);
        d.string(&f, "name", &mut self.name);
        d.string(&f, "deviceKind", &mut self.device_kind);
    }
}

/// `Capabilities`: what the login service says it can do for this sign-in. Anything it does not understand is absent: a
/// capability of an unknown shape must not end a sign-in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Capabilities {
    /// The person may make another fleet the account's (`POST /v1/account/fleet/reset`).
    #[serde(rename = "fleetReset", skip_serializing_if = "is_false")]
    pub fleet_reset: bool,
}

impl Capabilities {
    fn is_none(&self) -> bool {
        *self == Capabilities::default()
    }
    fn of(v: &Value) -> Self {
        let Value::Object(m) = v else {
            return Capabilities::default();
        };
        let last = m.iter().rev().find(|(k, _)| k == "fleetReset");
        Capabilities {
            fleet_reset: matches!(last, Some((_, Value::Bool(true)))),
        }
    }
}

/// `OfferedMesh`: the mesh the registry holds for the account. `members` is `None` for Go's nil slice (`null`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct OfferedMesh {
    #[serde(rename = "meshId")]
    pub mesh_id: String,
    pub members: Option<Vec<OfferedMember>>,
}

impl OfferedMesh {
    fn apply_members(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["meshId", "members"]);
        d.string(&f, "meshId", &mut self.mesh_id);
        d.list(
            &f,
            "members",
            "login.OfferedMember",
            &mut self.members,
            |d, v, x| x.apply_members(d, v),
        );
    }
}

/// `Token`: the device/token (and apple/signin) 200 answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Token {
    pub assertion: Option<Assertion>,
    pub account: Account,
    #[serde(rename = "loginKey")]
    pub login_key: Key,
    pub mesh: Option<OfferedMesh>,
    #[serde(skip_serializing_if = "Secret::is_empty")]
    pub entitlement: Secret,
    #[serde(skip_serializing_if = "Capabilities::is_none")]
    pub capabilities: Capabilities,
}

impl GoJson for Token {
    const NAME: &'static str = "login.Token";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "assertion",
                "account",
                "loginKey",
                "mesh",
                "entitlement",
                "capabilities",
            ],
        );
        for a in f.each("assertion") {
            if *a == Value::Null {
                self.assertion = None;
                continue;
            }
            // Assertion.UnmarshalJSON (login.go:288-304): strictjson of {"body","sig"}, then the body's checks.
            let raw = strictjson::encode(a);
            match serde_json::from_slice::<Assertion>(&raw) {
                Ok(x) => self.assertion = Some(x),
                Err(e) => {
                    if d.err.is_none() {
                        d.err = Some(format!("login: assertion: {e}"));
                    }
                }
            }
        }
        let mut account = std::mem::take(&mut self.account);
        d.object(&f, "account", "login.Account", |d, v| {
            account.apply_members(d, v)
        });
        self.account = account;
        let mut key = std::mem::take(&mut self.login_key);
        d.object(&f, "loginKey", "login.Key", |d, v| key.apply_members(d, v));
        self.login_key = key;
        for m in f.each("mesh") {
            match m {
                Value::Null => self.mesh = None,
                Value::Object(_) => {
                    let mut mesh = self.mesh.take().unwrap_or_default();
                    d.nested("mesh", |d| mesh.apply_members(d, m));
                    self.mesh = Some(mesh);
                }
                m => {
                    // Go's indirect allocates the pointer before the type check fails.
                    self.mesh.get_or_insert_with(OfferedMesh::default);
                    d.mistyped(m, "mesh", "login.OfferedMesh");
                }
            }
        }
        secret(d, &f, "entitlement", &mut self.entitlement);
        for v in f.each("capabilities") {
            self.capabilities = Capabilities::of(v);
        }
    }
}

/// `FleetResetResult`: the 200 answer of POST /v1/account/fleet/reset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FleetResetResult {
    pub ok: bool,
    pub mesh_id: String,
    pub node_id: String,
    pub displaced_count: i64,
    pub entitlement: Secret,
}

impl GoJson for FleetResetResult {
    const NAME: &'static str = "login.FleetResetResult";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &["ok", "meshId", "nodeId", "displacedCount", "entitlement"],
        );
        d.boolean(&f, "ok", &mut self.ok);
        d.string(&f, "meshId", &mut self.mesh_id);
        d.string(&f, "nodeId", &mut self.node_id);
        d.int(&f, "displacedCount", "int", &mut self.displaced_count);
        secret(d, &f, "entitlement", &mut self.entitlement);
    }
}

/// `RegisterResult`: the 200 body of POST /v1/mesh/register.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RegisterResult {
    #[serde(skip_serializing_if = "is_false")]
    pub ok: bool,
    #[serde(rename = "nodeId", skip_serializing_if = "String::is_empty")]
    pub node_id: String,
    #[serde(rename = "meshId", skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    #[serde(rename = "deviceKind", skip_serializing_if = "String::is_empty")]
    pub device_kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(skip_serializing_if = "Secret::is_empty")]
    pub entitlement: Secret,
}

impl GoJson for RegisterResult {
    const NAME: &'static str = "login.RegisterResult";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "ok",
                "nodeId",
                "meshId",
                "deviceKind",
                "label",
                "entitlement",
            ],
        );
        d.boolean(&f, "ok", &mut self.ok);
        d.string(&f, "nodeId", &mut self.node_id);
        d.string(&f, "meshId", &mut self.mesh_id);
        d.string(&f, "deviceKind", &mut self.device_kind);
        d.string(&f, "label", &mut self.label);
        secret(d, &f, "entitlement", &mut self.entitlement);
    }
}

/// `EntitlementRefreshResult`: the 200 body of POST /v1/entitlement/refresh. The `Option<i64>` counts are Go's
/// `*int`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EntitlementRefreshResult {
    pub entitlement: Secret,
    #[serde(rename = "expiresAt", skip_serializing_if = "is_zero")]
    pub expires_at: i64,
    #[serde(rename = "deviceKind", skip_serializing_if = "String::is_empty")]
    pub device_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tier: String,
    #[serde(rename = "relayAllowed")]
    pub relay_allowed: bool,
    #[serde(rename = "capBytes", skip_serializing_if = "is_zero_u")]
    pub cap_bytes: u64,
    #[serde(skip_serializing_if = "is_false")]
    pub unmetered: bool,
    #[serde(rename = "maxHosts", skip_serializing_if = "Option::is_none")]
    pub max_hosts: Option<i64>,
    #[serde(rename = "maxPhones", skip_serializing_if = "Option::is_none")]
    pub max_phones: Option<i64>,
    #[serde(rename = "activeHosts", skip_serializing_if = "Option::is_none")]
    pub active_hosts: Option<i64>,
    #[serde(rename = "activePhones", skip_serializing_if = "Option::is_none")]
    pub active_phones: Option<i64>,
    #[serde(rename = "allowProxy")]
    pub allow_proxy: bool,
    #[serde(rename = "maxRateMibS", skip_serializing_if = "is_zero")]
    pub max_rate_mib_s: i64,
}

impl GoJson for EntitlementRefreshResult {
    const NAME: &'static str = "login.EntitlementRefreshResult";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "entitlement",
                "expiresAt",
                "deviceKind",
                "scopes",
                "tier",
                "relayAllowed",
                "capBytes",
                "unmetered",
                "maxHosts",
                "maxPhones",
                "activeHosts",
                "activePhones",
                "allowProxy",
                "maxRateMibS",
            ],
        );
        secret(d, &f, "entitlement", &mut self.entitlement);
        d.int(&f, "expiresAt", "int64", &mut self.expires_at);
        d.string(&f, "deviceKind", &mut self.device_kind);
        d.strings(&f, "scopes", &mut self.scopes);
        d.string(&f, "tier", &mut self.tier);
        d.boolean(&f, "relayAllowed", &mut self.relay_allowed);
        d.uint(&f, "capBytes", &mut self.cap_bytes);
        d.boolean(&f, "unmetered", &mut self.unmetered);
        d.opt_int(&f, "maxHosts", &mut self.max_hosts);
        d.opt_int(&f, "maxPhones", &mut self.max_phones);
        d.opt_int(&f, "activeHosts", &mut self.active_hosts);
        d.opt_int(&f, "activePhones", &mut self.active_phones);
        d.boolean(&f, "allowProxy", &mut self.allow_proxy);
        d.int(&f, "maxRateMibS", "int", &mut self.max_rate_mib_s);
    }
}

/// `DeleteAccountResponse`: the outcome of DELETE /v1/account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DeleteAccountResponse {
    pub deleted: bool,
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    #[serde(rename = "alreadyDeleted", skip_serializing_if = "is_false")]
    pub already: bool,
}

impl GoJson for DeleteAccountResponse {
    const NAME: &'static str = "login.DeleteAccountResponse";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["deleted", "accountId", "alreadyDeleted"]);
        d.boolean(&f, "deleted", &mut self.deleted);
        d.string(&f, "accountId", &mut self.account_id);
        d.boolean(&f, "alreadyDeleted", &mut self.already);
    }
}

/// `EarlyAccessStatus`: the outcome of POST /v1/early-access/redeem and GET /v1/early-access/status. `entitlement` is
/// the fresh relay JWT a redemption may carry; [`EarlyAccessStatus::to_answer`] drops it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EarlyAccessStatus {
    #[serde(skip_serializing_if = "is_false")]
    pub redeemed: bool,
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(rename = "relayAllowed")]
    pub relay_allowed: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tier: String,
    #[serde(rename = "capGibPerMonth", skip_serializing_if = "Option::is_none")]
    pub cap_gib_per_month: Option<i64>,
    #[serde(rename = "capBytes", skip_serializing_if = "is_zero_u")]
    pub cap_bytes: u64,
    #[serde(skip_serializing_if = "is_false")]
    pub unmetered: bool,
    #[serde(rename = "maxHosts", skip_serializing_if = "Option::is_none")]
    pub max_hosts: Option<i64>,
    #[serde(rename = "maxPhones", skip_serializing_if = "Option::is_none")]
    pub max_phones: Option<i64>,
    #[serde(rename = "allowProxy", skip_serializing_if = "is_false")]
    pub allow_proxy: bool,
    #[serde(rename = "maxRateMibS", skip_serializing_if = "is_zero")]
    pub max_rate_mib_s: i64,
    #[serde(rename = "activeHosts", skip_serializing_if = "Option::is_none")]
    pub active_hosts: Option<i64>,
    #[serde(rename = "activePhones", skip_serializing_if = "Option::is_none")]
    pub active_phones: Option<i64>,
    #[serde(rename = "redeemedAt", skip_serializing_if = "is_zero")]
    pub redeemed_at: i64,
    #[serde(skip_serializing_if = "Secret::is_empty")]
    pub entitlement: Secret,
}

impl GoJson for EarlyAccessStatus {
    const NAME: &'static str = "login.EarlyAccessStatus";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "redeemed",
                "accountId",
                "status",
                "relayAllowed",
                "tier",
                "capGibPerMonth",
                "capBytes",
                "unmetered",
                "maxHosts",
                "maxPhones",
                "allowProxy",
                "maxRateMibS",
                "activeHosts",
                "activePhones",
                "redeemedAt",
                "entitlement",
            ],
        );
        d.boolean(&f, "redeemed", &mut self.redeemed);
        d.string(&f, "accountId", &mut self.account_id);
        d.string(&f, "status", &mut self.status);
        d.boolean(&f, "relayAllowed", &mut self.relay_allowed);
        d.string(&f, "tier", &mut self.tier);
        d.opt_int(&f, "capGibPerMonth", &mut self.cap_gib_per_month);
        d.uint(&f, "capBytes", &mut self.cap_bytes);
        d.boolean(&f, "unmetered", &mut self.unmetered);
        d.opt_int(&f, "maxHosts", &mut self.max_hosts);
        d.opt_int(&f, "maxPhones", &mut self.max_phones);
        d.boolean(&f, "allowProxy", &mut self.allow_proxy);
        d.int(&f, "maxRateMibS", "int", &mut self.max_rate_mib_s);
        d.opt_int(&f, "activeHosts", &mut self.active_hosts);
        d.opt_int(&f, "activePhones", &mut self.active_phones);
        d.int(&f, "redeemedAt", "int64", &mut self.redeemed_at);
        secret(d, &f, "entitlement", &mut self.entitlement);
    }
}

impl EarlyAccessStatus {
    /// `normalizeEarlyAccessStatus` (`client.go:736-744`).
    pub fn normalize(&mut self) {
        if !self.relay_allowed || self.tier.eq_ignore_ascii_case("waitlist") {
            "waitlist".clone_into(&mut self.status);
            return;
        }
        if self.status.is_empty() {
            "early_access".clone_into(&mut self.status);
        }
    }

    /// The control answer (`account.early_access.redeem`): every field but the entitlement, which never leaves the
    /// node (`account.go:1497-1498`).
    pub fn to_answer(&self) -> answers::EarlyAccessStatus {
        answers::EarlyAccessStatus {
            redeemed: self.redeemed,
            account_id: self.account_id.clone(),
            status: self.status.clone(),
            relay_allowed: self.relay_allowed,
            tier: self.tier.clone(),
            cap_gib_per_month: self.cap_gib_per_month,
            cap_bytes: self.cap_bytes,
            unmetered: self.unmetered,
            max_hosts: self.max_hosts,
            max_phones: self.max_phones,
            allow_proxy: self.allow_proxy,
            max_rate_mib_s: self.max_rate_mib_s,
            active_hosts: self.active_hosts,
            active_phones: self.active_phones,
            redeemed_at: self.redeemed_at,
        }
    }
}

/// `VouchResult` (`vouch.go:16-26`): the registry's answer to a mesh member registration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct VouchResult {
    pub ok: bool,
    #[serde(rename = "nodeId")]
    pub node_id: String,
    #[serde(rename = "meshId")]
    pub mesh_id: String,
    #[serde(rename = "deviceKind")]
    pub device_kind: String,
    pub vouched: bool,
    #[serde(rename = "alreadyRegistered")]
    pub already_registered: bool,
    #[serde(rename = "activeHosts")]
    pub active_hosts: i64,
    #[serde(rename = "maxHosts")]
    pub max_hosts: i64,
}

impl GoJson for VouchResult {
    const NAME: &'static str = "login.VouchResult";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "ok",
                "nodeId",
                "meshId",
                "deviceKind",
                "vouched",
                "alreadyRegistered",
                "activeHosts",
                "maxHosts",
            ],
        );
        d.boolean(&f, "ok", &mut self.ok);
        d.string(&f, "nodeId", &mut self.node_id);
        d.string(&f, "meshId", &mut self.mesh_id);
        d.string(&f, "deviceKind", &mut self.device_kind);
        d.boolean(&f, "vouched", &mut self.vouched);
        d.boolean(&f, "alreadyRegistered", &mut self.already_registered);
        d.int(&f, "activeHosts", "int", &mut self.active_hosts);
        d.int(&f, "maxHosts", "int", &mut self.max_hosts);
    }
}

/// `GET /v1/keys`'s body: `{"keys": [...]}` (`None` is a nil list).
#[derive(Debug, Clone, Default)]
pub(crate) struct KeysAnswer {
    pub keys: Option<Vec<Key>>,
}

impl GoJson for KeysAnswer {
    const NAME: &'static str = "";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["keys"]);
        d.list(&f, "keys", "login.Key", &mut self.keys, |d, v, k| {
            k.apply_members(d, v)
        });
    }
}

/// `POST /v1/account/identities/link`'s body: `{"account": {...}}`.
#[derive(Debug, Clone, Default)]
pub(crate) struct LinkAnswer {
    pub account: Account,
}

impl GoJson for LinkAnswer {
    const NAME: &'static str = "";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["account"]);
        let mut account = std::mem::take(&mut self.account);
        d.object(&f, "account", "login.Account", |d, v| {
            account.apply_members(d, v)
        });
        self.account = account;
    }
}

/// The `{"error","code"}` of an early-access 410 (`client.go:824-832`).
#[derive(Debug, Clone, Default)]
pub(crate) struct GoneAnswer {
    pub error: String,
    pub code: String,
}

impl GoJson for GoneAnswer {
    const NAME: &'static str = "";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["error", "code"]);
        d.string(&f, "error", &mut self.error);
        d.string(&f, "code", &mut self.code);
    }
}

#[cfg(test)]
mod tests {
    use super::super::godec::unmarshal;
    use super::*;
    use goat2_pen_proto::control::goencode::marshal;

    #[test]
    fn start_and_account_round_trip_go_shapes() {
        let (s, r) = unmarshal::<Start>(
            br#"{"deviceCode":"dc","userCode":"AB-CD","verificationUri":"u","Interval":3,"expiresIn":600,"extra":1}"#,
        );
        r.unwrap();
        assert_eq!(&*s.device_code, "dc");
        assert_eq!(s.interval, 3);
        assert_eq!(
            String::from_utf8(marshal(&s).unwrap()).unwrap(),
            r#"{"deviceCode":"dc","userCode":"AB-CD","verificationUri":"u","interval":3,"expiresIn":600}"#
        );
        let (a, r) = unmarshal::<Account>(
            br#"{"sub":"s","email":"e<","account_identities":[{"provider":"google","providerSub":"g","verified":true}]}"#,
        );
        r.unwrap();
        assert_eq!(a.canonical_account_id(), "s");
        assert_eq!(
            String::from_utf8(marshal(&a).unwrap()).unwrap(),
            r#"{"sub":"s","email":"e\u003c","account_identities":[{"provider":"google","providerSub":"g","verified":true}]}"#
        );
    }

    #[test]
    fn token_mesh_and_counts() {
        let (t, r) = unmarshal::<Token>(
            br#"{"assertion":null,"account":{"sub":"s"},"loginKey":{"kid":"k","pub":"p"},"mesh":{"meshId":"m","members":null},"entitlement":"jwt"}"#,
        );
        r.unwrap();
        assert!(t.assertion.is_none());
        assert_eq!(t.mesh.as_ref().map(|m| m.mesh_id.as_str()), Some("m"));
        assert_eq!(t.mesh.as_ref().and_then(|m| m.members.clone()), None);
        assert_eq!(&*t.entitlement, "jwt");
        assert!(!format!("{t:?}").contains("jwt"));
        let (_, r) = unmarshal::<Token>(br#"{"assertion":{"body":"x"}}"#);
        assert!(r.unwrap_err().starts_with("login: assertion: "));
        let (_, r) = unmarshal::<Token>(br#"{"mesh":5}"#);
        assert_eq!(
            r.unwrap_err(),
            "json: cannot unmarshal number into Go struct field Token.mesh of type login.OfferedMesh"
        );
        let (e, r) = unmarshal::<EntitlementRefreshResult>(
            br#"{"entitlement":"t","activeHosts":2,"activePhones":null,"maxHosts":0}"#,
        );
        r.unwrap();
        assert_eq!(
            (e.active_hosts, e.active_phones, e.max_hosts),
            (Some(2), None, Some(0))
        );
        let mut ea = EarlyAccessStatus {
            relay_allowed: true,
            ..Default::default()
        };
        ea.normalize();
        assert_eq!(ea.status, "early_access");
        ea.tier = "WaitList".into();
        ea.normalize();
        assert_eq!(ea.status, "waitlist");
    }
}
