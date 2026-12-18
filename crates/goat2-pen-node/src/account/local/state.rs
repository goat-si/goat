//! This node's account files and the state they hold: `account_state.json` (`LocalAccountState` without its secret),
//! `entitlement.token`, `delete_intent.json`, the `account-signed-out` marker and the `account-deleted.hold` relay hold,
//! with Go's formats (`json.MarshalIndent(v, "", "  ")` plus LF, 0600, atomic writes) and Go's reading rules.
//!
//! Ports `pen/internal/daemon/account.go:720-1052` (`deleteIntent`, `LocalAccountState`, `zeroSecretBytes`,
//! `loadLocalAccountState`, `persist*`, `*DeleteIntent`, `entitlementToken`, `LoadEntitlementToken`,
//! `setSignedOutMarker`, `isSignedOutMarker`, `signedIn`, the deletion hold) and `daemon.go:596-603` (loading at start).
//!
//! Owner: lane P2-G (account), part `local`.

use std::sync::atomic::Ordering;

use goat2_pen_proto::strictjson::{self, Value};
use goat2_pen_store::Home;
use zeroize::Zeroizing;

use super::super::Account;
use super::super::client::AccountIdentity;
use super::super::client::godec::{Dec, GoJson, unmarshal_into};
use super::seams;

/// `accountStateFile`.
pub const ACCOUNT_STATE_FILE: &str = "account_state.json";
/// `entitlementTokenFile`.
pub const ENTITLEMENT_TOKEN_FILE: &str = "entitlement.token";
/// `deleteIntentFile`.
pub const DELETE_INTENT_FILE: &str = "delete_intent.json";
/// `accountSignedOutFile`: an explicit local sign-out while mesh.json stays bound.
pub const ACCOUNT_SIGNED_OUT_FILE: &str = "account-signed-out";
/// `accountDeletedHoldFile`: a gated node whose account deletion took its uplinks down keeps them down until a
/// sign-in removes it.
pub const ACCOUNT_DELETED_HOLD_FILE: &str = "account-deleted.hold";
/// `DeleteAccountConfirmPhrase`.
pub const DELETE_ACCOUNT_CONFIRM_PHRASE: &str = "DELETE ACCOUNT";

/// `LocalAccountState`: the canonical account metadata, linked identities and push devices this node caches, and
/// the entitlement JWT (`EntitlementRaw`, never written to `account_state.json`: it lives in `entitlement.token`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LocalAccountState {
    pub account_id: String,
    pub login_url: String,
    pub provider: String,
    pub identities: Vec<AccountIdentity>,
    pub push_device_ids: Vec<String>,
    /// The entitlement JWT bytes (wiped when dropped or replaced).
    pub entitlement_raw: Zeroizing<Vec<u8>>,
    pub mesh_vouched: bool,
}

impl std::fmt::Debug for LocalAccountState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalAccountState")
            .field("account_id", &self.account_id)
            .field("login_url", &self.login_url)
            .field("provider", &self.provider)
            .field("identities", &self.identities.len())
            .field("push_device_ids", &self.push_device_ids.len())
            .field("entitlement", &!self.entitlement_raw.is_empty())
            .field("mesh_vouched", &self.mesh_vouched)
            .finish()
    }
}

const STATE_NAMES: &[&str] = &[
    "accountId",
    "loginUrl",
    "provider",
    "account_identities",
    "pushDeviceIds",
    "meshVouched",
];

impl GoJson for LocalAccountState {
    const NAME: &'static str = "daemon.LocalAccountState";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, STATE_NAMES);
        d.string(&f, "accountId", &mut self.account_id);
        d.string(&f, "loginUrl", &mut self.login_url);
        d.string(&f, "provider", &mut self.provider);
        let mut ids = (!self.identities.is_empty()).then(|| self.identities.clone());
        d.list(
            &f,
            "account_identities",
            "login.AccountIdentity",
            &mut ids,
            |d, v, x| x.apply_members(d, v),
        );
        self.identities = ids.unwrap_or_default();
        let mut push = (!self.push_device_ids.is_empty()).then(|| self.push_device_ids.clone());
        d.strings(&f, "pushDeviceIds", &mut push);
        self.push_device_ids = push.unwrap_or_default();
        d.boolean(&f, "meshVouched", &mut self.mesh_vouched);
    }
}

impl LocalAccountState {
    /// `account_state.json`'s value: Go's field order, `omitempty` members left out, no entitlement.
    pub fn to_value(&self) -> Value {
        let mut m = Vec::new();
        if !self.account_id.is_empty() {
            m.push(("accountId".to_owned(), Value::str(&self.account_id)));
        }
        if !self.login_url.is_empty() {
            m.push(("loginUrl".to_owned(), Value::str(&self.login_url)));
        }
        if !self.provider.is_empty() {
            m.push(("provider".to_owned(), Value::str(&self.provider)));
        }
        if !self.identities.is_empty() {
            let ids = self
                .identities
                .iter()
                .map(AccountIdentity::to_value)
                .collect();
            m.push(("account_identities".to_owned(), Value::Array(ids)));
        }
        if !self.push_device_ids.is_empty() {
            m.push((
                "pushDeviceIds".to_owned(),
                Value::strings(Some(&self.push_device_ids)),
            ));
        }
        if self.mesh_vouched {
            m.push(("meshVouched".to_owned(), Value::Bool(true)));
        }
        Value::Object(m)
    }

    /// The file's bytes: `json.MarshalIndent(st, "", "  ")` plus LF.
    pub fn encode(&self) -> Vec<u8> {
        let mut b = strictjson::encode_indent(&self.to_value());
        b.push(b'\n');
        b
    }

    /// `json.Unmarshal` of the file (`ReadJSON`): any error refuses the whole file, as Go then keeps no state.
    pub fn decode(b: &[u8]) -> Result<Self, String> {
        let mut st = LocalAccountState::default();
        unmarshal_into(b, &mut st)?;
        Ok(st)
    }

    /// The entitlement as text, trimmed (`strings.TrimSpace(string(EntitlementRaw))`).
    pub fn entitlement(&self) -> String {
        String::from_utf8_lossy(&self.entitlement_raw)
            .trim()
            .to_owned()
    }

    /// The non-secret copy that `account_state.json` holds.
    pub(crate) fn without_secret(&self) -> LocalAccountState {
        LocalAccountState {
            entitlement_raw: Zeroizing::new(Vec::new()),
            ..self.clone()
        }
    }
}

/// `deleteIntent`: an account deletion that started (`delete_intent.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteIntent {
    pub account_id: String,
    pub login_url: String,
    pub started_at_ms: i64,
    pub remote_deleted: bool,
}

impl GoJson for DeleteIntent {
    const NAME: &'static str = "daemon.deleteIntent";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &["accountId", "loginUrl", "startedAtMs", "remoteDeleted"],
        );
        d.string(&f, "accountId", &mut self.account_id);
        d.string(&f, "loginUrl", &mut self.login_url);
        d.int(&f, "startedAtMs", "int64", &mut self.started_at_ms);
        d.boolean(&f, "remoteDeleted", &mut self.remote_deleted);
    }
}

impl DeleteIntent {
    /// The file's value in Go's field order.
    pub fn to_value(&self) -> Value {
        let mut m = Vec::new();
        if !self.account_id.is_empty() {
            m.push(("accountId".to_owned(), Value::str(&self.account_id)));
        }
        if !self.login_url.is_empty() {
            m.push(("loginUrl".to_owned(), Value::str(&self.login_url)));
        }
        m.push(("startedAtMs".to_owned(), Value::int(self.started_at_ms)));
        m.push(("remoteDeleted".to_owned(), Value::Bool(self.remote_deleted)));
        Value::Object(m)
    }

    /// The file's bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut b = strictjson::encode_indent(&self.to_value());
        b.push(b'\n');
        b
    }

    /// `json.Unmarshal` of the file.
    pub fn decode(b: &[u8]) -> Result<Self, String> {
        let mut x = DeleteIntent::default();
        unmarshal_into(b, &mut x)?;
        Ok(x)
    }
}

/// `ReadJSON`: `Ok(None)` when the file does not exist; a read or decode error is `state: <name>: <error>` (decode)
/// or the I/O error.
fn read_json<T>(
    home: &Home,
    name: &str,
    decode: impl Fn(&[u8]) -> Result<T, String>,
) -> Result<Option<T>, String> {
    match home.read_bytes(name) {
        Ok(None) => Ok(None),
        Ok(Some(b)) => decode(&b)
            .map(Some)
            .map_err(|e| format!("state: {name}: {e}")),
        Err(e) => Err(e.to_string()),
    }
}

/// `loadLocalAccountState`'s reading: the state (`None` when neither file holds one) and the errors to log.
pub(crate) fn load_local_account_state(home: &Home) -> (Option<LocalAccountState>, Vec<String>) {
    let mut logs = Vec::new();
    let mut st = match read_json(home, ACCOUNT_STATE_FILE, LocalAccountState::decode) {
        Ok(st) => st,
        Err(e) => {
            logs.push(format!("{ACCOUNT_STATE_FILE}: {e}"));
            None
        }
    };
    match home.read_bytes(ENTITLEMENT_TOKEN_FILE) {
        Err(e) => logs.push(format!("{ENTITLEMENT_TOKEN_FILE}: {e}")),
        Ok(None) => {}
        Ok(Some(raw)) => {
            let raw = Zeroizing::new(raw);
            let trimmed = trim_bytes(&raw);
            if !trimmed.is_empty() {
                st.get_or_insert_with(LocalAccountState::default)
                    .entitlement_raw = Zeroizing::new(trimmed.to_vec());
            }
        }
    }
    (st, logs)
}

/// `bytes.TrimSpace`.
pub(crate) fn trim_bytes(b: &[u8]) -> &[u8] {
    match std::str::from_utf8(b) {
        Ok(s) => s.trim().as_bytes(),
        Err(_) => b.trim_ascii(),
    }
}

/// `LoadEntitlementToken`: the saved `entitlement.token` for standalone dialers; "" when missing or unreadable.
pub fn load_entitlement_token(home: Option<&Home>) -> String {
    let Some(home) = home else {
        return String::new();
    };
    match std::fs::read(home.path(ENTITLEMENT_TOKEN_FILE)) {
        Ok(raw) => {
            let raw = Zeroizing::new(raw);
            String::from_utf8_lossy(&raw).trim().to_owned()
        }
        Err(_) => String::new(),
    }
}

impl Account {
    fn home(&self) -> &Home {
        self.core.home()
    }

    /// `persistLocalAccountState`: writes the non-secret state, or removes the file for `None`.
    pub(crate) fn persist_local_account_state(
        &self,
        st: Option<&LocalAccountState>,
    ) -> Result<(), String> {
        match st {
            None => self
                .home()
                .remove(ACCOUNT_STATE_FILE)
                .map_err(|e| e.to_string()),
            Some(st) => self
                .home()
                .write_atomic(ACCOUNT_STATE_FILE, &st.encode(), 0o600)
                .map_err(|e| e.to_string()),
        }
    }

    /// `persistEntitlementToken`: the trimmed token, or no file for an empty one.
    pub(crate) fn persist_entitlement_token(&self, raw: &[u8]) -> Result<(), String> {
        let trimmed = trim_bytes(raw);
        if trimmed.is_empty() {
            return self
                .home()
                .remove(ENTITLEMENT_TOKEN_FILE)
                .map_err(|e| e.to_string());
        }
        self.home()
            .write_atomic(ENTITLEMENT_TOKEN_FILE, trimmed, 0o600)
            .map_err(|e| e.to_string())
    }

    /// `loadDeleteIntent`.
    pub fn load_delete_intent(&self) -> Result<Option<DeleteIntent>, String> {
        read_json(self.home(), DELETE_INTENT_FILE, DeleteIntent::decode)
    }

    /// `saveDeleteIntent`.
    pub fn save_delete_intent(&self, intent: &DeleteIntent) -> Result<(), String> {
        self.home()
            .write_atomic(DELETE_INTENT_FILE, &intent.encode(), 0o600)
            .map_err(|e| e.to_string())
    }

    /// `removeDeleteIntent`.
    pub fn remove_delete_intent(&self) -> Result<(), String> {
        self.home()
            .remove(DELETE_INTENT_FILE)
            .map_err(|e| e.to_string())
    }

    /// `entitlementToken`: the current entitlement JWT, "" when none.
    pub fn entitlement_token(&self) -> String {
        self.local.cell.current_token()
    }

    /// `setSignedOutMarker`.
    pub fn set_signed_out_marker(&self, on: bool) {
        let r = if on {
            self.home()
                .write_atomic(ACCOUNT_SIGNED_OUT_FILE, b"1\n", 0o600)
                .map_err(|e| e.to_string())
        } else {
            self.home()
                .remove(ACCOUNT_SIGNED_OUT_FILE)
                .map_err(|e| e.to_string())
        };
        if let Err(e) = r {
            self.core.log(&format!("{ACCOUNT_SIGNED_OUT_FILE}: {e}"));
        }
    }

    /// `isSignedOutMarker`.
    pub fn is_signed_out_marker(&self) -> bool {
        std::fs::metadata(self.home().path(ACCOUNT_SIGNED_OUT_FILE)).is_ok()
    }

    /// `signedIn`: an account id or an entitlement is held.
    pub fn signed_in(&self) -> bool {
        self.local.cell.with(|i| {
            i.local_acct.as_ref().is_some_and(|st| {
                !st.account_id.trim().is_empty() || !st.entitlement_raw.is_empty()
            })
        })
    }

    /// `deletionHolds`: a gated node's uplinks stay down for a deletion that runs or set the hold.
    pub fn deletion_holds(&self) -> bool {
        if !self.core.settings().zero_relay_anonymous {
            return false;
        }
        self.is_account_deleting() || self.local.deletion_hold.load(Ordering::SeqCst)
    }

    /// `setDeletionHold`: both directions fail closed. Callers hold the link lifecycle lock (Go's `relaysMu`).
    pub fn set_deletion_hold(&self, on: bool) -> Result<(), String> {
        if on {
            self.home()
                .write_atomic(ACCOUNT_DELETED_HOLD_FILE, b"1\n", 0o600)
                .map_err(|e| format!("persist the relay hold: {e}"))?;
            self.local.deletion_hold.store(true, Ordering::SeqCst);
            seams::clear_relay_latch(self);
            return Ok(());
        }
        self.local.deletion_hold.store(false, Ordering::SeqCst);
        self.home()
            .remove(ACCOUNT_DELETED_HOLD_FILE)
            .map_err(|e| format!("remove the relay hold: {e}"))
    }

    /// `beginAccountDeletion` (`account.go:1015-1024`): marks a deletion as running (false when one already is) and
    /// raises the deletion count, under `acct_save` and then the link lifecycle lock, and clears the relay latch. Go
    /// sets the flag under `relaysMu` alone; taking `acct_save` too orders the start with every mesh replacement's
    /// fence (`Account::replace_mesh_fenced`): a replacement either committed before the deletion samples the view
    /// (`DeleteAccountCascade` reads it right after this, `account.go:1973`) or sees the flag and the count.
    /// Lock order: `acct_save` before the link lifecycle lock (nothing takes `acct_save` under it).
    pub fn begin_account_deletion(&self) -> bool {
        let _save = self.acct_save();
        let _links = self.core.links_lock();
        if self
            .shared
            .deleting
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        self.shared.deletions.fetch_add(1, Ordering::SeqCst);
        seams::clear_relay_latch(self);
        true
    }

    /// `liftDeletionHold`: a sign-in on this node lifts the hold, decided again under the link lifecycle lock.
    pub fn lift_deletion_hold(&self) {
        if !self.signed_in() || !self.local.deletion_hold.load(Ordering::SeqCst) {
            return;
        }
        let _links = self.core.links_lock();
        if self.is_account_deleting() || !self.signed_in() {
            return;
        }
        if let Err(e) = self.set_deletion_hold(false) {
            self.core.log(&e);
        }
    }

    /// `bumpAcctGenLocked` (`account_qr.go:40-44`): callers hold `acct_save`.
    pub fn bump_acct_gen_locked(&self) -> u64 {
        self.shared.acct_gen.fetch_add(1, Ordering::SeqCst) + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// account_state.json as Go writes it (json.MarshalIndent of a LocalAccountState with every member).
    const GO_STATE: &str = "{\n  \"accountId\": \"acct_1\",\n  \"loginUrl\": \"https://auth.example\",\n  \"provider\": \"google\",\n  \"account_identities\": [\n    {\n      \"provider\": \"google\",\n      \"providerSub\": \"g-1\",\n      \"email\": \"a\\u003cb@example.com\",\n      \"displayName\": \"A\",\n      \"verified\": true,\n      \"linkedAt\": 1700000000000\n    },\n    {\n      \"provider\": \"github\",\n      \"providerSub\": \"h-2\"\n    }\n  ],\n  \"pushDeviceIds\": [\n    \"dev-1\",\n    \"dev:2\"\n  ],\n  \"meshVouched\": true\n}\n";

    #[test]
    fn account_state_round_trips_go_bytes() {
        let st = LocalAccountState::decode(GO_STATE.as_bytes()).unwrap();
        assert_eq!(st.account_id, "acct_1");
        assert_eq!(st.identities[0].email, "a<b@example.com");
        assert_eq!(st.push_device_ids, vec!["dev-1", "dev:2"]);
        assert!(st.mesh_vouched);
        assert_eq!(String::from_utf8(st.encode()).unwrap(), GO_STATE);
        assert_eq!(LocalAccountState::default().encode(), b"{}\n");
        // An entitlement never reaches the file.
        let with = LocalAccountState {
            account_id: "a".into(),
            entitlement_raw: Zeroizing::new(b"jwt".to_vec()),
            ..Default::default()
        };
        assert_eq!(with.encode(), b"{\n  \"accountId\": \"a\"\n}\n");
        assert!(!format!("{with:?}").contains("jwt"));
        assert!(LocalAccountState::decode(b"{\"accountId\":5}").is_err());
        assert!(LocalAccountState::decode(b"[").is_err());
    }

    #[test]
    fn delete_intent_round_trips_go_bytes() {
        let go = "{\n  \"accountId\": \"acct_1\",\n  \"loginUrl\": \"https://auth.example\",\n  \"startedAtMs\": 1700000000000,\n  \"remoteDeleted\": false\n}\n";
        let x = DeleteIntent::decode(go.as_bytes()).unwrap();
        assert_eq!(x.started_at_ms, 1_700_000_000_000);
        assert_eq!(String::from_utf8(x.encode()).unwrap(), go);
        let empty = "{\n  \"startedAtMs\": 0,\n  \"remoteDeleted\": true\n}\n";
        let y = DeleteIntent {
            remote_deleted: true,
            ..Default::default()
        };
        assert_eq!(String::from_utf8(y.encode()).unwrap(), empty);
        assert_eq!(trim_bytes(b" \n tok \r\n"), b"tok");
    }

    /// Go's files and reads (tests/p2g_local_oracle.json, written by the Go daemon's own persist and load functions).
    #[test]
    fn go_oracle_files_and_reads() {
        let f: serde_json::Value =
            serde_json::from_str(include_str!("../../../tests/p2g_local_oracle.json")).unwrap();
        let file = |name: &str| -> String {
            f["files"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["name"] == name)
                .unwrap()["bytes"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let full = LocalAccountState {
            account_id: "acct_1".into(),
            login_url: "https://auth.example".into(),
            provider: "google".into(),
            identities: vec![
                AccountIdentity {
                    provider: "google".into(),
                    provider_sub: "g-1".into(),
                    email: "a<b@example.com".into(),
                    display_name: "A".into(),
                    verified: true,
                    linked_at: 1_700_000_000_000,
                },
                AccountIdentity {
                    provider: "github".into(),
                    provider_sub: "h-2".into(),
                    ..AccountIdentity::default()
                },
            ],
            push_device_ids: vec!["dev-1".into(), "dev:2".into()],
            entitlement_raw: Zeroizing::new(b"secret-jwt".to_vec()),
            mesh_vouched: true,
        };
        assert_eq!(
            String::from_utf8(full.encode()).unwrap(),
            file("account_state.json#0")
        );
        assert_eq!(
            LocalAccountState::decode(file("account_state.json#0").as_bytes()).unwrap(),
            full.without_secret()
        );
        let ent_only = LocalAccountState {
            account_id: "a".into(),
            entitlement_raw: Zeroizing::new(b"secret-jwt".to_vec()),
            ..Default::default()
        };
        assert_eq!(
            String::from_utf8(ent_only.encode()).unwrap(),
            file("account_state.json#1")
        );
        assert_eq!(
            String::from_utf8(LocalAccountState::default().encode()).unwrap(),
            file("account_state.json#2")
        );
        assert_eq!(
            trim_bytes(b" tok-1 \n"),
            file("entitlement.token").as_bytes()
        );
        let intent = DeleteIntent {
            account_id: "acct_1".into(),
            login_url: "https://auth.example".into(),
            started_at_ms: 1_700_000_000_000,
            remote_deleted: false,
        };
        assert_eq!(
            String::from_utf8(intent.encode()).unwrap(),
            file("delete_intent.json#0")
        );
        let done = DeleteIntent {
            remote_deleted: true,
            ..Default::default()
        };
        assert_eq!(
            String::from_utf8(done.encode()).unwrap(),
            file("delete_intent.json#1")
        );
        let dir = tempfile::Builder::new()
            .prefix("p2g-local-")
            .tempdir()
            .unwrap();
        let home = Home::open_dir_with(
            goat2_pen_proto::wire::ChannelTag::Release,
            &dir.path().join("pen"),
            Some(dir.path()),
        )
        .unwrap();
        let reads = f["reads"].as_array().unwrap();
        assert!(reads.len() >= 14);
        for r in reads {
            let _ = home.remove(ACCOUNT_STATE_FILE);
            let _ = home.remove(ENTITLEMENT_TOKEN_FILE);
            if let Some(s) = r["state"].as_str() {
                home.write_atomic(ACCOUNT_STATE_FILE, s.as_bytes(), 0o600)
                    .unwrap();
            }
            if let Some(t) = r["token"].as_str() {
                home.write_atomic(ENTITLEMENT_TOKEN_FILE, t.as_bytes(), 0o600)
                    .unwrap();
            }
            let (st, logs) = load_local_account_state(&home);
            let loaded = match &st {
                None => "null".to_owned(),
                Some(st) => {
                    let mut b = st.encode();
                    b.pop();
                    String::from_utf8(b).unwrap()
                }
            };
            let what = r["state"].clone();
            assert_eq!(loaded, r["loaded"].as_str().unwrap(), "{what}");
            assert_eq!(
                st.map(|s| s.entitlement()).unwrap_or_default(),
                r["entitlement"].as_str().unwrap(),
                "{what}"
            );
            let want: Vec<String> = r["logs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| l.as_str().unwrap().to_owned())
                .collect();
            assert_eq!(logs, want, "{what}");
        }
    }
}
