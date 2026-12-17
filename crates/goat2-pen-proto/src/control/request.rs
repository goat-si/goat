//! The control Request (pen/internal/daemon/control.go:22-97) decoded with encoding/json's rules and encoded as
//! json.Marshal writes it, plus the Rust-only continue member of the switch contract.

use super::godecode::{GoDecode, GoSlice, decode_pointer, decode_struct, go_struct};
use super::gojson::{self, Error, Value};
use super::strict;
use serde::Serialize;
use std::collections::BTreeMap;

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}
fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}
fn is_empty_vec(v: &GoSlice<String>) -> bool {
    v.is_empty()
}
fn is_empty_map(m: &Option<BTreeMap<String, i64>>) -> bool {
    m.as_ref().is_none_or(BTreeMap::is_empty)
}

/// A login service key (pen/internal/mesh/record.go:203-215): decoded by strictjson.UnmarshalNested, which Go
/// calls for every value including null, so a null, a non-object, a duplicate or a case-variant member is an error
/// and a decode replaces the whole key.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct LoginKey {
    /// Key id.
    pub kid: String,
    /// Public key.
    #[serde(rename = "pub")]
    pub public: String,
}

#[derive(Default)]
struct PlainLoginKey(LoginKey);

impl super::godecode::GoStruct for PlainLoginKey {
    const FIELDS: &'static [&'static str] = &["kid", "pub"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error> {
        match index {
            0 => self.0.kid.go_decode(value),
            _ => self.0.public.go_decode(value),
        }
    }
}

impl GoDecode for LoginKey {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        let mut plain = PlainLoginKey::default();
        strict::unmarshal_nested(&mut plain, value)?;
        *self = plain.0;
        Ok(())
    }
}

go_struct! {
    /// A mesh's account binding (pen/internal/mesh/record.go:217-225).
    #[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
    pub struct Account {
        /// Login service URL.
        login_url: String => "loginUrl",
        /// The login service key the binding trusts.
        login_key: LoginKey => "loginKey",
        /// Account subject.
        sub: String => "sub",
        /// Account id.
        #[serde(skip_serializing_if = "String::is_empty")]
        account_id: String => "accountId",
        /// Login provider.
        #[serde(skip_serializing_if = "String::is_empty")]
        provider: String => "provider",
    }
}

impl GoDecode for Option<Account> {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        decode_pointer(self, value)
    }
}

go_struct! {
    /// Options of op account.delete (pen/internal/daemon/account.go:1915-1922).
    #[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
    pub struct DeleteAccountOptions {
        /// Account id.
        #[serde(skip_serializing_if = "String::is_empty")]
        account_id: String => "accountId",
        /// Login service URL.
        #[serde(skip_serializing_if = "String::is_empty")]
        login_url: String => "loginUrl",
        /// Disconnect from the relay too.
        #[serde(skip_serializing_if = "is_false")]
        disconnect_relay: bool => "disconnectRelay",
        /// Push device ids to drop.
        #[serde(skip_serializing_if = "is_empty_vec")]
        push_device_ids: GoSlice<String> => "pushDeviceIds",
        /// Confirmation.
        #[serde(skip_serializing_if = "is_false")]
        confirm: bool => "confirm",
        /// Confirmation phrase.
        #[serde(skip_serializing_if = "String::is_empty")]
        confirm_phrase: String => "confirmPhrase",
    }
}

impl GoDecode for Option<DeleteAccountOptions> {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        decode_pointer(self, value)
    }
}

go_struct! {
    /// One control request line (pen/internal/daemon/control.go:22-97). Field order and omitempty follow Go, so
    /// [super::goencode::marshal] writes what json.Marshal writes; continue is the Rust-only member of the switch
    /// contract and comes last.
    #[derive(Clone, Default, Eq, PartialEq, Serialize)]
    pub struct Request {
        /// The op.
        op: String => "op",
        #[serde(skip_serializing_if = "String::is_empty")]
        /// join.code's address.
        address: String => "address",
        /// join.code's rendezvous.
        #[serde(skip_serializing_if = "String::is_empty")]
        rendezvous: String => "rendezvous",
        /// join.code.relay's label.
        #[serde(skip_serializing_if = "String::is_empty")]
        label: String => "label",
        /// An id (join.code.answer, approve, phone.account.answer).
        #[serde(skip_serializing_if = "String::is_empty")]
        id: String => "id",
        /// Accept or decline.
        #[serde(skip_serializing_if = "is_false")]
        accept: bool => "accept",
        /// Invite lifetime in ms.
        #[serde(skip_serializing_if = "is_zero_i64")]
        ttl_ms: i64 => "ttlMs",
        /// Wait for the outcome.
        #[serde(skip_serializing_if = "is_false")]
        wait: bool => "wait",
        /// A subject (revoke, approve, deny, revoke_jwt).
        #[serde(skip_serializing_if = "String::is_empty")]
        subject: String => "subject",
        /// Revoke as compromised.
        #[serde(skip_serializing_if = "is_false")]
        compromised: bool => "compromised",
        /// A token (join, entitlement.set).
        #[serde(skip_serializing_if = "String::is_empty")]
        token: String => "token",
        /// A name.
        #[serde(skip_serializing_if = "String::is_empty")]
        name: String => "name",
        /// op owner's new owner name.
        #[serde(skip_serializing_if = "String::is_empty")]
        owner_name: String => "ownerName",
        /// login-bind's binding.
        #[serde(skip_serializing_if = "Option::is_none")]
        account: Option<Account> => "account",
        /// lock's state.
        #[serde(skip_serializing_if = "is_false")]
        on: bool => "on",
        /// direct.set's v1.12 switch.
        #[serde(skip_serializing_if = "is_false")]
        lan: bool => "lan",
        /// direct.set's mode.
        #[serde(skip_serializing_if = "String::is_empty")]
        mode: String => "mode",
        /// op relays' list.
        #[serde(skip_serializing_if = "is_empty_vec")]
        relays: GoSlice<String> => "relays",
        /// service.register's port (Go int, 64-bit).
        #[serde(skip_serializing_if = "is_zero_i64")]
        port: i64 => "port",
        /// service.register's key.
        #[serde(skip_serializing_if = "String::is_empty")]
        key: String => "key",
        /// Login provider.
        #[serde(skip_serializing_if = "String::is_empty")]
        provider: String => "provider",
        /// Login service URL.
        #[serde(skip_serializing_if = "String::is_empty")]
        login_url: String => "loginUrl",
        /// A code.
        #[serde(skip_serializing_if = "String::is_empty")]
        code: String => "code",
        /// Device code.
        #[serde(skip_serializing_if = "String::is_empty")]
        device_code: String => "deviceCode",
        /// User code.
        #[serde(skip_serializing_if = "String::is_empty")]
        user_code: String => "userCode",
        /// Verification URI.
        #[serde(skip_serializing_if = "String::is_empty")]
        verification_uri: String => "verificationUri",
        /// Poll interval (Go int).
        #[serde(skip_serializing_if = "is_zero_i64")]
        interval: i64 => "interval",
        /// Expiry in seconds (Go int).
        #[serde(skip_serializing_if = "is_zero_i64")]
        expires_in: i64 => "expiresIn",
        /// The host's phones check.
        #[serde(skip_serializing_if = "is_false")]
        has_host_phones: bool => "hasHostPhones",
        /// account.delete confirmation.
        #[serde(skip_serializing_if = "is_false")]
        confirm: bool => "confirm",
        /// account.delete confirmation phrase.
        #[serde(skip_serializing_if = "String::is_empty")]
        confirm_phrase: String => "confirmPhrase",
        /// account.delete options.
        #[serde(skip_serializing_if = "Option::is_none")]
        delete_account: Option<DeleteAccountOptions> => "deleteAccount",
        /// revoke_jwt's token id.
        #[serde(skip_serializing_if = "String::is_empty")]
        jti: String => "jti",
        /// A node id.
        #[serde(skip_serializing_if = "String::is_empty")]
        node_id: String => "nodeId",
        /// A reason.
        #[serde(skip_serializing_if = "String::is_empty")]
        reason: String => "reason",
        /// service.dial's member Noise key.
        #[serde(skip_serializing_if = "String::is_empty")]
        noise_pub: String => "noisePub",
        /// service.dial.primary's relay.
        #[serde(skip_serializing_if = "String::is_empty")]
        relay: String => "relay",
        /// account.room.key's phone key.
        #[serde(skip_serializing_if = "String::is_empty")]
        caller_noise_pub: String => "callerNoisePub",
        /// account.room.key's pairing time.
        #[serde(skip_serializing_if = "String::is_empty")]
        caller_paired_at: String => "callerPairedAt",
        /// account.room.rotate's removed phones (None is Go's nil map).
        #[serde(skip_serializing_if = "is_empty_map")]
        revoke_phones: Option<BTreeMap<String, i64>> => "revokePhones",
        /// QR approval request id.
        #[serde(skip_serializing_if = "String::is_empty")]
        request_id: String => "requestId",
        /// QR approval join challenge.
        #[serde(skip_serializing_if = "String::is_empty")]
        join_challenge: String => "joinChallenge",
        /// QR approval device key hash.
        #[serde(skip_serializing_if = "String::is_empty")]
        new_device_pub_key_hash: String => "newDevicePubKeyHash",
        /// QR approval verify code.
        #[serde(skip_serializing_if = "String::is_empty")]
        verify_code: String => "verifyCode",
        /// QR approval phone id.
        #[serde(skip_serializing_if = "String::is_empty")]
        approver_phone_id: String => "approverPhoneId",
        /// QR approval time.
        #[serde(skip_serializing_if = "is_zero_u64")]
        approved_at_ms: u64 => "approvedAtMs",
        /// QR approval signature.
        #[serde(skip_serializing_if = "String::is_empty")]
        signature: String => "signature",
        /// temp_web.revoke's session id.
        #[serde(skip_serializing_if = "String::is_empty")]
        session_id: String => "sessionId",
        /// temp_web.revoke's grant id.
        #[serde(skip_serializing_if = "String::is_empty")]
        grant_id: String => "grantId",
        /// temp_web.revoke all.
        #[serde(skip_serializing_if = "is_false")]
        all: bool => "all",
        /// "local" or "remote".
        #[serde(skip_serializing_if = "String::is_empty")]
        caller: String => "caller",
        /// Rust-only: after the status answer, read one more request on this connection (switch contract).
        #[serde(skip_serializing_if = "is_false")]
        continue_: bool => "continue",
    }
}

/// The members whose values are credentials: Debug prints them as "<redacted>".
pub const SECRET_MEMBERS: &[&str] = &[
    "token",
    "key",
    "code",
    "deviceCode",
    "userCode",
    "verifyCode",
    "joinChallenge",
    "signature",
];

/// Debug prints the members json.Marshal writes, with every credential ([SECRET_MEMBERS]) redacted.
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        super::debug_redacted(f, "Request", self, SECRET_MEMBERS)
    }
}

impl Request {
    /// json.Unmarshal(line, &req): Go's grammar, case-insensitive member names, the last duplicate wins, unknown
    /// members ignored, null leaves a value unchanged. A top-level null is the zero request.
    pub fn decode(line: &[u8]) -> Result<Self, Error> {
        let value = gojson::parse(line)?;
        let mut request = Self::default();
        decode_struct(&mut request, &value)?;
        Ok(request)
    }
}

/// What handleControl does with a request line before it dispatches (pen/internal/daemon/control.go:280-289).
#[derive(Debug)]
pub enum Line {
    /// A bound-invite op, served by [super::bound] before any Request decoding.
    Bound,
    /// A decoded request.
    Request(Box<Request>),
    /// Not a request: answered {"error":"bad request"}.
    BadRequest,
}

/// Classify one control line as Go does: bound op first, then json.Unmarshal into Request.
pub fn classify(line: &[u8]) -> Line {
    if super::is_bound_op(line) {
        return Line::Bound;
    }
    match Request::decode(line) {
        Ok(request) => Line::Request(Box::new(request)),
        Err(Error) => Line::BadRequest,
    }
}
