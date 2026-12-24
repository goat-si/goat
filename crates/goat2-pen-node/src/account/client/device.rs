//! The device flow and the direct sign-ins: `Start`, `StartWithProvider`, `StartGitHub`, `startDeviceFlow`,
//! `SignInApple`, `LinkIdentity`, `Poll`, `verifyToken`, `Wait` and `pollOnce` (`pen/internal/login/client.go:280-533`).
//!
//! Owner: lane P2-G (account), part `local`.

use std::time::Duration;

use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::identity::{PenIdentity, valid_node_name};
use goat2_pen_proto::login::{
    Assertion, PROVIDER_APPLE, PROVIDER_GITHUB, PROVIDER_GOOGLE, apple_signin_message,
    link_identity_message, poll_message, start_message, valid_provider,
};
use serde_json::Value as Json;
use tokio::time::Instant;

use super::godec::unmarshal;
use super::types::{LinkAnswer, Start, Token};
use super::{
    Account, Client, ClientError, Ctx, INTENT_FLEET_RESET, INTENT_LOGIN, POLL_ANSWER_TIMEOUT,
    Sentinel, parse_conflict_error, proof, valid_intent,
};
use super::{
    errors::{HTTPError, service_error},
    http::Answer,
};

/// A JSON object written in Go's map order (sorted keys), whatever serde_json's map type is.
pub(crate) fn obj(mut pairs: Vec<(&str, Json)>) -> Json {
    pairs.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut m = serde_json::Map::new();
    for (k, v) in pairs {
        m.insert(k.to_owned(), v);
    }
    Json::Object(m)
}

pub(crate) fn s(v: &str) -> Json {
    Json::String(v.to_owned())
}

/// `&HTTPError{Status: code, Body: string(body)}`.
pub(crate) fn http_error(a: &Answer) -> ClientError {
    ClientError::Http(HTTPError {
        status: a.status,
        body: String::from_utf8_lossy(&a.body).into_owned(),
    })
}

/// `fmt.Errorf("...: %v", err)` with Go's `<nil>` for no error.
pub(crate) fn malformed(what: &str, err: Result<(), String>) -> ClientError {
    let e = err.err().unwrap_or_else(|| "<nil>".to_owned());
    ClientError::other(format!("{what}: {e}"))
}

pub(crate) fn assertion_json(a: &Assertion) -> Result<Json, ClientError> {
    serde_json::to_value(a).map_err(|e| ClientError::other(e.to_string()))
}

const IDENTITY_REQUIRED: &str = "login: identity is required";

impl Client {
    /// `Start`: begins a Google device flow for `id` under `name`.
    pub async fn start(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        name: &str,
    ) -> Result<Start, ClientError> {
        self.start_device_flow(ctx, id, name, "", INTENT_LOGIN)
            .await
    }

    /// `StartWithProvider`: begins a device flow for `provider` ("google" or "github"; "" is Google). Apple Sign-In has
    /// no device flow ([`Client::sign_in_apple`]).
    pub async fn start_with_provider(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        name: &str,
        provider: &str,
    ) -> Result<Start, ClientError> {
        self.start_with_intent(ctx, id, name, provider, INTENT_LOGIN)
            .await
    }

    /// `StartWithIntent`: [`Client::start_with_provider`] for a sign-in with `intent`. The service is told only of
    /// [`INTENT_FLEET_RESET`]: one that does not know the member may refuse a request that carries it.
    pub async fn start_with_intent(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        name: &str,
        provider: &str,
        intent: &str,
    ) -> Result<Start, ClientError> {
        if !valid_intent(intent) {
            return Err(ClientError::other(format!(
                "login: unknown sign-in intent {}",
                go_quote(intent.as_bytes())
            )));
        }
        let provider = if provider.is_empty() {
            PROVIDER_GOOGLE
        } else {
            provider
        };
        if provider == PROVIDER_APPLE {
            return Err(ClientError::other(
                "login: apple sign-in uses SignInApple, not device flow",
            ));
        }
        if !valid_provider(provider) {
            return Err(ClientError::other(format!(
                "login: unsupported provider {}",
                go_quote(provider.as_bytes())
            )));
        }
        self.start_device_flow(ctx, id, name, provider, intent)
            .await
    }

    /// `StartGitHub`.
    pub async fn start_github(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        name: &str,
    ) -> Result<Start, ClientError> {
        self.start_with_provider(ctx, id, name, PROVIDER_GITHUB)
            .await
    }

    async fn start_device_flow(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        name: &str,
        provider: &str,
        intent: &str,
    ) -> Result<Start, ClientError> {
        let id = id.ok_or_else(|| ClientError::other(IDENTITY_REQUIRED))?;
        let p = proof(id, &start_message(id.sign_pub(), id.noise_pub(), name))?;
        let mut body = vec![
            ("signPub", s(&id.sign_pub_b64())),
            ("noisePub", s(&id.noise_pub_b64())),
            ("name", s(name)),
            ("proof", s(&p)),
        ];
        if !provider.is_empty() {
            body.push(("provider", s(provider)));
        }
        if intent == INTENT_FLEET_RESET {
            body.push(("intent", s(intent)));
        }
        let a = self.post(ctx, "/v1/device/start", obj(body)).await?;
        match a.status {
            409 => {
                return Err(ClientError::from(parse_conflict_error(
                    &a.body,
                    Some(Sentinel::AccountDeleting),
                )));
            }
            // A throttled start reaches the person as the readable rate-limit error (#5588).
            429 => return Err(Sentinel::RateLimited.into()),
            200 => {}
            _ => return Err(http_error(&a)),
        }
        let (mut st, r) = unmarshal::<Start>(&a.body);
        if r.is_err() || st.device_code.is_empty() || st.user_code.is_empty() {
            return Err(ClientError::other("login: malformed device/start answer"));
        }
        if st.provider.is_empty() && !provider.is_empty() {
            provider.clone_into(&mut st.provider);
        }
        if st.interval < 1 {
            st.interval = 2;
        }
        Ok(st)
    }

    /// `SignInApple`: POST /v1/apple/signin with the node's proof; the answer's assertion is checked against its login
    /// key, `id`'s keys, the issuer and the account.
    pub async fn sign_in_apple(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        name: &str,
        identity_token: &str,
        authorization_code: &str,
        nonce: &str,
    ) -> Result<Token, ClientError> {
        let id = id.ok_or_else(|| ClientError::other(IDENTITY_REQUIRED))?;
        if !valid_node_name(name) {
            return Err(ClientError::other(format!(
                "login: invalid node name {}",
                go_quote(name.as_bytes())
            )));
        }
        if identity_token.trim().is_empty() {
            return Err(ClientError::other("login: apple identityToken is required"));
        }
        let msg = apple_signin_message(id.sign_pub(), id.noise_pub(), name, identity_token, nonce);
        let p = proof(id, &msg)?;
        let mut body = vec![
            ("signPub", s(&id.sign_pub_b64())),
            ("noisePub", s(&id.noise_pub_b64())),
            ("name", s(name)),
            ("identityToken", s(identity_token)),
            ("proof", s(&p)),
        ];
        if !authorization_code.is_empty() {
            body.push(("authorizationCode", s(authorization_code)));
        }
        if !nonce.is_empty() {
            body.push(("nonce", s(nonce)));
        }
        let a = self.post(ctx, "/v1/apple/signin", obj(body)).await?;
        match a.status {
            200 => {
                let (t, r) = unmarshal::<Token>(&a.body);
                if r.is_err() || t.assertion.is_none() {
                    return Err(malformed("login: malformed apple/signin answer", r));
                }
                self.verify_token(id, &t)?;
                Ok(t)
            }
            403 => Err(Sentinel::Denied.into()),
            409 => Err(ClientError::from(parse_conflict_error(
                &a.body,
                Some(Sentinel::IdentityAlreadyLinked),
            ))),
            _ => Err(http_error(&a)),
        }
    }

    /// `LinkIdentity`: links another identity provider to the account `a` asserts.
    #[allow(clippy::too_many_arguments)] // reason: Go's signature, one argument per request member
    pub async fn link_identity(
        &self,
        ctx: &Ctx,
        id: Option<&PenIdentity>,
        a: Option<&Assertion>,
        provider: &str,
        identity_token: &str,
        authorization_code: &str,
        nonce: &str,
    ) -> Result<Account, ClientError> {
        let (Some(id), Some(a)) = (id, a) else {
            return Err(ClientError::other(
                "login: identity and assertion are required",
            ));
        };
        if !valid_provider(provider) {
            return Err(ClientError::other(format!(
                "login: unsupported provider {}",
                go_quote(provider.as_bytes())
            )));
        }
        if identity_token.trim().is_empty() {
            return Err(ClientError::other("login: identityToken is required"));
        }
        let p = proof(
            id,
            &link_identity_message(&a.body, provider, identity_token),
        )?;
        let mut body = vec![
            ("assertion", assertion_json(a)?),
            ("provider", s(provider)),
            ("identityToken", s(identity_token)),
            ("proof", s(&p)),
        ];
        if !authorization_code.is_empty() {
            body.push(("authorizationCode", s(authorization_code)));
        }
        if !nonce.is_empty() {
            body.push(("nonce", s(nonce)));
        }
        let ans = self
            .post(ctx, "/v1/account/identities/link", obj(body))
            .await?;
        match ans.status {
            200 => {
                let (out, r) = unmarshal::<LinkAnswer>(&ans.body);
                if let Err(e) = r {
                    return Err(ClientError::other(format!(
                        "login: malformed link answer: {e}"
                    )));
                }
                Ok(out.account)
            }
            409 => Err(ClientError::from(parse_conflict_error(
                &ans.body,
                Some(Sentinel::IdentityAlreadyLinked),
            ))),
            _ => Err(http_error(&ans)),
        }
    }

    /// `Poll`: asks once. `(Some(token), false)`, pending `(None, false)`, or slow down `(None, true)` (a 429).
    pub async fn poll(
        &self,
        ctx: &Ctx,
        id: &PenIdentity,
        device_code: &str,
    ) -> Result<(Option<Token>, bool), ClientError> {
        let p = proof(id, &poll_message(device_code))?;
        let body = obj(vec![("deviceCode", s(device_code)), ("proof", s(&p))]);
        let a = self.post(ctx, "/v1/device/token", body).await?;
        match a.status {
            200 => {
                let (t, r) = unmarshal::<Token>(&a.body);
                if r.is_err() || t.assertion.is_none() {
                    return Err(malformed("login: malformed token answer", r));
                }
                Ok((Some(t), false))
            }
            428 => Ok((None, false)),
            429 => Ok((None, true)),
            410 if service_error(&a.body) == "fleet_reset_superseded" => {
                Err(Sentinel::FleetResetSuperseded.into())
            }
            410 => Err(Sentinel::Expired.into()),
            403 => Err(Sentinel::Denied.into()),
            409 => Err(ClientError::from(parse_conflict_error(
                &a.body,
                Some(Sentinel::EmailConflict),
            ))),
            _ => Err(http_error(&a)),
        }
    }

    /// `verifyToken`: the assertion verifies under the answer's login key and names `id`'s keys, this service and the
    /// answer's account.
    pub fn verify_token(&self, id: &PenIdentity, tok: &Token) -> Result<(), ClientError> {
        let Some(a) = tok.assertion.as_ref() else {
            return Err(ClientError::other(
                "login: the service's assertion does not verify: no assertion",
            ));
        };
        a.verify(&tok.login_key.login_key()).map_err(|e| {
            ClientError::other(format!(
                "login: the service's assertion does not verify: {e}"
            ))
        })?;
        let claims = &a.claims;
        let asserted = if claims.account_id.is_empty() {
            &claims.sub
        } else {
            &claims.account_id
        };
        let canonical = tok.account.canonical_account_id();
        let acct_matches =
            claims.sub == tok.account.sub || (!canonical.is_empty() && asserted == canonical);
        if !a.for_keys(id.sign_pub(), id.noise_pub()) || claims.iss != self.url || !acct_matches {
            return Err(ClientError::other(
                "login: the service's assertion is not for this node, service or account",
            ));
        }
        Ok(())
    }

    async fn after(&self, d: Duration) {
        match &self.after {
            Some(f) => f(d).await,
            None => tokio::time::sleep(d).await,
        }
    }

    /// `Wait`: polls at the start's interval (5 s more after each slow_down, RFC 8628) until the person finishes the
    /// sign-in, and checks the token ([`Client::verify_token`]). `ctx` bounds the waiting, never a poll already sent
    /// ([`Client::poll_once`]).
    pub async fn wait(
        &self,
        ctx: &Ctx,
        id: &PenIdentity,
        st: &Start,
    ) -> Result<Token, ClientError> {
        let mut interval = Duration::from_secs(u64::try_from(st.interval).unwrap_or(0));
        loop {
            tokio::select! {
                e = ctx.done() => return Err(ClientError::Ctx(e)),
                () = self.after(interval) => {}
            }
            if let Some(e) = ctx.err() {
                // the wait ended as the timer fired: send no poll that could redeem the code unread
                return Err(ClientError::Ctx(e));
            }
            let (tok, slow) = self.poll_once(ctx, id, &st.device_code).await?;
            if slow {
                interval += Duration::from_secs(5);
                continue;
            }
            let Some(tok) = tok else {
                continue;
            };
            self.verify_token(id, &tok)?;
            return Ok(tok);
        }
    }

    /// `pollOnce`: [`Client::poll`] whose answer is read even when `ctx`'s deadline passes meanwhile (the service
    /// redeems the code when the poll reaches it, so dropping that answer loses the sign-in, #4131). Only a cancel of
    /// `ctx` aborts it; [`POLL_ANSWER_TIMEOUT`] bounds it otherwise.
    pub async fn poll_once(
        &self,
        ctx: &Ctx,
        id: &PenIdentity,
        device_code: &str,
    ) -> Result<(Option<Token>, bool), ClientError> {
        let pctx = ctx.cancels_only(Instant::now() + POLL_ANSWER_TIMEOUT);
        self.poll(&pctx, id, device_code).await
    }
}
