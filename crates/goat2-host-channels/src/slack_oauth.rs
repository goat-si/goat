//! Multi-workspace Slack OAuth v2 sealed token bundle, refresh helper, GOAT 1 bot-routing
//! parity (`slackBotRouting.ts`), and legacy `ClientFrame::SlackChannel` connection selector.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use goat2_contracts::{BotId, ItemId, ReplyAddress, SLACK_CONVERSATION_THREAD_PREFIX, ThreadId};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::bot_address::norm_key;
pub use crate::bot_address::{
    BotRouteCandidate, MAX_REACHABLE_BOTS_NOTICE, format_reachable_bots_notice,
};
use crate::secrets::store::{FileSecretStore, SecretStore, StoreError};
use crate::slack::auth::SlackAuthDenyReason;
use crate::slack::conversations::{SlackConversation, SlackConversationStore};
use crate::slack::{SlackChannelManager, SlackInboundEvent, SlackIngestOutcome, SlackManagerError};
use crate::slack_agent::{AgentState, ReplyLine, Target, unshown};
use crate::slack_bridge::{conversation_of, short_hash};
use crate::util::jstr;

pub const SLACK_OAUTH_KEY_NAME: &str = "slack-oauth-seal-key";
pub const SLACK_OAUTH_RECORD_PREFIX: &str = "slack-oauth-record-";
pub const DEFAULT_SLACK_CONNECTION_ID: &str = "slack-default";
pub const MAIN_BOT_ID: &str = "goat";

const SEAL_VERSION: u8 = 1;
const AAD_DOMAIN: &[u8] = b"goat2-slack-oauth-record-v1\0slack_oauth\0";

#[derive(Debug, Error)]
pub enum SlackOAuthError {
    #[error("secret store error: {0}")]
    Store(#[from] StoreError),
    #[error("missing refresh_token for Slack connection {0}")]
    MissingRefreshToken(String),
    #[error("Slack OAuth refresh HTTP failed: {0}")]
    Http(String),
    #[error("Slack OAuth refresh rejected: {0}")]
    SlackRejected(String),
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SlackOAuthTokenBundle {
    pub connection_id: String,
    pub bot_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_ms: Option<u64>,
    pub team_id: String,
    pub team_name: Option<String>,
    pub bot_user_id: Option<String>,
    pub scopes: Vec<String>,
}

impl std::fmt::Debug for SlackOAuthTokenBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SlackOAuthTokenBundle({}, {})",
            self.connection_id, self.team_id
        )
    }
}

fn corrupt() -> StoreError {
    StoreError::Read(std::io::Error::other("unreadable Slack OAuth record"))
}

pub fn slack_oauth_record_name(connection_id: &str) -> String {
    let hex: String = Sha256::digest(connection_id.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{SLACK_OAUTH_RECORD_PREFIX}{hex}")
}

/// AES-256-GCM sealed store for [`SlackOAuthTokenBundle`] (`0600` in [`FileSecretStore`]).
pub struct SlackOAuthTokenStore {
    secrets: Arc<dyn SecretStore>,
    key: OnceLock<LessSafeKey>,
    rng: SystemRandom,
}

impl SlackOAuthTokenStore {
    pub fn open(secrets_dir: impl AsRef<Path>) -> Result<Self, StoreError> {
        Ok(Self::with_secret_store(Arc::new(FileSecretStore::open(
            secrets_dir.as_ref(),
        )?)))
    }
    pub fn with_secret_store(secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            secrets,
            key: OnceLock::new(),
            rng: SystemRandom::new(),
        }
    }
    fn key(&self) -> Result<&LessSafeKey, StoreError> {
        if let Some(k) = self.key.get() {
            return Ok(k);
        }
        let bytes = self
            .secrets
            .get_or_create_random(SLACK_OAUTH_KEY_NAME, 32)?;
        if bytes.len() != 32 {
            return Err(corrupt());
        }
        let u = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| corrupt())?;
        Ok(self.key.get_or_init(|| LessSafeKey::new(u)))
    }
    pub fn save(&self, bundle: &SlackOAuthTokenBundle) -> Result<(), StoreError> {
        let (key, mut nonce) = (self.key()?, [0u8; NONCE_LEN]);
        self.rng.fill(&mut nonce).map_err(|_| corrupt())?;
        let mut body = serde_json::to_vec(bundle).map_err(|_| corrupt())?;
        let aad = Aad::from([AAD_DOMAIN, bundle.connection_id.as_bytes()].concat());
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), aad, &mut body)
            .map_err(|_| corrupt())?;
        let mut out = Vec::with_capacity(1 + NONCE_LEN + body.len());
        out.push(SEAL_VERSION);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&body);
        self.secrets
            .set(&slack_oauth_record_name(&bundle.connection_id), &out)
    }
    pub fn load(&self, id: &str) -> Result<Option<SlackOAuthTokenBundle>, StoreError> {
        let Some(sealed) = self.secrets.get(&slack_oauth_record_name(id))? else {
            return Ok(None);
        };
        if sealed.len() < 1 + NONCE_LEN || sealed[0] != SEAL_VERSION {
            return Err(corrupt());
        }
        let nonce = Nonce::assume_unique_for_key(
            sealed[1..1 + NONCE_LEN].try_into().map_err(|_| corrupt())?,
        );
        let mut body = sealed[1 + NONCE_LEN..].to_vec();
        let aad = Aad::from([AAD_DOMAIN, id.as_bytes()].concat());
        let plain = self
            .key()?
            .open_in_place(nonce, aad, &mut body)
            .map_err(|_| corrupt())?;
        let bundle: SlackOAuthTokenBundle = serde_json::from_slice(plain).map_err(|_| corrupt())?;
        (bundle.connection_id == id)
            .then_some(bundle)
            .ok_or_else(corrupt)
            .map(Some)
    }
    pub fn remove(&self, connection_id: &str) -> Result<bool, StoreError> {
        self.secrets
            .remove_present(&slack_oauth_record_name(connection_id))
    }
}

pub fn needs_token_refresh(bundle: &SlackOAuthTokenBundle, now_ms: u64, lead_ms: u64) -> bool {
    bundle
        .refresh_token
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty())
        && bundle
            .expires_at_ms
            .is_some_and(|exp| now_ms.saturating_add(lead_ms) >= exp)
}

fn sanitize_err(raw: &str, secrets: &[&str]) -> String {
    let r = goat2_secret_redaction::replacement();
    crate::slack::redact_slack_error(
        &goat2_secret_redaction::redact_exact_needles(raw, secrets, r),
        secrets,
    )
}

pub async fn refresh_slack_oauth_token(
    client: &reqwest::Client,
    endpoint_url: &str,
    client_id: &str,
    client_secret: &str,
    bundle: &SlackOAuthTokenBundle,
    now_ms: u64,
) -> Result<SlackOAuthTokenBundle, SlackOAuthError> {
    let refresh = bundle
        .refresh_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SlackOAuthError::MissingRefreshToken(bundle.connection_id.clone()))?;
    let sec = [bundle.bot_token.as_str(), refresh, client_secret];
    let err = |m: String| SlackOAuthError::Http(sanitize_err(&m, &sec));
    let form = [
        ("client_id", client_id),
        ("client_secret", client_secret),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh),
    ];
    let resp = client
        .post(endpoint_url)
        .form(&form)
        .send()
        .await
        .map_err(|e| err(e.to_string()))?;
    let (status, body) = (
        resp.status(),
        resp.text().await.map_err(|e| err(e.to_string()))?,
    );
    if !status.is_success() {
        return Err(err(format!("HTTP {}: {body}", status.as_u16())));
    }
    let p: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| SlackOAuthError::SlackRejected(sanitize_err(&e.to_string(), &sec)))?;
    if !p
        .get("ok")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        let code = jstr(&p, "error").unwrap_or_else(|| "unknown_error".into());
        return Err(SlackOAuthError::SlackRejected(sanitize_err(&code, &sec)));
    }
    let bot_token = jstr(&p, "access_token")
        .ok_or_else(|| SlackOAuthError::SlackRejected("missing access_token".into()))?;
    let scopes = jstr(&p, "scope")
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_else(|| bundle.scopes.clone());
    let team_field = |k| p.get("team").and_then(|t| jstr(t, k));
    Ok(SlackOAuthTokenBundle {
        connection_id: bundle.connection_id.clone(),
        bot_token,
        refresh_token: jstr(&p, "refresh_token").or_else(|| bundle.refresh_token.clone()),
        expires_at_ms: p
            .get("expires_in")
            .and_then(serde_json::Value::as_u64)
            .map(|s| now_ms.saturating_add(s * 1000))
            .or(bundle.expires_at_ms),
        team_id: team_field("id").unwrap_or_else(|| bundle.team_id.clone()),
        team_name: team_field("name").or_else(|| bundle.team_name.clone()),
        bot_user_id: jstr(&p, "bot_user_id").or_else(|| bundle.bot_user_id.clone()),
        scopes,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelBotRouteInput<'a> {
    pub text: &'a str,
    pub pinned_bot_id: Option<&'a str>,
    pub pinned_bot_name: Option<&'a str>,
    pub has_existing_admitted_record: bool,
    pub bound_bot_id: Option<&'a str>,
    pub bots: &'a [BotRouteCandidate],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelBotRouteDecision {
    Route {
        bot_id: BotId,
        forwarded_text: String,
        addressed_by_name: bool,
    },
    Notice {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedBotAddress<'a> {
    pub address: &'a str,
    pub remainder: &'a str,
}

fn tail(s: &str) -> &str {
    s.trim_start_matches([':', ',']).trim_start()
}

fn parse_q_or_tok(after: &str) -> Option<(&str, &str)> {
    if let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let inner = &after[q.len_utf8()..];
        let end = inner.find(q)?;
        let addr = inner[..end].trim();
        return (!addr.is_empty()).then(|| (addr, tail(&inner[end + q.len_utf8()..])));
    }
    let end = after
        .find(|c: char| c.is_whitespace() || matches!(c, ':' | ','))
        .unwrap_or(after.len());
    (end > 0).then(|| (&after[..end], tail(&after[end..])))
}

pub fn parse_slack_bot_address(text: &str) -> Option<ParsedBotAddress<'_>> {
    let trimmed = text.trim_start();
    if let Some(after) = trimmed.strip_prefix('@') {
        let (address, remainder) = parse_q_or_tok(after)?;
        return Some(ParsedBotAddress { address, remainder });
    }
    let line = &trimmed[..trimmed.find('\n').unwrap_or(trimmed.len())];
    let sep = line.find([':', ','])?;
    let cand = line[..sep].trim();
    let ok = !cand.is_empty()
        && cand.len() <= 64
        && !cand.contains("://")
        && cand
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    ok.then(|| ParsedBotAddress {
        address: cand,
        remainder: trimmed[sep + 1..].trim_start(),
    })
}

pub fn resolve_channel_bot_route(input: ChannelBotRouteInput<'_>) -> ChannelBotRouteDecision {
    use ChannelBotRouteDecision::{Notice, Route};
    let rt = |b: &BotId, t: &str, by| Route {
        bot_id: b.clone(),
        forwarded_text: t.into(),
        addressed_by_name: by,
    };
    let find = |id: &str| {
        input
            .bots
            .iter()
            .find(|b| b.bot_id.as_str() == id && !b.archived && b.ready)
    };
    let note = |message| Notice { message };
    if let Some(pid) = input.pinned_bot_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(b) = input
            .bots
            .iter()
            .find(|b| b.bot_id.as_str() == pid && !b.archived)
        {
            return rt(&b.bot_id, input.text, false);
        }
        let n = input.bots.iter().find(|b| b.bot_id.as_str() == pid);
        let n = n.map(|b| b.name.trim()).filter(|s| !s.is_empty());
        let p = input
            .pinned_bot_name
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let n = n.or(p).unwrap_or(pid);
        return note(format!(
            "{n} was deleted. Restore it in GOAT or start a new Slack thread."
        ));
    }
    if input.has_existing_admitted_record {
        return rt(&BotId::new(MAIN_BOT_ID), input.text, false);
    }
    let reach = || format_reachable_bots_notice(input.bots);
    if let Some(p) = parse_slack_bot_address(input.text) {
        let needle = norm_key(p.address);
        let eq = |b: &BotRouteCandidate| {
            norm_key(&b.name) == needle || b.bot_id.as_str().eq_ignore_ascii_case(p.address.trim())
        };
        let active = |b: &&BotRouteCandidate| !b.archived && !b.hidden && b.ready && eq(b);
        let ms: Vec<_> = input.bots.iter().filter(active).collect();
        if ms.len() == 1 {
            return rt(&ms[0].bot_id, p.remainder, true);
        }
        if ms.len() > 1 {
            return note(format!(
                "Multiple bots match \"{}\". {}",
                p.address,
                reach()
            ));
        }
        if input.text.trim_start().starts_with('@') || input.bots.iter().any(eq) {
            return note(format!(
                "Bot \"{}\" is not available. {}",
                p.address,
                reach()
            ));
        }
    }
    if let Some(bid) = input.bound_bot_id.map(str::trim).filter(|s| !s.is_empty()) {
        let missing = || {
            note(format!(
                "The GOAT bot bound to this channel is not available. {}",
                reach()
            ))
        };
        return find(bid).map_or_else(missing, |b| rt(&b.bot_id, input.text, false));
    }
    find(MAIN_BOT_ID).map_or_else(
        || note(format!("No GOAT bot is currently ready. {}", reach())),
        |m| rt(&m.bot_id, input.text, false),
    )
}

pub fn resolve_legacy_slack_connection_id(
    requested: Option<&str>,
    existing_ids: &[String],
) -> String {
    if let Some(id) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        return id.to_owned();
    }
    let mut sorted = BTreeMap::<String, ()>::new();
    for id in existing_ids {
        let t = id.trim();
        if t == DEFAULT_SLACK_CONNECTION_ID {
            return DEFAULT_SLACK_CONNECTION_ID.to_owned();
        }
        if !t.is_empty() {
            sorted.insert(t.to_owned(), ());
        }
    }
    let first = sorted.into_keys().next();
    first.unwrap_or_else(|| DEFAULT_SLACK_CONNECTION_ID.to_owned())
}

pub fn build_slack_thread_spec(
    conn: &str,
    key: &str,
    linked: bool,
    text: &str,
) -> (ThreadId, ItemId, String) {
    let hash = short_hash(&[conn, key]);
    let prefix = if linked {
        SLACK_CONVERSATION_THREAD_PREFIX
    } else {
        "thr_slack_unlinked_"
    };
    let line = text.lines().find(|l| !l.trim().is_empty());
    let first = line.unwrap_or("message").trim();
    let tid = ThreadId::new(format!("{prefix}{hash}"));
    let iid = ItemId::new(format!("slack-{hash}"));
    (
        tid,
        iid,
        goat2_contracts::text::clamp_chars(&format!("Slack: {first}"), 80),
    )
}

pub fn slack_conversation_key_and_address(
    ev: &SlackInboundEvent,
    linked: bool,
) -> (String, ReplyAddress) {
    let (mut key, addr) = conversation_of(ev);
    if !linked {
        key = format!("{key}:unlinked:{}", ev.user_id);
    }
    (key, addr)
}

pub fn slack_agent_target(conn: &str, ev: &SlackInboundEvent, addr: &ReplyAddress) -> Target {
    Target {
        connection_id: conn.into(),
        team_id: ev.team_id.clone(),
        channel_id: ev.channel_id.clone(),
        user_id: ev.user_id.clone(),
        message_ts: ev.message_ts.clone(),
        inbound_thread_ts: ev.thread_ts.clone(),
        is_dm: ev.is_direct_message,
        conversation_thread_ts: addr.thread_ts.clone(),
    }
}

pub fn new_slack_conv(
    cid: &str,
    key: &str,
    tid: &ThreadId,
    addr: ReplyAddress,
    now: u64,
) -> SlackConversation {
    SlackConversation {
        connection_id: cid.into(),
        conversation_key: key.into(),
        thread_id: tid.as_str().into(),
        reply_address: addr,
        notified_seq: 0,
        created_at_ms: now,
    }
}

pub fn inbound_auth_notice(
    out: &SlackIngestOutcome,
    ev: &SlackInboundEvent,
    ag: &AgentState,
    conn: &str,
) -> Option<(ReplyAddress, &'static str)> {
    use SlackAuthDenyReason::AccountNotLinked as Unlinked;
    use SlackIngestOutcome::{AccountLinked, Denied, LinkCodeRejected};
    const LINKED: &str =
        "Your Slack account is linked to GOAT. Mention me or send me a DM to start.";
    const BAD_CODE: &str = "That link code is invalid or expired. Create a new one in GOAT under Settings > Channels > Slack.";
    const NEED_LINK: &str = "Link your Slack account to GOAT first: in GOAT open Settings > Channels > Slack, create a link code, and send me `link <code>` in a DM.";
    let unlinked_key = format!("{}:unlinked", ev.user_id);
    let bad_code_key = format!("{}:bad_code", ev.user_id);
    match out {
        AccountLinked {
            reply_address: a, ..
        } => {
            ag.clear_auth_notice_cooldown(conn, &ev.user_id);
            ag.clear_auth_notice_cooldown(conn, &unlinked_key);
            ag.clear_auth_notice_cooldown(conn, &bad_code_key);
            Some((a.clone(), LINKED))
        }
        LinkCodeRejected { reply_address: a } if ag.allow_auth_notice(conn, &bad_code_key) => {
            Some((a.clone(), BAD_CODE))
        }
        Denied { reason: Unlinked } if ag.allow_auth_notice(conn, &unlinked_key) => {
            Some((conversation_of(ev).1, NEED_LINK))
        }
        _ => None,
    }
}

/// Releases the cooldown key stamped by [`inbound_auth_notice`] when persisting the notice reply fails.
pub fn clear_inbound_auth_notice_cooldown(
    out: &SlackIngestOutcome,
    ev: &SlackInboundEvent,
    ag: &AgentState,
    conn: &str,
) {
    match out {
        SlackIngestOutcome::LinkCodeRejected { .. } => {
            ag.clear_auth_notice_cooldown(conn, &format!("{}:bad_code", ev.user_id));
        }
        SlackIngestOutcome::Denied {
            reason: SlackAuthDenyReason::AccountNotLinked,
        } => {
            ag.clear_auth_notice_cooldown(conn, &format!("{}:unlinked", ev.user_id));
        }
        _ => {}
    }
}

pub use enqueue_planned_slack_replies as enqueue;

#[allow(clippy::too_many_arguments)] // -- preserves explicit Slack outbox enqueue context without bundling unrelated host types
pub fn enqueue_planned_slack_replies(
    mgr: &std::sync::Arc<SlackChannelManager>,
    convs: &SlackConversationStore,
    holder: &str,
    sc: &SlackConversation,
    seq: u64,
    replies: &[(u64, ReplyLine)],
    last_seq: u64,
    now_ms: u64,
) -> Result<(), SlackManagerError> {
    let cursor = |_| SlackManagerError::SecretStore("slack conversation cursor");
    let streamed = convs.streamed(&sc.thread_id).map_err(cursor)?;
    let lines: Vec<ReplyLine> = replies.iter().map(|(_, l)| l.clone()).collect();
    let (queue, consumed) = unshown(&streamed, &lines);
    for (index, text) in queue {
        let target = format!("{}:{}", sc.thread_id, replies[index].0);
        let k = format!("notify:{}:{}", sc.thread_id, replies[index].0);
        if let Err(hold) = crate::unified_runtime::check_channel_egress(
            "slack",
            &sc.connection_id,
            &target,
            &lines[index].text,
        ) {
            let (mgr_r, cid_r, holder_r, addr_r) = (
                mgr.clone(),
                sc.connection_id.clone(),
                holder.to_owned(),
                sc.reply_address.clone(),
            );
            goat2_host_secrets::attach_egress_hold_replay(
                &hold.hold_id,
                Box::new(move || {
                    let now = crate::util::now_ms();
                    let active_seq = mgr_r
                        .leases()
                        .state(&cid_r, now)
                        .ok()
                        .flatten()
                        .filter(|l| {
                            l.active && l.holder_machine_id.as_deref() == Some(holder_r.as_str())
                        })
                        .map(|l| l.lease_seq)
                        .unwrap_or(seq);
                    goat2_host_secrets::grant_approved_egress_once(
                        "slack",
                        &format!("{cid_r}/{k}"),
                        text.as_bytes(),
                    );
                    for (idx, chunk) in crate::slack_native::format::chunk_slack_message(
                        &text,
                        crate::slack_native::format::DEFAULT_SLACK_CHUNK_CHARS,
                    )
                    .into_iter()
                    .enumerate()
                    {
                        let ck = match idx {
                            0 => k.clone(),
                            i => format!("{k}#{i}"),
                        };
                        goat2_host_secrets::grant_approved_egress_once(
                            "slack",
                            &format!("{cid_r}/{ck}"),
                            chunk.as_bytes(),
                        );
                    }
                    if let Err(err) =
                        mgr_r.enqueue_reply(&cid_r, &holder_r, active_seq, k, addr_r, text, now)
                    {
                        tracing::warn!(
                            connection_id = %cid_r,
                            error = %err,
                            "approved Slack egress replay could not enqueue reply"
                        );
                    }
                }),
            );
            continue;
        }
        let a = sc.reply_address.clone();
        mgr.enqueue_reply(&sc.connection_id, holder, seq, k, a, text, now_ms)?;
    }
    let res = convs.advance_notified_seq_consuming(&sc.thread_id, last_seq, &consumed);
    res.map_err(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ChannelBotRouteDecision::{Notice, Route};
    use axum::{Router, routing::post};
    use serde_json::json;

    fn mk_b(id: &str, tok: &str, rf: &str, exp: u64) -> SlackOAuthTokenBundle {
        SlackOAuthTokenBundle {
            connection_id: id.into(),
            bot_token: tok.into(),
            refresh_token: Some(rf.into()),
            expires_at_ms: Some(exp),
            team_id: "T1".into(),
            ..Default::default()
        }
    }

    #[test]
    fn sealed_bundle_roundtrip_0600_and_aad_check() {
        let dir = tempfile::tempdir().unwrap();
        let store = SlackOAuthTokenStore::open(dir.path()).unwrap();
        let b = mk_b(
            "slack-acme",
            "xoxb-CANARY-1",
            "xoxe-CANARY-2",
            1_800_000_000_000,
        );
        store.save(&b).unwrap();
        assert!(!format!("{b:?}").contains("CANARY"));
        for e in std::fs::read_dir(dir.path()).unwrap() {
            let p = e.unwrap().path();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
            assert!(!String::from_utf8_lossy(&std::fs::read(&p).unwrap()).contains("CANARY"));
        }
        let reopened = SlackOAuthTokenStore::open(dir.path()).unwrap();
        assert_eq!(reopened.load("slack-acme").unwrap(), Some(b));
        let rec = |id| {
            dir.path()
                .join(format!("{}.bin", slack_oauth_record_name(id)))
        };
        std::fs::copy(rec("slack-acme"), rec("slack-other")).unwrap();
        assert!(reopened.load("slack-other").is_err() && reopened.remove("slack-acme").unwrap());
    }

    #[tokio::test]
    async fn refresh_slack_oauth_token_rotates() {
        let body = json!({ "ok": true, "access_token": "xoxb-NEW", "refresh_token": "xoxe-NEW", "expires_in": 3600, "scope": "chat:write,files:read", "team": { "id": "T1", "name": "Acme" }, "bot_user_id": "U1" });
        let ep = post(move || async move { axum::Json(body) });
        let app = Router::new().route("/api/oauth.v2.access", ep);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(l, app).await;
        });
        let b = mk_b("s1", "xoxb-OLD", "xoxe-OLD", 1_000_000);
        assert!(!needs_token_refresh(&b, 500_000, 300_000));
        assert!(needs_token_refresh(&b, 800_000, 300_000));
        let u = format!("http://{addr}/api/oauth.v2.access");
        let c = reqwest::Client::new();
        let tok = refresh_slack_oauth_token(&c, &u, "c", "s", &b, 800_000).await;
        let rot = tok.unwrap();
        assert_eq!(rot.bot_token, "xoxb-NEW");
        assert_eq!(
            (rot.refresh_token.as_deref(), rot.expires_at_ms),
            (Some("xoxe-NEW"), Some(4_400_000))
        );
    }

    fn bot(id: &str, name: &str, archived: bool, hidden: bool) -> BotRouteCandidate {
        let bot_id = BotId::new(id);
        BotRouteCandidate {
            bot_id,
            name: name.into(),
            archived,
            hidden,
            ready: true,
        }
    }

    #[test]
    fn goat1_routing_and_legacy_selector() {
        let bots = [
            bot("goat", "GOAT", false, false),
            bot("writer", "Writer", false, false),
            bot("hidden", "Secret", false, true),
            bot("deleted", "OldBot", true, false),
            bot("d1", "Clone", false, false),
            bot("d2", "Clone", false, false),
        ];
        let ne = |s: &'static str| (!s.is_empty()).then_some(s);
        let r = |tx, p, a, b| {
            resolve_channel_bot_route(ChannelBotRouteInput {
                text: tx,
                pinned_bot_id: ne(p),
                pinned_bot_name: Some("OldBot"),
                has_existing_admitted_record: a,
                bound_bot_id: ne(b),
                bots: &bots,
            })
        };
        for (tx, p, a, b, id, f, by) in [
            (
                "@Writer x",
                "writer",
                true,
                "goat",
                "writer",
                "@Writer x",
                false,
            ),
            (
                "@Writer hi",
                "",
                true,
                "writer",
                "goat",
                "@Writer hi",
                false,
            ),
            ("@writer draft", "", false, "", "writer", "draft", true),
            ("Writer: sum", "", false, "", "writer", "sum", true),
        ] {
            let (bot_id, forwarded_text, addressed_by_name) = (BotId::new(id), f.into(), by);
            let exp = Route {
                bot_id,
                forwarded_text,
                addressed_by_name,
            };
            assert_eq!(r(tx, p, a, b), exp);
        }
        let del = "OldBot was deleted. Restore it in GOAT or start a new Slack thread.";
        assert!(matches!(r("hi", "deleted", true, ""), Notice { ref message } if message == del));
        let dup = "Multiple bots match \"Clone\". Reachable bots: GOAT, Writer.";
        assert!(
            matches!(r("@Clone help", "", false, ""), Notice { ref message } if message == dup)
        );
        let many: Vec<_> = (0..15)
            .map(|i| bot(&format!("b{i:02}"), &format!("Bot{i:02}"), false, false))
            .collect();
        let notice = format_reachable_bots_notice(&many);
        assert!(notice.contains("Bot00") && notice.contains("Bot11") && !notice.contains("Bot12"));
        let sel = |req, ids: &[&str]| {
            let v: Vec<String> = ids.iter().map(|s| (*s).into()).collect();
            resolve_legacy_slack_connection_id(req, &v)
        };
        assert_eq!(sel(Some("slack-z"), &["slack-default"]), "slack-z");
        let three = ["slack-z", "slack-default", "slack-a"];
        assert_eq!(sel(None, &three), "slack-default");
        assert_eq!(sel(None, &["slack-z", "slack-a"]), "slack-a");
        assert_eq!(sel(None, &[]), "slack-default");
    }

    #[test]
    fn approved_self_hosted_slack_hold_replays_survives_retryable_and_delivers_once() {
        use crate::slack::SlackDeliveryResult::{Delivered, RetryableError};
        use goat2_contracts::{ReplyAddress, SlackOutboxStatus, ThreadId};
        use goat2_host_secrets::{EgressHoldStatus, decide_egress_hold, list_pending_egress_holds};
        let (dir, now) = (tempfile::tempdir().unwrap(), crate::util::now_ms());
        let p = dir.path();
        let lb = std::sync::Arc::new(crate::slack::lease::InMemoryControlLeaseBackend::new());
        let mgr = std::sync::Arc::new(SlackChannelManager::open_at(p, p.join("s"), lb).unwrap());
        let convs = SlackConversationStore::open(p.join("state.sqlite")).unwrap();
        let _ = mgr
            .upsert_oauth_connection("s1", "T1", Some("U"), None, now)
            .unwrap();
        let seq = mgr.leases().acquire("s1", "h1", now).unwrap().lease_seq;
        let a = ReplyAddress {
            channel_id: "D1".into(),
            thread_ts: None,
            team_id: Some("T1".into()),
            reply_broadcast: false,
        };
        let sc = new_slack_conv("s1", "T1:D1", &ThreadId::new("thr_e2e"), a, now);
        convs.insert_or_get(&sc).unwrap();
        let sec = format!("deploy token ghp_{}", "Q1w2E3r4T5".repeat(4));
        let line = ReplyLine {
            text: sec.clone(),
            is_result: true,
            run_id: None,
        };
        enqueue(&mgr, &convs, "h1", &sc, seq, &[(7, line)], 7, now).unwrap();
        let due = mgr.outbox().claim_due("s1", seq, now, 10).unwrap();
        assert!(due.is_empty());
        let hs = list_pending_egress_holds();
        let h = hs
            .iter()
            .rev()
            .find(|h| h.target == "s1/thr_e2e:7")
            .unwrap();
        assert_eq!(
            decide_egress_hold(&h.hold_id, true),
            Some(EgressHoldStatus::ApprovedOnce)
        );
        let (mut n, t1) = (0usize, crate::util::now_ms());
        let r1 = mgr.flush_outbox("s1", "h1", seq, t1 + 10, 10, |_| {
            n += 1;
            RetryableError {
                message: "429".into(),
                retry_after_ms: Some(10),
            }
        });
        let r2 = mgr.flush_outbox("s1", "h1", seq, t1 + 5_000, 10, |e| {
            n += 1;
            assert_eq!(e.text, sec);
            Delivered {
                slack_message_ts: "1700.1".into(),
            }
        });
        let (s1, s2) = (r1.unwrap()[0].status, r2.unwrap()[0].status);
        assert_eq!(
            (n, s1, s2),
            (2, SlackOutboxStatus::Pending, SlackOutboxStatus::Delivered)
        );
    }
}
