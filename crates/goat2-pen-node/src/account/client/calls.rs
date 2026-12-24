//! The registry and account calls: `Keys`, `Register`, `RegisterWithResult`, `RefreshEntitlement`, `DeleteAccount`,
//! `Forget`, `RedeemEarlyAccessCode`, `EarlyAccessStatus` (`pen/internal/login/client.go:535-878`) and `Vouch`
//! (`pen/internal/login/vouch.go:50-88`).
//!
//! Owner: lane P2-G (account), part `local`.

use std::time::SystemTime;

use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::login::{
    Assertion, delete_account_message, entitlement_refresh_message, fleet_reset_message,
    forget_message, redeem_early_access_message, register_message, vouch_message,
};
use serde_json::Value as Json;

use super::device::{assertion_json, http_error, malformed, obj, s};
use super::errors::{
    DeviceLimitError, FleetResetError, VouchError, parse_displaced, service_error,
};
use super::godec::{unmarshal, unmarshal_into};
use super::types::{GoneAnswer, KeysAnswer};
use super::{
    Client, ClientError, Ctx, DeleteAccountResponse, EarlyAccessStatus, EntitlementRefreshResult,
    FLEET_RESET_CONFIRM_PHRASE, FleetResetResult, Key, RegisterResult, Sentinel, VouchResult,
    can_send_bearer_to_http, normalize_code, parse_conflict_error, proof, redeem_code, unix_ms,
    valid_account_id, valid_early_access_code,
};

const IDENTITY_REQUIRED: &str = "login: identity is required";
const ACCOUNT_REQUIRED: &str = "login: accountId is required";
const BEARER_NEEDS_TLS: &str = "login: bearer auth requires https (or loopback http)";

fn ts_json(ts: u64) -> Json {
    Json::from(ts)
}

/// `len(bytes.TrimSpace(body)) > 0`.
fn has_body(body: &[u8]) -> bool {
    !String::from_utf8_lossy(body).trim().is_empty()
}

impl Client {
    /// `Keys`: the service's current login keys (`None` for Go's nil list).
    pub async fn keys(&self, ctx: &Ctx) -> Result<Option<Vec<Key>>, ClientError> {
        let a = self.send(ctx, "GET", "/v1/keys", None, Vec::new()).await?;
        if a.status != 200 {
            return Err(http_error(&a));
        }
        let (k, r) = unmarshal::<KeysAnswer>(&a.body);
        r.map_err(ClientError::Other)?;
        Ok(k.keys)
    }

    /// `Register`: lists `id`, the asserted node, under the assertion's account and `mesh_id`.
    pub async fn register(
        &self,
        ctx: &Ctx,
        id: &PenIdentity,
        a: &Assertion,
        mesh_id: &str,
    ) -> Result<(), ClientError> {
        self.register_with_result(ctx, id, a, mesh_id)
            .await
            .map(|_| ())
    }

    /// `RegisterWithResult`: as [`Client::register`], with the answer (and its fresh relay entitlement).
    pub async fn register_with_result(
        &self,
        ctx: &Ctx,
        id: &PenIdentity,
        a: &Assertion,
        mesh_id: &str,
    ) -> Result<RegisterResult, ClientError> {
        let p = proof(id, &register_message(&a.body, mesh_id))?;
        let body = obj(vec![
            ("assertion", assertion_json(a)?),
            ("meshId", s(mesh_id)),
            ("proof", s(&p)),
        ]);
        let ans = self.post(ctx, "/v1/mesh/register", body).await?;
        match ans.status {
            200 => {
                let mut res = RegisterResult {
                    ok: true,
                    ..RegisterResult::default()
                };
                if has_body(&ans.body) {
                    let _ = unmarshal_into(&ans.body, &mut res);
                    res.entitlement = res.entitlement.trim().into();
                }
                Ok(res)
            }
            409 => Err(ClientError::from(parse_conflict_error(
                &ans.body,
                Some(Sentinel::OtherMesh),
            ))),
            _ => Err(http_error(&ans)),
        }
    }

    /// `RefreshEntitlement`: a fresh relay entitlement JWT from POST /v1/entitlement/refresh, proven with the node's
    /// key and sent with no Bearer header (so expired, pre-register or soft-revoked nodes recover).
    pub async fn refresh_entitlement(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        account_id: &str,
        now: SystemTime,
    ) -> Result<EntitlementRefreshResult, ClientError> {
        let id = id.ok_or_else(|| ClientError::other(IDENTITY_REQUIRED))?;
        let account_id = account_id.trim();
        if account_id.is_empty() {
            return Err(ClientError::other(ACCOUNT_REQUIRED));
        }
        let ts = unix_ms(now);
        let p = proof(id, &entitlement_refresh_message(account_id, ts))?;
        let body = obj(vec![
            ("accountId", s(account_id)),
            ("by", s(&id.sign_pub_b64())),
            ("ts", ts_json(ts)),
            ("proof", s(&p)),
        ]);
        let a = self.post(ctx, "/v1/entitlement/refresh", body).await?;
        if a.status == 403
            && let Some(e) = parse_displaced(&a.body)
        {
            return Err(ClientError::Displaced(e));
        }
        if a.status != 200 {
            return Err(http_error(&a));
        }
        let (mut res, r) = unmarshal::<EntitlementRefreshResult>(&a.body);
        if let Err(e) = r {
            return Err(ClientError::other(format!(
                "login: malformed entitlement refresh answer: {e}"
            )));
        }
        res.entitlement = res.entitlement.trim().into();
        if res.entitlement.is_empty() {
            return Err(ClientError::other(
                "login: entitlement refresh returned empty token",
            ));
        }
        Ok(res)
    }

    /// `FleetReset`: makes `new_mesh_id` the account's fleet instead of `old_mesh_id` ("" for none) and `id` its first
    /// machine. The machines of the old fleet lose the account. The two meshes must differ. A [`ClientError::FleetReset`]
    /// or an HTTP error below 500 means nothing changed; any other error leaves open whether the service did it.
    // discipline-allow: suppression-reason Go's FleetReset takes these arguments one by one
    #[allow(clippy::too_many_arguments)]
    pub async fn fleet_reset(
        &self,
        ctx: &Ctx,
        id: &PenIdentity,
        a: &Assertion,
        old_mesh_id: &str,
        new_mesh_id: &str,
        name: &str,
        recovery_code: &str,
        now: SystemTime,
    ) -> Result<FleetResetResult, ClientError> {
        if a.claims.account_id.is_empty() {
            return Err(ClientError::other(
                "login: the sign-in names no account id, so its fleet cannot be reset",
            ));
        }
        let ts = unix_ms(now);
        let p = proof(
            id,
            &fleet_reset_message(&a.body, &a.claims.account_id, old_mesh_id, new_mesh_id, ts),
        )?;
        let mut body = vec![
            ("assertion", assertion_json(a)?),
            ("oldMeshId", s(old_mesh_id)),
            ("newMeshId", s(new_mesh_id)),
            ("name", s(name)),
            ("ts", ts_json(ts)),
            ("proof", s(&p)),
            ("confirmPhrase", s(FLEET_RESET_CONFIRM_PHRASE)),
        ];
        if !recovery_code.is_empty() {
            body.push(("recoveryCode", s(recovery_code)));
        }
        let ans = self.post(ctx, "/v1/account/fleet/reset", obj(body)).await?;
        if ans.status == 200 {
            let (mut res, r) = unmarshal::<FleetResetResult>(&ans.body);
            if r.is_err() || !res.ok || res.mesh_id != new_mesh_id || res.node_id != id.node_id() {
                return Err(ClientError::other("login: malformed fleet reset answer"));
            }
            res.entitlement = res.entitlement.trim().into();
            return Ok(res);
        }
        let code = service_error(&ans.body);
        if code == "assertion_used" {
            // An earlier request with this sign-in arrived: whether it did the reset is what the caller does not know.
            return Err(Sentinel::AssertionUsed.into());
        }
        Err(FleetResetError::of(&code).map_or_else(|| http_error(&ans), ClientError::FleetReset))
    }

    /// `DeleteAccount`: a signed DELETE /v1/account. Only 200 and 204 mean deleted; 404 is
    /// [`Sentinel::AccountNotFound`], never "deleted"; 409 is a conflict wrapping [`Sentinel::AccountDeleting`].
    pub async fn delete_account(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        account_id: &str,
        now: SystemTime,
    ) -> Result<DeleteAccountResponse, ClientError> {
        let id = id.ok_or_else(|| ClientError::other(IDENTITY_REQUIRED))?;
        if account_id.trim().is_empty() {
            return Err(ClientError::other(ACCOUNT_REQUIRED));
        }
        let ts = unix_ms(now);
        let p = proof(id, &delete_account_message(account_id, ts))?;
        let body = obj(vec![
            ("accountId", s(account_id)),
            ("by", s(&id.sign_pub_b64())),
            ("ts", ts_json(ts)),
            ("proof", s(&p)),
        ]);
        let a = self
            .send(ctx, "DELETE", "/v1/account", Some(body), Vec::new())
            .await?;
        match a.status {
            200 | 204 => {
                let mut res = DeleteAccountResponse {
                    deleted: true,
                    account_id: account_id.to_owned(),
                    already: false,
                };
                if a.status == 200 && has_body(&a.body) {
                    let _ = unmarshal_into(&a.body, &mut res);
                    res.deleted = true;
                    if res.account_id.is_empty() {
                        account_id.clone_into(&mut res.account_id);
                    }
                }
                Ok(res)
            }
            404 => Err(Sentinel::AccountNotFound.into()),
            409 => Err(ClientError::from(parse_conflict_error(
                &a.body,
                Some(Sentinel::AccountDeleting),
            ))),
            _ => Err(http_error(&a)),
        }
    }

    /// `Forget`: removes `node_id` from the registry, signed by `id` (that node or another under the account).
    pub async fn forget(
        &self,
        ctx: &Ctx,
        id: &PenIdentity,
        node_id: &str,
        now: SystemTime,
    ) -> Result<(), ClientError> {
        let ts = unix_ms(now);
        let p = proof(id, &forget_message(node_id, ts))?;
        let body = obj(vec![
            ("nodeId", s(node_id)),
            ("by", s(&id.sign_pub_b64())),
            ("ts", ts_json(ts)),
            ("proof", s(&p)),
        ]);
        let a = self.post(ctx, "/v1/mesh/forget", body).await?;
        if a.status != 200 {
            return Err(http_error(&a));
        }
        Ok(())
    }

    /// `RedeemEarlyAccessCode`: redeems a `GOAT-XXXX-XXXX` code, with `Authorization: Bearer` when `bearer` is set
    /// and/or the node's proof (`account_id` plus a signature over the normalized code). A Bearer refused with 401 is
    /// retried once with the proof alone when the proof is available.
    pub async fn redeem_early_access_code(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        account_id: &str,
        bearer: &str,
        code: &str,
        now: SystemTime,
    ) -> Result<EarlyAccessStatus, ClientError> {
        let normalized = normalize_code(code);
        if !valid_early_access_code(&normalized) {
            return Err(Sentinel::InvalidEarlyAccessCode.into());
        }
        let bearer = bearer.trim();
        let acct = account_id.trim();
        let pop = id.filter(|_| valid_account_id(acct));
        if bearer.is_empty() && pop.is_none() {
            return Err(ClientError::other(
                "login: bearer entitlement token or signed-in node identity is required",
            ));
        }
        if !bearer.is_empty() && !can_send_bearer_to_http(&self.url) {
            return Err(ClientError::other(BEARER_NEEDS_TLS));
        }
        let build = || -> Result<Json, ClientError> {
            let mut body = vec![("code", s(&normalized))];
            if let Some(id) = pop {
                let ts = unix_ms(now);
                let msg = redeem_early_access_message(acct, &redeem_code(&normalized), ts);
                body.push(("accountId", s(acct)));
                body.push(("by", s(&id.sign_pub_b64())));
                body.push(("ts", ts_json(ts)));
                body.push(("proof", s(&proof(id, &msg)?)));
            }
            Ok(obj(body))
        };
        let headers = if bearer.is_empty() {
            Vec::new()
        } else {
            vec![("Authorization", format!("Bearer {bearer}"))]
        };
        let path = "/v1/early-access/redeem";
        let mut a = self
            .send(ctx, "POST", path, Some(build()?), headers)
            .await?;
        if a.status == 401 && !bearer.is_empty() && pop.is_some() {
            a = self
                .send(ctx, "POST", path, Some(build()?), Vec::new())
                .await?;
        }
        match a.status {
            200 => {
                let (mut out, r) = unmarshal::<EarlyAccessStatus>(&a.body);
                if r.is_err() || (!out.redeemed && out.status.is_empty() && out.tier.is_empty()) {
                    return Err(malformed("login: malformed early-access answer", r));
                }
                out.normalize();
                Ok(out)
            }
            400 | 404 => Err(Sentinel::InvalidEarlyAccessCode.into()),
            401 => Err(Sentinel::SignInRequired.into()),
            429 => Err(Sentinel::RateLimited.into()),
            410 => {
                let (raw, _) = unmarshal::<GoneAnswer>(&a.body);
                let code = if raw.error.is_empty() {
                    raw.code
                } else {
                    raw.error
                };
                Err(match code.as_str() {
                    "code_revoked" => Sentinel::RevokedEarlyAccessCode,
                    "code_exhausted" => Sentinel::ExhaustedEarlyAccessCode,
                    _ => Sentinel::ExpiredEarlyAccessCode,
                }
                .into())
            }
            409 => Err(ClientError::from(parse_conflict_error(
                &a.body,
                Some(Sentinel::AlreadyRedeemedEarly),
            ))),
            _ => Err(http_error(&a)),
        }
    }

    /// `EarlyAccessStatus`: GET /v1/early-access/status with `Authorization: Bearer` (never in the URL; never over
    /// plain http to a non-loopback host).
    pub async fn early_access_status(
        &self,
        ctx: &Ctx,
        bearer: &str,
    ) -> Result<EarlyAccessStatus, ClientError> {
        let bearer = bearer.trim();
        if bearer.is_empty() {
            return Err(ClientError::other(
                "login: bearer entitlement token is required",
            ));
        }
        if !can_send_bearer_to_http(&self.url) {
            return Err(ClientError::other(BEARER_NEEDS_TLS));
        }
        let headers = vec![("Authorization", format!("Bearer {bearer}"))];
        let a = self
            .send(ctx, "GET", "/v1/early-access/status", None, headers)
            .await?;
        match a.status {
            200 => {
                let (mut out, r) = unmarshal::<EarlyAccessStatus>(&a.body);
                if r.is_err() || (out.status.is_empty() && out.tier.is_empty()) {
                    return Err(malformed("login: malformed early-access status", r));
                }
                out.normalize();
                Ok(out)
            }
            404 => Err(Sentinel::AccountNotFound.into()),
            _ => Err(http_error(&a)),
        }
    }

    /// `Vouch` (`vouch.go:50-88`): registers a mesh member with the voucher's signed proof.
    #[allow(clippy::too_many_arguments)] // reason: Go's signature, one argument per request member
    pub async fn vouch(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        account_id: &str,
        mesh_id: &str,
        member_sign_pub: &[u8],
        member_noise_pub: &[u8],
        name: &str,
        now: SystemTime,
    ) -> Result<VouchResult, ClientError> {
        let keys: Option<(&[u8; 32], &[u8; 32])> = member_sign_pub
            .try_into()
            .ok()
            .zip(member_noise_pub.try_into().ok());
        let (Some(id), Some((sign, noise))) = (id, keys) else {
            return Err(ClientError::other(
                "login: invalid vouch identity, account, mesh or member keys",
            ));
        };
        if account_id.trim().is_empty() || mesh_id.trim().is_empty() {
            return Err(ClientError::other(
                "login: invalid vouch identity, account, mesh or member keys",
            ));
        }
        let ts = unix_ms(now);
        let p = proof(id, &vouch_message(account_id, mesh_id, sign, noise, ts))?;
        let body = obj(vec![
            ("accountId", s(account_id)),
            ("meshId", s(mesh_id)),
            ("memberSignPub", s(&encode_b64url(sign))),
            ("memberNoisePub", s(&encode_b64url(noise))),
            ("name", s(name)),
            ("by", s(&id.sign_pub_b64())),
            ("ts", ts_json(ts)),
            ("proof", s(&p)),
        ]);
        let a = self.post(ctx, "/v1/mesh/vouch", body).await?;
        if a.status == 200 {
            let (result, r) = unmarshal::<VouchResult>(&a.body);
            if let Err(e) = r {
                return Err(ClientError::other(format!(
                    "login: malformed vouch answer: {e}"
                )));
            }
            if !result.ok || result.node_id.is_empty() {
                return Err(ClientError::other("login: invalid vouch answer"));
            }
            return Ok(result);
        }
        let (mut denied, r) = unmarshal::<VouchError>(&a.body);
        if r.is_ok() && !denied.code.is_empty() {
            if a.status == 409 && denied.code == "DEVICE_LIMIT_REACHED" {
                let (limit, r) = unmarshal::<DeviceLimitError>(&a.body);
                if let Err(e) = r {
                    return Err(ClientError::other(format!(
                        "login: malformed limit answer: {e}"
                    )));
                }
                return Err(ClientError::DeviceLimit(limit));
            }
            denied.status = a.status;
            return Err(ClientError::Vouch(denied));
        }
        Err(http_error(&a))
    }
}
