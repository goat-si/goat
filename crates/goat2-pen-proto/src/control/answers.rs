//! Control replies and watch lines outside [super::reply] (pen/internal/daemon/control.go:345-590).
//! [super::goencode::encoder_line] relies on Go field order, `omitempty` and sorted map keys.
//! `Option<Vec<T>>` models nullable slices (`None` writes `null`). `Vec<T>` models non-nil slices.
//! Generic member and card types must match Go's mesh encoding. `Debug` redacts credentials.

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

/// UTC `time.RFC3339Nano`, defaulting to Go's zero time (`0001-01-01T00:00:00Z`).
/// Outside years `0..=9999`, encoding fails and `json.Encoder` writes nothing.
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
    #[serde(rename = "nodeId")]
    pub node_id: String,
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

/// `approve`, `account.approve` and `account.qr.approve` (pen/internal/daemon/account.go:207-210).
/// `M` must serialize as `mesh.Member`.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ApproveResult<M> {
    /// The admitted member.
    pub member: M,
    /// One per member pushed to.
    pub results: Option<Vec<PushResult>>,
}

/// Join request for `pending` and `deny` (pen/internal/daemon/pending.go:41-70).
/// `C` must serialize as `mesh.Card`. A nil card encodes as `null`.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Pending<C> {
    /// First 8 characters of the fingerprint.
    pub id: String,
    pub fingerprint: String,
    pub name: String,
    #[serde(rename = "nodeId")]
    pub node_id: String,
    /// Signing key.
    #[serde(rename = "signPub")]
    pub sign_pub: String,
    pub email: String,
    /// Account subject.
    pub sub: String,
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
    #[serde(rename = "qrUsed", skip_serializing_if = "is_false")]
    pub qr_used: bool,
    /// QR verify code (a credential).
    #[serde(rename = "verifyCode", skip_serializing_if = "Secret::is_empty")]
    pub verify_code: Secret,
    #[serde(rename = "deviceOs", skip_serializing_if = "String::is_empty")]
    pub device_os: String,
    /// Remote address seen.
    #[serde(
        rename = "observedRemoteAddr",
        skip_serializing_if = "String::is_empty"
    )]
    pub observed_remote_addr: String,
    #[serde(rename = "hostFingerprint", skip_serializing_if = "String::is_empty")]
    pub host_fingerprint: String,
    #[serde(rename = "meshId", skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    #[serde(rename = "approverNodeId", skip_serializing_if = "String::is_empty")]
    pub approver_node_id: String,
    /// Account generation.
    #[serde(rename = "acctGen", skip_serializing_if = "is_zero_u64")]
    pub acct_gen: u64,
}

/// {"pending":[...]}, the answer of op pending (control.go:473-474); a nil list encodes as null.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct PendingReply<C> {
    pub pending: Option<Vec<Pending<C>>>,
}

/// PendingView (pending.go:78-86), the sanitized pending request.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct PendingView {
    /// First 8 characters of the fingerprint.
    pub id: String,
    pub fingerprint: String,
    pub name: String,
    #[serde(rename = "nodeId")]
    pub node_id: String,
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
    #[serde(rename = "deviceName")]
    pub device_name: String,
    pub platform: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    /// Pairing code (a credential).
    pub code: Secret,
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
    pub requests: Vec<T>,
}

/// {"denied":...}, the answer of deny (Pending) and account.deny (PendingView) (control.go:483-497).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeniedReply<T> {
    pub denied: T,
}

/// `account.denied` lists active denials in [`DeniedReply`] without keys (pen/internal/daemon/pending.go).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeniedView {
    /// The id its fingerprint gives.
    pub id: String,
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
    pub state: String,
    #[serde(rename = "meshId", skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    /// Account generation.
    #[serde(rename = "acctGen")]
    pub acct_gen: u64,
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    #[serde(rename = "deviceName", skip_serializing_if = "String::is_empty")]
    pub device_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub platform: String,
    /// The phone's Noise key.
    #[serde(rename = "noisePub", skip_serializing_if = "String::is_empty")]
    pub noise_pub: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
}

/// `account.join.qr.refresh` returns this status or `null` (pen/internal/daemon/account_join.go:30-51).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountMeshJoinStatus {
    pub state: String,
    #[serde(rename = "meshId", skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    #[serde(rename = "targetMeshId", skip_serializing_if = "String::is_empty")]
    pub target_mesh_id: String,
    #[serde(rename = "requestId", skip_serializing_if = "String::is_empty")]
    pub request_id: String,
    /// Who queued it.
    #[serde(rename = "queuedBy", skip_serializing_if = "String::is_empty")]
    pub queued_by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAt", skip_serializing_if = "is_zero_i64")]
    pub expires_at: i64,
    /// Member count (Go int).
    #[serde(rename = "memberCount", skip_serializing_if = "is_zero_i64")]
    pub member_count: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub blocker: String,
    #[serde(rename = "canRetry", skip_serializing_if = "is_false")]
    pub can_retry: bool,
    #[serde(rename = "requiresSignIn", skip_serializing_if = "is_false")]
    pub requires_sign_in: bool,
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
    #[serde(rename = "qrRequestId", skip_serializing_if = "String::is_empty")]
    pub qr_request_id: String,
    /// QR challenge (redacted in Debug).
    #[serde(rename = "qrChallenge", skip_serializing_if = "Secret::is_empty")]
    pub qr_challenge: Secret,
    /// QR expiry, Unix ms.
    #[serde(rename = "qrExpiresAt", skip_serializing_if = "is_zero_i64")]
    pub qr_expires_at: i64,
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
    pub provider: String,
    /// The provider's subject.
    #[serde(rename = "providerSub")]
    pub provider_sub: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(rename = "displayName", skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(skip_serializing_if = "is_false")]
    pub verified: bool,
    /// Link time, Unix ms.
    #[serde(rename = "linkedAt", skip_serializing_if = "is_zero_i64")]
    pub linked_at: i64,
}

/// Optional counts omit nil but preserve zero (pen/internal/daemon/account.go:1192-1202).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountEarlyAccess {
    pub status: String,
    #[serde(rename = "relayAllowed")]
    pub relay_allowed: bool,
    pub tier: String,
    #[serde(rename = "hostsUsed", skip_serializing_if = "Option::is_none")]
    pub hosts_used: Option<i64>,
    #[serde(rename = "maxHosts", skip_serializing_if = "is_zero_i64")]
    pub max_hosts: i64,
    #[serde(rename = "phonesUsed", skip_serializing_if = "Option::is_none")]
    pub phones_used: Option<i64>,
    #[serde(rename = "maxPhones", skip_serializing_if = "is_zero_i64")]
    pub max_phones: i64,
    #[serde(rename = "allowProxy")]
    pub allow_proxy: bool,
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
    #[serde(rename = "signedIn")]
    pub signed_in: bool,
    #[serde(rename = "meshId", skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    /// Account generation.
    #[serde(rename = "acctGen")]
    pub acct_gen: u64,
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    /// Account subject.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sub: String,
    #[serde(rename = "loginUrl", skip_serializing_if = "String::is_empty")]
    pub login_url: String,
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
    pub uplink: String,
    #[serde(rename = "earlyAccess", skip_serializing_if = "Option::is_none")]
    pub early_access: Option<AccountEarlyAccess>,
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
    pub provider: String,
    #[serde(rename = "loginUrl")]
    pub login_url: String,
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
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// The account's status.
    pub account: AccountStatus,
    #[serde(rename = "earlyAccess", skip_serializing_if = "Option::is_none")]
    pub early_access: Option<AccountEarlyAccess>,
    #[serde(rename = "meshJoin", skip_serializing_if = "Option::is_none")]
    pub mesh_join: Option<AccountMeshJoinStatus>,
}

/// AccountLogoutResult (account.go:1781-1788), the answer of account.logout.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountLogoutResult {
    #[serde(rename = "signedOut")]
    pub signed_out: bool,
    /// The node was signed in before.
    #[serde(rename = "hadAccount", skip_serializing_if = "is_false")]
    pub had_account: bool,
    #[serde(rename = "meshBound")]
    pub mesh_bound: bool,
    #[serde(rename = "relayMode")]
    pub relay_mode: String,
    /// The account's status.
    pub account: AccountStatus,
}

/// `account.early_access.redeem` (pen/internal/login/client.go:717-734). Optional counts are Go pointers.
/// Omit `Entitlement` (client.go:733) entirely. The daemon installs and clears this bearer JWT
/// before replying (pen/internal/daemon/account.go:1497-1498).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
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
    #[serde(rename = "capBytes", skip_serializing_if = "is_zero_u64")]
    pub cap_bytes: u64,
    #[serde(skip_serializing_if = "is_false")]
    pub unmetered: bool,
    #[serde(rename = "maxHosts", skip_serializing_if = "Option::is_none")]
    pub max_hosts: Option<i64>,
    #[serde(rename = "maxPhones", skip_serializing_if = "Option::is_none")]
    pub max_phones: Option<i64>,
    #[serde(rename = "allowProxy", skip_serializing_if = "is_false")]
    pub allow_proxy: bool,
    /// Rate limit, MiB/s (Go int).
    #[serde(rename = "maxRateMibS", skip_serializing_if = "is_zero_i64")]
    pub max_rate_mib_s: i64,
    #[serde(rename = "activeHosts", skip_serializing_if = "Option::is_none")]
    pub active_hosts: Option<i64>,
    #[serde(rename = "activePhones", skip_serializing_if = "Option::is_none")]
    pub active_phones: Option<i64>,
    /// Redemption time, Unix ms.
    #[serde(rename = "redeemedAt", skip_serializing_if = "is_zero_i64")]
    pub redeemed_at: i64,
}

/// DeleteAccountStep (account.go:1925-1929).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeleteAccountStep {
    pub step: String,
    /// ok, skipped or failed.
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// DeleteAccountResult (account.go:1932-1941), the answer of account.delete, errors included.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeleteAccountResult {
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    pub completed: bool,
    pub deleted: bool,
    /// Needs a phone's approval.
    #[serde(rename = "needsApproval", skip_serializing_if = "is_false")]
    pub needs_approval: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<DeleteAccountStep>,
}

/// AccountQRInspectResult (pen/internal/daemon/account_qr.go:23-37), the answer of account.qr.inspect.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountQrInspectResult {
    #[serde(rename = "requestId")]
    pub request_id: String,
    #[serde(rename = "accountId")]
    pub account_id: String,
    #[serde(rename = "deviceName")]
    pub device_name: String,
    #[serde(rename = "deviceOs", skip_serializing_if = "String::is_empty")]
    pub device_os: String,
    #[serde(rename = "ipRegion", skip_serializing_if = "String::is_empty")]
    pub ip_region: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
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
    #[serde(rename = "meshId")]
    pub mesh_id: String,
    #[serde(rename = "approverNodeId")]
    pub approver_node_id: String,
    /// QR expiry, Unix ms.
    #[serde(rename = "qrExpiresAt")]
    pub qr_expires_at: i64,
}

/// TempWebSession (pen/internal/daemon/temp_web.go:34-48).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct TempWebSession {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "grantId")]
    pub grant_id: String,
    #[serde(rename = "accountId")]
    pub account_id: String,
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
    #[serde(rename = "browserLabel", skip_serializing_if = "String::is_empty")]
    pub browser_label: String,
    #[serde(rename = "ipRegion", skip_serializing_if = "String::is_empty")]
    pub ip_region: String,
    /// Issue time, Unix ms.
    #[serde(rename = "issuedAtMs")]
    pub issued_at_ms: u64,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAtMs")]
    pub expires_at_ms: u64,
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
    pub ok: bool,
    /// Sessions revoked (Go int).
    pub revoked: i64,
    /// Tunnels closed (Go int).
    pub closed: i64,
}

/// AccountRoomKeyResult (pen/internal/daemon/account_room_key.go:58-64), the answer of account.room.key.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountRoomKeyResult {
    #[serde(rename = "accountId")]
    pub account_id: String,
    #[serde(rename = "meshId")]
    pub mesh_id: String,
    /// Key epoch.
    pub epoch: u64,
    /// The room key (a secret).
    #[serde(rename = "roomKey")]
    pub room_key: Secret,
    #[serde(rename = "relayUrl", skip_serializing_if = "String::is_empty")]
    pub relay_url: String,
}

/// AccountRoomRotateResult (account_room_key.go:68-71), the answer of account.room.rotate.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AccountRoomRotateResult {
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
    #[serde(rename = "directError", skip_serializing_if = "String::is_empty")]
    pub direct_error: String,
    #[serde(rename = "directErrorCode", skip_serializing_if = "String::is_empty")]
    pub direct_error_code: String,
    /// The mode in force.
    #[serde(rename = "directMode", skip_serializing_if = "String::is_empty")]
    pub direct_mode: String,
}

/// RevocationEvent (pen/internal/daemon/revocation.go:54-63) as the daemon normalizes it (times in UTC).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct RevocationEvent {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub epoch: String,
    #[serde(rename = "eventId", skip_serializing_if = "is_zero_u64")]
    pub event_id: u64,
    /// Token id.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub jti: String,
    #[serde(rename = "sub", skip_serializing_if = "String::is_empty")]
    pub subject: String,
    #[serde(rename = "nodeId", skip_serializing_if = "String::is_empty")]
    pub node_id: String,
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
