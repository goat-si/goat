//! The answers of the one-shot control ops that [super::reply] does not cover: Daemon.do's account, pending,
//! approval, push, revocation, temp-web, phone-admit, room-key, dashboard and direct.set replies
//! (pen/internal/daemon/control.go:345-590 and the types they return), and the pending.watch and
//! phone.account.watch lines. Field order and omitempty follow Go, so [super::goencode::encoder_line] writes what
//! json.Encoder writes; Go's map[string]any answers are structs with their keys in sorted order.
//!
//! Option<Vec<T>> is a Go slice that can be nil (None encodes as null); Vec<T> is one Go always makes. Members that
//! are mesh values (mesh.Member, mesh.Card) are P1-B's types, so those answers are generic over them. Debug prints
//! every credential member as "<redacted>".

use super::reply::Status;
use super::secret::Secret;
use serde::{Serialize, Serializer};

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}
fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

/// A UTC time.Time as its MarshalJSON writes it: RFC 3339 with up to nine fraction digits, trailing zeros dropped
/// (time.RFC3339Nano). The default is Go's zero time, 0001-01-01T00:00:00Z. A year outside 0..=9999 fails to encode,
/// as in Go, and json.Encoder then writes nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GoTime {
    unix_secs: i64,
    nanos: u32,
}

/// Seconds from 0001-01-01 to 1970-01-01.
const ZERO_TIME_UNIX: i64 = -62_135_596_800;

impl Default for GoTime {
    fn default() -> Self {
        Self::ZERO
    }
}

impl GoTime {
    /// Go's zero time.
    pub const ZERO: Self = Self {
        unix_secs: ZERO_TIME_UNIX,
        nanos: 0,
    };

    /// time.Unix(secs, nanos).UTC(); nanos past a second carry into secs.
    pub fn from_unix(secs: i64, nanos: u32) -> Self {
        Self {
            unix_secs: secs.saturating_add(i64::from(nanos / 1_000_000_000)),
            nanos: nanos % 1_000_000_000,
        }
    }

    /// time.UnixMilli(ms).UTC().
    pub fn from_unix_ms(ms: i64) -> Self {
        let nanos = u32::try_from(ms.rem_euclid(1000) * 1_000_000).unwrap_or_default();
        Self::from_unix(ms.div_euclid(1000), nanos)
    }

    /// Time.IsZero.
    pub fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }

    /// The RFC 3339 text, or None for a year outside 0..=9999.
    pub fn rfc3339_nano(&self) -> Option<String> {
        let days = self.unix_secs.div_euclid(86_400);
        let second_of_day = self.unix_secs.rem_euclid(86_400);
        // days_from_civil inverted (H. Hinnant, "chrono-Compatible Low-Level Date Algorithms").
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        if !(0..=9999).contains(&year) {
            return None;
        }
        let mut text = format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            second_of_day / 3600,
            second_of_day / 60 % 60,
            second_of_day % 60
        );
        if self.nanos > 0 {
            let fraction = format!("{:09}", self.nanos);
            text.push('.');
            text.push_str(fraction.trim_end_matches('0'));
        }
        text.push('Z');
        Some(text)
    }
}

impl Serialize for GoTime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.rfc3339_nano() {
            Some(text) => serializer.serialize_str(&text),
            None => Err(serde::ser::Error::custom(
                "Time.MarshalJSON: year outside of range [0,9999]",
            )),
        }
    }
}

/// PushResult (pen/internal/daemon/push.go:34-39).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct PushResult {
    /// Member node id.
    #[serde(rename = "nodeId")]
    pub node_id: String,
    /// Member name.
    pub name: String,
    /// taken, offline, refused or an error text.
    pub result: String,
}

/// {"results":[...]}, the answer of push, revoke and leave (control.go:371-394).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ResultsReply {
    /// One per member pushed to.
    pub results: Option<Vec<PushResult>>,
}

/// {"results":[...],"status":{...}}, the answer of login-bind and account-unbind (control.go:446-466).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct BindReply {
    /// One per member pushed to.
    pub results: Option<Vec<PushResult>>,
    /// The node's status after the change.
    pub status: Status,
}

/// {"locked":...,"results":[...]}, the answer of lock (control.go:467-472).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct LockReply {
    /// The mesh's lock mode after the change.
    pub locked: bool,
    /// One per member pushed to.
    pub results: Option<Vec<PushResult>>,
}

/// ApproveResult (pen/internal/daemon/account.go:207-210), the answer of approve, account.approve and
/// account.qr.approve; M serializes as mesh.Member does.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ApproveResult<M> {
    /// The admitted member.
    pub member: M,
    /// One per member pushed to.
    pub results: Option<Vec<PushResult>>,
}

/// Pending (pen/internal/daemon/pending.go:41-70), a join request waiting for approval, as op pending lists it and
/// op deny answers it; C serializes as *mesh.Card does (None is a nil card: null).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Pending<C> {
    /// First 8 characters of the fingerprint.
    pub id: String,
    /// Fingerprint.
    pub fingerprint: String,
    /// Name.
    pub name: String,
    /// Node id.
    #[serde(rename = "nodeId")]
    pub node_id: String,
    /// Signing key.
    #[serde(rename = "signPub")]
    pub sign_pub: String,
    /// Email.
    pub email: String,
    /// Account subject.
    pub sub: String,
    /// Account id.
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    /// Login key the assertion was checked against.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kid: String,
    /// Login service URL it was checked against.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub issuer: String,
    /// The login assertion (a credential).
    pub assertion: Secret,
    /// Arrival, Unix ms.
    pub at: i64,
    /// The signed card.
    pub card: Option<C>,
    /// QR approval request id.
    #[serde(rename = "requestId", skip_serializing_if = "String::is_empty")]
    pub request_id: String,
    /// QR approval challenge (a credential).
    #[serde(rename = "qrChallenge", skip_serializing_if = "Secret::is_empty")]
    pub qr_challenge: Secret,
    /// QR expiry, Unix ms.
    #[serde(rename = "qrExpiresAt", skip_serializing_if = "is_zero_i64")]
    pub qr_expires_at: i64,
    /// The QR was used.
    #[serde(rename = "qrUsed", skip_serializing_if = "is_false")]
    pub qr_used: bool,
    /// QR verify code (a credential).
    #[serde(rename = "verifyCode", skip_serializing_if = "Secret::is_empty")]
    pub verify_code: Secret,
    /// Device OS.
    #[serde(rename = "deviceOs", skip_serializing_if = "String::is_empty")]
    pub device_os: String,
    /// Remote address seen.
    #[serde(
        rename = "observedRemoteAddr",
        skip_serializing_if = "String::is_empty"
    )]
    pub observed_remote_addr: String,
    /// Host fingerprint.
    #[serde(rename = "hostFingerprint", skip_serializing_if = "String::is_empty")]
    pub host_fingerprint: String,
    /// Mesh id.
    #[serde(rename = "meshId", skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    /// Approver node id.
    #[serde(rename = "approverNodeId", skip_serializing_if = "String::is_empty")]
    pub approver_node_id: String,
    /// Account generation.
    #[serde(rename = "acctGen", skip_serializing_if = "is_zero_u64")]
    pub acct_gen: u64,
}

/// {"pending":[...]}, the answer of op pending (control.go:473-474); a nil list encodes as null.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct PendingReply<C> {
    /// The requests.
    pub pending: Option<Vec<Pending<C>>>,
}

/// PendingView (pending.go:78-86), the sanitized pending request.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct PendingView {
    /// First 8 characters of the fingerprint.
    pub id: String,
    /// Fingerprint.
    pub fingerprint: String,
    /// Name.
    pub name: String,
    /// Node id.
    #[serde(rename = "nodeId")]
    pub node_id: String,
    /// Email.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    /// Arrival, Unix ms.
    pub at: i64,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// PhoneAccountAdmitView (pen/internal/daemon/phone_account_admit.go:35-44).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct PhoneAccountAdmitView {
    /// Request id.
    pub id: String,
    /// Device name.
    #[serde(rename = "deviceName")]
    pub device_name: String,
    /// Platform.
    pub platform: String,
    /// Email.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    /// Pairing code (a credential).
    pub code: Secret,
    /// Fingerprint.
    pub fingerprint: String,
    /// Arrival, Unix ms.
    pub at: i64,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// {"requests":[...]}, the answer of account.pending (PendingView) and phone.account.pending
/// (PhoneAccountAdmitView) (control.go:475-476, 502-503); Go makes the list, so it is never null.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct RequestsReply<T> {
    /// The requests.
    pub requests: Vec<T>,
}

/// {"denied":...}, the answer of deny (Pending) and account.deny (PendingView) (control.go:483-497).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeniedReply<T> {
    /// The denied request.
    pub denied: T,
}

/// DeniedView (pen/internal/daemon/pending.go): one denial in force, without any key; account.denied answers a
/// [`DeniedReply`] of a list of them.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeniedView {
    /// The id its fingerprint gives.
    pub id: String,
    /// Fingerprint.
    pub fingerprint: String,
    /// The machine's or phone's name.
    pub name: String,
    /// When the denial ends, Unix ms.
    #[serde(rename = "deniedUntilMs")]
    pub denied_until_ms: i64,
    /// How many denials within a day led to it (Go int).
    pub strikes: i64,
}

/// {"cleared":...}, the answer of account.undeny.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ClearedReply {
    /// There was a denial to end.
    pub cleared: bool,
}

/// One pending.watch / account.pending.watch line (account_join.go:1175-1181): json.Marshal plus LF.
pub fn pending_watch_line(requests: &[PendingView]) -> Vec<u8> {
    #[derive(Serialize)]
    struct L<'a> {
        requests: &'a [PendingView],
        t: &'static str,
    }
    super::goencode::json_line(&L {
        requests,
        t: "account-pending",
    })
}

/// One phone.account.watch line (phone_account_admit.go:105-111): json.Marshal plus LF.
pub fn phone_admits_watch_line(requests: &[PhoneAccountAdmitView]) -> Vec<u8> {
    #[derive(Serialize)]
    struct L<'a> {
        requests: &'a [PhoneAccountAdmitView],
        t: &'static str,
    }
    super::goencode::json_line(&L {
        requests,
        t: "phone-account-admits",
    })
}

/// PhoneAccountAdmitAnswer (phone_account_admit.go:49-59), the answer of phone.account.answer.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct PhoneAccountAdmitAnswer {
    /// Request id.
    pub id: String,
    /// The answer's state.
    pub state: String,
    /// Mesh id.
    #[serde(rename = "meshId", skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    /// Account generation.
    #[serde(rename = "acctGen")]
    pub acct_gen: u64,
    /// Account id.
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    /// Device name.
    #[serde(rename = "deviceName", skip_serializing_if = "String::is_empty")]
    pub device_name: String,
    /// Platform.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub platform: String,
    /// The phone's Noise key.
    #[serde(rename = "noisePub", skip_serializing_if = "String::is_empty")]
    pub noise_pub: String,
    /// Email.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
}

/// AccountMeshJoinStatus (pen/internal/daemon/account_join.go:30-51), also the answer of account.join.qr.refresh
/// (a pointer there: None encodes as null).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountMeshJoinStatus {
    /// State.
    pub state: String,
    /// Mesh id.
    #[serde(rename = "meshId", skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    /// Target mesh id.
    #[serde(rename = "targetMeshId", skip_serializing_if = "String::is_empty")]
    pub target_mesh_id: String,
    /// Request id.
    #[serde(rename = "requestId", skip_serializing_if = "String::is_empty")]
    pub request_id: String,
    /// Who queued it.
    #[serde(rename = "queuedBy", skip_serializing_if = "String::is_empty")]
    pub queued_by: String,
    /// Fingerprint.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAt", skip_serializing_if = "is_zero_i64")]
    pub expires_at: i64,
    /// Member count (Go int).
    #[serde(rename = "memberCount", skip_serializing_if = "is_zero_i64")]
    pub member_count: i64,
    /// Reason.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// Blocker.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub blocker: String,
    /// Can retry.
    #[serde(rename = "canRetry", skip_serializing_if = "is_false")]
    pub can_retry: bool,
    /// Requires sign-in.
    #[serde(rename = "requiresSignIn", skip_serializing_if = "is_false")]
    pub requires_sign_in: bool,
    /// Registration pending.
    #[serde(rename = "registrationPending", skip_serializing_if = "is_false")]
    pub registration_pending: bool,
    /// Other machines (no phones) the login service lists for the account; none outside a join flow.
    #[serde(rename = "listedHostCount", skip_serializing_if = "Option::is_none")]
    pub listed_host_count: Option<i64>,
    /// Why the state is `refused`.
    #[serde(rename = "refusalCode", skip_serializing_if = "String::is_empty")]
    pub refusal_code: String,
    /// When a denial ends, Unix ms.
    #[serde(rename = "deniedUntilMs", skip_serializing_if = "is_zero_i64")]
    pub denied_until_ms: i64,
    /// The login service lets this person make another fleet the account's.
    #[serde(rename = "fleetResetSupported", skip_serializing_if = "is_false")]
    pub fleet_reset_supported: bool,
    /// QR request id.
    #[serde(rename = "qrRequestId", skip_serializing_if = "String::is_empty")]
    pub qr_request_id: String,
    /// QR challenge (redacted in Debug).
    #[serde(rename = "qrChallenge", skip_serializing_if = "Secret::is_empty")]
    pub qr_challenge: Secret,
    /// QR expiry, Unix ms.
    #[serde(rename = "qrExpiresAt", skip_serializing_if = "is_zero_i64")]
    pub qr_expires_at: i64,
    /// QR approver node id.
    #[serde(rename = "qrApproverNodeId", skip_serializing_if = "String::is_empty")]
    pub qr_approver_node_id: String,
    /// QR device key hash.
    #[serde(rename = "qrPubKeyHash", skip_serializing_if = "String::is_empty")]
    pub qr_pub_key_hash: String,
    /// QR verify code (redacted in Debug).
    #[serde(rename = "qrVerifyCode", skip_serializing_if = "Secret::is_empty")]
    pub qr_verify_code: Secret,
}

/// AccountIdentity (pen/internal/login/client.go:74-81).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountIdentity {
    /// Provider.
    pub provider: String,
    /// The provider's subject.
    #[serde(rename = "providerSub")]
    pub provider_sub: String,
    /// Email.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    /// Display name.
    #[serde(rename = "displayName", skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    /// Verified.
    #[serde(skip_serializing_if = "is_false")]
    pub verified: bool,
    /// Link time, Unix ms.
    #[serde(rename = "linkedAt", skip_serializing_if = "is_zero_i64")]
    pub linked_at: i64,
}

/// AccountEarlyAccess (pen/internal/daemon/account.go:1192-1202); the Option counts are Go pointers (absent when nil,
/// written even when zero).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountEarlyAccess {
    /// Status.
    pub status: String,
    /// Relay allowed.
    #[serde(rename = "relayAllowed")]
    pub relay_allowed: bool,
    /// Tier.
    pub tier: String,
    /// Hosts in use.
    #[serde(rename = "hostsUsed", skip_serializing_if = "Option::is_none")]
    pub hosts_used: Option<i64>,
    /// Host limit.
    #[serde(rename = "maxHosts", skip_serializing_if = "is_zero_i64")]
    pub max_hosts: i64,
    /// Phones in use.
    #[serde(rename = "phonesUsed", skip_serializing_if = "Option::is_none")]
    pub phones_used: Option<i64>,
    /// Phone limit.
    #[serde(rename = "maxPhones", skip_serializing_if = "is_zero_i64")]
    pub max_phones: i64,
    /// Proxy allowed.
    #[serde(rename = "allowProxy")]
    pub allow_proxy: bool,
    /// Monthly cap.
    #[serde(rename = "monthlyCapBytes", skip_serializing_if = "is_zero_u64")]
    pub monthly_cap_bytes: u64,
}

/// MeshVouchStatus (pen/internal/daemon/vouch.go:25-29).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct MeshVouchStatus {
    /// Vouched clients.
    pub vouched: i64,
    /// Clients past the limit.
    #[serde(rename = "limitReached")]
    pub limit_reached: i64,
    /// Pending clients.
    pub pending: i64,
}

/// AccountStatus (account.go:1205-1221), the answer of account.status, entitlement.set and account.join.cancel.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountStatus {
    /// Bound to an account.
    pub bound: bool,
    /// Signed in.
    #[serde(rename = "signedIn")]
    pub signed_in: bool,
    /// Mesh id.
    #[serde(rename = "meshId", skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    /// Account generation.
    #[serde(rename = "acctGen")]
    pub acct_gen: u64,
    /// Account id.
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    /// Account subject.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sub: String,
    /// Login service URL.
    #[serde(rename = "loginUrl", skip_serializing_if = "String::is_empty")]
    pub login_url: String,
    /// Provider.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub provider: String,
    /// An account deletion is running.
    pub deleting: bool,
    /// Linked identities.
    #[serde(rename = "account_identities", skip_serializing_if = "Vec::is_empty")]
    pub identities: Vec<AccountIdentity>,
    /// Push device ids.
    #[serde(rename = "pushDeviceIds", skip_serializing_if = "Vec::is_empty")]
    pub push_devices: Vec<String>,
    /// Uplink state.
    pub uplink: String,
    /// Early access.
    #[serde(rename = "earlyAccess", skip_serializing_if = "Option::is_none")]
    pub early_access: Option<AccountEarlyAccess>,
    /// Mesh join.
    #[serde(rename = "meshJoin", skip_serializing_if = "Option::is_none")]
    pub mesh_join: Option<AccountMeshJoinStatus>,
    /// Mesh vouch counts.
    #[serde(rename = "meshVouch", skip_serializing_if = "Option::is_none")]
    pub mesh_vouch: Option<MeshVouchStatus>,
    /// A fleet reset on another machine keeps this one off the account.
    #[serde(
        rename = "fleetResetDisplaced",
        skip_serializing_if = "Option::is_none"
    )]
    pub fleet_reset_displaced: Option<FleetDisplaced>,
}

/// FleetDisplaced (pen/internal/daemon/fleet_reset.go).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct FleetDisplaced {
    /// When, Unix ms.
    #[serde(rename = "displacedAtMs")]
    pub displaced_at_ms: i64,
    /// The machine that did the reset.
    #[serde(rename = "actorNodeName")]
    pub actor_node_name: String,
}

/// AccountLoginResult (account.go:1418-1432), the answer of account.login and account.login.complete.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountLoginResult {
    /// Provider.
    pub provider: String,
    /// Login service URL.
    #[serde(rename = "loginUrl")]
    pub login_url: String,
    /// Verification URI.
    #[serde(rename = "verificationUri", skip_serializing_if = "String::is_empty")]
    pub verification_uri: String,
    /// User code (redacted in Debug).
    #[serde(rename = "userCode", skip_serializing_if = "Secret::is_empty")]
    pub user_code: Secret,
    /// Device code (a credential).
    #[serde(rename = "deviceCode", skip_serializing_if = "Secret::is_empty")]
    pub device_code: Secret,
    /// Poll interval (Go int).
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub interval: i64,
    /// Lifetime in seconds (Go int).
    #[serde(rename = "expiresIn", skip_serializing_if = "is_zero_i64")]
    pub expires_in: i64,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAt", skip_serializing_if = "is_zero_i64")]
    pub expires_at: i64,
    /// A native sign-in is required.
    #[serde(rename = "nativeRequired", skip_serializing_if = "is_false")]
    pub native_required: bool,
    /// `fleet_reset` for a sign-in this node keeps apart from ordinary ones.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub intent: String,
    /// Message.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// The account's status.
    pub account: AccountStatus,
    /// Early access.
    #[serde(rename = "earlyAccess", skip_serializing_if = "Option::is_none")]
    pub early_access: Option<AccountEarlyAccess>,
    /// Mesh join.
    #[serde(rename = "meshJoin", skip_serializing_if = "Option::is_none")]
    pub mesh_join: Option<AccountMeshJoinStatus>,
}

/// AccountLogoutResult (account.go:1781-1788), the answer of account.logout.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountLogoutResult {
    /// Signed out.
    #[serde(rename = "signedOut")]
    pub signed_out: bool,
    /// The node was signed in before.
    #[serde(rename = "hadAccount", skip_serializing_if = "is_false")]
    pub had_account: bool,
    /// The mesh is bound.
    #[serde(rename = "meshBound")]
    pub mesh_bound: bool,
    /// Relay mode.
    #[serde(rename = "relayMode")]
    pub relay_mode: String,
    /// The account's status.
    pub account: AccountStatus,
}

/// EarlyAccessStatus (pen/internal/login/client.go:717-734), the answer of account.early_access.redeem; the Option
/// counts are Go pointers.
///
/// Go's struct also has Entitlement (client.go:733), the relay entitlement JWT the login service mints. It is a bearer
/// credential: the daemon installs it and clears it before replying ("Never return raw secret JWT bytes back over the
/// control reply.", pen/internal/daemon/account.go:1497-1498), so omitempty drops it from every control reply. This
/// reply type has no such member, so it can never carry the credential.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct EarlyAccessStatus {
    /// Redeemed.
    #[serde(skip_serializing_if = "is_false")]
    pub redeemed: bool,
    /// Account id.
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    /// Status.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    /// Relay allowed.
    #[serde(rename = "relayAllowed")]
    pub relay_allowed: bool,
    /// Tier.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tier: String,
    /// Monthly cap in GiB.
    #[serde(rename = "capGibPerMonth", skip_serializing_if = "Option::is_none")]
    pub cap_gib_per_month: Option<i64>,
    /// Cap in bytes.
    #[serde(rename = "capBytes", skip_serializing_if = "is_zero_u64")]
    pub cap_bytes: u64,
    /// Unmetered.
    #[serde(skip_serializing_if = "is_false")]
    pub unmetered: bool,
    /// Host limit.
    #[serde(rename = "maxHosts", skip_serializing_if = "Option::is_none")]
    pub max_hosts: Option<i64>,
    /// Phone limit.
    #[serde(rename = "maxPhones", skip_serializing_if = "Option::is_none")]
    pub max_phones: Option<i64>,
    /// Proxy allowed.
    #[serde(rename = "allowProxy", skip_serializing_if = "is_false")]
    pub allow_proxy: bool,
    /// Rate limit, MiB/s (Go int).
    #[serde(rename = "maxRateMibS", skip_serializing_if = "is_zero_i64")]
    pub max_rate_mib_s: i64,
    /// Active hosts.
    #[serde(rename = "activeHosts", skip_serializing_if = "Option::is_none")]
    pub active_hosts: Option<i64>,
    /// Active phones.
    #[serde(rename = "activePhones", skip_serializing_if = "Option::is_none")]
    pub active_phones: Option<i64>,
    /// Redemption time, Unix ms.
    #[serde(rename = "redeemedAt", skip_serializing_if = "is_zero_i64")]
    pub redeemed_at: i64,
}

/// DeleteAccountStep (account.go:1925-1929).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeleteAccountStep {
    /// Step name.
    pub step: String,
    /// ok, skipped or failed.
    pub status: String,
    /// Detail.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// DeleteAccountResult (account.go:1932-1941), the answer of account.delete, errors included.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeleteAccountResult {
    /// Account id.
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    /// Completed.
    pub completed: bool,
    /// Deleted.
    pub deleted: bool,
    /// Needs a phone's approval.
    #[serde(rename = "needsApproval", skip_serializing_if = "is_false")]
    pub needs_approval: bool,
    /// Status.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    /// Message.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// Error.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// Steps.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<DeleteAccountStep>,
}

/// AccountQRInspectResult (pen/internal/daemon/account_qr.go:23-37), the answer of account.qr.inspect.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountQrInspectResult {
    /// Request id.
    #[serde(rename = "requestId")]
    pub request_id: String,
    /// Account id.
    #[serde(rename = "accountId")]
    pub account_id: String,
    /// Device name.
    #[serde(rename = "deviceName")]
    pub device_name: String,
    /// Device OS.
    #[serde(rename = "deviceOs", skip_serializing_if = "String::is_empty")]
    pub device_os: String,
    /// IP region.
    #[serde(rename = "ipRegion", skip_serializing_if = "String::is_empty")]
    pub ip_region: String,
    /// Email.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    /// Host fingerprint.
    #[serde(rename = "hostFingerprint")]
    pub host_fingerprint: String,
    /// New device key hash.
    #[serde(rename = "newDevicePubKeyHash")]
    pub new_device_pub_key_hash: String,
    /// New device signing key.
    #[serde(rename = "newDeviceSignPub")]
    pub new_device_sign_pub: String,
    /// New device Noise key.
    #[serde(rename = "newDeviceNoisePub")]
    pub new_device_noise_pub: String,
    /// Mesh id.
    #[serde(rename = "meshId")]
    pub mesh_id: String,
    /// Approver node id.
    #[serde(rename = "approverNodeId")]
    pub approver_node_id: String,
    /// QR expiry, Unix ms.
    #[serde(rename = "qrExpiresAt")]
    pub qr_expires_at: i64,
}

/// TempWebSession (pen/internal/daemon/temp_web.go:34-48).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct TempWebSession {
    /// Session id.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Grant id.
    #[serde(rename = "grantId")]
    pub grant_id: String,
    /// Account id.
    #[serde(rename = "accountId")]
    pub account_id: String,
    /// Mesh id.
    #[serde(rename = "meshId")]
    pub mesh_id: String,
    /// Browser origin.
    pub origin: String,
    /// The browser's Noise key.
    #[serde(rename = "webNoisePub")]
    pub web_noise_pub: String,
    /// The approving phone.
    #[serde(rename = "approverPhoneId")]
    pub approver_phone_id: String,
    /// Browser label.
    #[serde(rename = "browserLabel", skip_serializing_if = "String::is_empty")]
    pub browser_label: String,
    /// IP region.
    #[serde(rename = "ipRegion", skip_serializing_if = "String::is_empty")]
    pub ip_region: String,
    /// Issue time, Unix ms.
    #[serde(rename = "issuedAtMs")]
    pub issued_at_ms: u64,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAtMs")]
    pub expires_at_ms: u64,
    /// Idle timeout, ms.
    #[serde(rename = "idleTimeoutMs")]
    pub idle_timeout_ms: u64,
    /// Last activity, Unix ms.
    #[serde(rename = "lastActiveAtMs")]
    pub last_active_at_ms: u64,
}

/// TempWebListResult (temp_web.go:51-53), the answer of temp_web.list; Go makes the list, so it is never null.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct TempWebListResult {
    /// Live sessions, newest first.
    pub sessions: Vec<TempWebSession>,
}

/// TempWebRevokeResult (temp_web.go:56-60), the answer of temp_web.revoke.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct TempWebRevokeResult {
    /// Ok.
    pub ok: bool,
    /// Sessions revoked (Go int).
    pub revoked: i64,
    /// Tunnels closed (Go int).
    pub closed: i64,
}

/// AccountRoomKeyResult (pen/internal/daemon/account_room_key.go:58-64), the answer of account.room.key.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountRoomKeyResult {
    /// Account id.
    #[serde(rename = "accountId")]
    pub account_id: String,
    /// Mesh id.
    #[serde(rename = "meshId")]
    pub mesh_id: String,
    /// Key epoch.
    pub epoch: u64,
    /// The room key (a secret).
    #[serde(rename = "roomKey")]
    pub room_key: Secret,
    /// Relay URL.
    #[serde(rename = "relayUrl", skip_serializing_if = "String::is_empty")]
    pub relay_url: String,
}

/// AccountRoomRotateResult (account_room_key.go:68-71), the answer of account.room.rotate.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountRoomRotateResult {
    /// Rotated.
    pub rotated: bool,
    /// The new epoch.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub epoch: u64,
}

/// DashboardReply (pen/internal/daemon/dashboard.go:66-71), the answer of dashboard.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DashboardReply {
    /// The URL; its fragment carries the one-time token.
    pub url: Secret,
    /// The dashboard file.
    pub file: String,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// {"stopped":...}, the answer of dashboard-stop (control.go:523).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct StoppedReply {
    /// A dashboard was running.
    pub stopped: bool,
}

/// DirectSetResult (pen/internal/daemon/direct.go:674-681), the answer of direct.set.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DirectSetResult {
    /// The direct listener.
    pub direct: String,
    /// Why it failed.
    #[serde(rename = "directError", skip_serializing_if = "String::is_empty")]
    pub direct_error: String,
    /// directError's code.
    #[serde(rename = "directErrorCode", skip_serializing_if = "String::is_empty")]
    pub direct_error_code: String,
    /// The mode in force.
    #[serde(rename = "directMode", skip_serializing_if = "String::is_empty")]
    pub direct_mode: String,
}

/// RevocationEvent (pen/internal/daemon/revocation.go:54-63) as the daemon normalizes it (times in UTC).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct RevocationEvent {
    /// Epoch.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub epoch: String,
    /// Event id.
    #[serde(rename = "eventId", skip_serializing_if = "is_zero_u64")]
    pub event_id: u64,
    /// Token id.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub jti: String,
    /// Subject.
    #[serde(rename = "sub", skip_serializing_if = "String::is_empty")]
    pub subject: String,
    /// Node id.
    #[serde(rename = "nodeId", skip_serializing_if = "String::is_empty")]
    pub node_id: String,
    /// Reason.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// Revocation time (never omitted: Go's omitempty does not apply to a struct).
    #[serde(rename = "revokedAt")]
    pub revoked_at: GoTime,
    /// Expiry (the zero time when none).
    #[serde(rename = "expiresAt")]
    pub expires_at: GoTime,
}

/// {"event":...,"kicked":n,"ok":true}, the answer of revoke_jwt (control.go:571-585).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RevokeJwtReply {
    /// The normalized event.
    pub event: RevocationEvent,
    /// Sessions closed (Go int).
    pub kicked: i64,
}

impl Serialize for RevokeJwtReply {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct L<'a> {
            event: &'a RevocationEvent,
            kicked: i64,
            ok: bool,
        }
        L {
            event: &self.event,
            kicked: self.kicked,
            ok: true,
        }
        .serialize(serializer)
    }
}

/// RevocationStats (revocation.go:66-73), the answer of revocation_status.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct RevocationStats {
    /// Entries (Go int).
    pub entries: i64,
    /// Capacity (Go int).
    #[serde(rename = "maxEntries")]
    pub max_entries: i64,
    /// Recorded since start.
    #[serde(rename = "totalRecorded")]
    pub total_recorded: u64,
    /// Evicted since start.
    #[serde(rename = "totalEvicted")]
    pub total_evicted: u64,
    /// Refused while full.
    #[serde(rename = "totalRejectedFull", skip_serializing_if = "is_zero_u64")]
    pub total_rejected_full: u64,
    /// Sessions closed since start.
    #[serde(rename = "totalKicked")]
    pub total_kicked: u64,
}
