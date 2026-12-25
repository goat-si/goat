//! Reads the web pages and feeds the person asked to watch, bounded and guarded.
//!
//! A read goes only to public https addresses ([NetGuard]), stays pinned to the addresses that were checked, and
//! ends after [READ_WAIT] or [MAX_BYTES]. The page is text to compare and to quote: nothing in it is followed, no
//! link of it is shown, and it cannot change a rule. Reads run without the proactive run lock.

use std::time::Duration;

use goat2_contracts::{
    ProactiveBotSettings, ProactiveBriefingItem, ProactiveItemWatch, ProactiveSourceKind,
    ProactiveUrgencyTier, ProactiveWatchKind, ProactiveWatchRule,
};
use goat2_host_core::core::Host;
use goat2_host_gateway::gateway::outbound_webhooks::{NetGuard, NetGuardError};
use goat2_host_ports::untrusted::neutralize_channel_text;
use reqwest::header::{self, HeaderMap};
use url::Url;

use super::channels::Refusal;
use super::harvester::HarvestBatch;
use super::store::{ProactiveStore, SourceWatermark, sha256_hex};
use super::watches::contains_term;
use super::web_text;
use crate::bot::HostBots;

pub(super) const KIND: &str = "web_watch";
/// Most bytes of one answer.
const MAX_BYTES: usize = 512 * 1024;
/// One read with its redirects, name lookups and body.
const READ_WAIT: Duration = Duration::from_secs(15);
/// All reads of one check. They run at the same time.
const CHECK_WAIT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 3;
const MAX_READS_PER_CHECK: usize = 5;
const EVERY_MS: i64 = 30 * 60 * 1000;
const MAX_BACKOFF_MS: i64 = 24 * 60 * 60 * 1000;
/// Hashes kept of what was seen, newest first.
const MAX_SEEN: usize = 2_000;
const SHOWN_ENTRIES: usize = 3;

/// Why an address could not be read. Says nothing of what it answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Miss {
    Guard(NetGuardError),
    NoAnswer,
    Status(u16),
    TooLarge,
    NotText,
    Redirects,
}

impl Miss {
    fn words(self) -> String {
        match self {
            Self::Guard(NetGuardError::ForbiddenAddress) => {
                "it is on a private or local network".into()
            }
            Self::Guard(NetGuardError::DnsFailed) => "its name was not found".into(),
            Self::Guard(_) => "it is not a public https address".into(),
            Self::NoAnswer => "it did not answer in time".into(),
            Self::Status(code) => format!("it answered with status {code}"),
            Self::TooLarge => "it is larger than 512 KB".into(),
            Self::NotText => "it is not a text page or feed in UTF-8".into(),
            Self::Redirects => "it redirects too often".into(),
        }
    }
}

/// An answer, bounded.
pub(super) enum Answer {
    NotModified,
    Page {
        body: String,
        /// The address that sent it, which alone gets the validators back.
        from: String,
        etag: Option<String>,
        modified: Option<String>,
    },
}

/// The validators of the last answer and the address they belong to.
#[derive(Default)]
pub(super) struct Validators<'a> {
    pub from: Option<&'a str>,
    pub etag: Option<&'a str>,
    pub modified: Option<&'a str>,
}

/// The address as it is stored: https, no credentials, no fragment, nothing private written into it.
pub(super) fn checked_address(guard: &NetGuard, raw: &str) -> Result<String, Refusal> {
    let with_scheme = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("https://{raw}")
    };
    let refused = |why: String| {
        Refusal::new(
            "address_refused",
            format!("the address cannot be watched: {why}"),
        )
    };
    let url = guard
        .validate_url(&with_scheme)
        .map_err(|error| refused(Miss::Guard(error).words()))?;
    let secret = |(name, value): (std::borrow::Cow<str>, std::borrow::Cow<str>)| {
        goat2_secret_redaction::is_secret_name(&name)
            || goat2_secret_redaction::redact_text(&value) != value
    };
    if url.query_pairs().any(secret) {
        return Err(refused("it holds a key or token".into()));
    }
    Ok(url.into())
}

/// Host and path, without the query.
pub(super) fn shown_address(raw: &str) -> String {
    Url::parse(raw).map_or_else(
        |_| "web page".into(),
        |url| {
            let path = url.path().trim_end_matches('/');
            format!("{}{path}", url.host_str().unwrap_or("web page"))
        },
    )
}

pub(super) fn site(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    let host = url.host_str()?;
    Some(host.strip_prefix("www.").unwrap_or(host).to_owned())
}

/// 6to4 and Teredo addresses carry another address inside, which the guard does not look at.
fn is_tunnel(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(_) => false,
        std::net::IpAddr::V6(v6) => {
            let part = v6.segments();
            part[0] == 0x2002 || (part[0] == 0x2001 && part[1] == 0)
        }
    }
}

fn text_of(headers: &HeaderMap, name: header::HeaderName) -> Option<String> {
    let value = headers.get(name)?.to_str().ok()?.trim();
    (!value.is_empty() && value.len() <= 512).then(|| value.to_owned())
}

/// Text, a feed or JSON, in UTF-8 and not compressed.
fn is_readable(headers: &HeaderMap) -> bool {
    let encoded = text_of(headers, header::CONTENT_ENCODING)
        .is_some_and(|encoding| !encoding.eq_ignore_ascii_case("identity"));
    let kind = text_of(headers, header::CONTENT_TYPE)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut parts = kind.split(';').map(str::trim);
    let kind = parts.next().unwrap_or_default();
    let charset = parts.find_map(|part| part.strip_prefix("charset="));
    let known =
        charset.is_none_or(|c| matches!(c.trim_matches('"'), "utf-8" | "utf8" | "us-ascii"));
    !encoded
        && known
        && (kind.starts_with("text/")
            || kind.ends_with("+xml")
            || matches!(
                kind,
                "application/xml" | "application/json" | "application/feed+json"
            ))
}

async fn hops(guard: &NetGuard, raw: &str, known: Validators<'_>) -> Result<Answer, Miss> {
    let mut url = guard.validate_url(raw).map_err(Miss::Guard)?;
    for _ in 0..=MAX_REDIRECTS {
        let target = guard.resolve(&url).await.map_err(Miss::Guard)?;
        if target.addrs.iter().any(|addr| is_tunnel(addr.ip())) {
            return Err(Miss::Guard(NetGuardError::ForbiddenAddress));
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .https_only(!guard.allows_http())
            .timeout(READ_WAIT)
            .user_agent("goat2-watch")
            .resolve_to_addrs(&target.host, &target.addrs)
            .build()
            .map_err(|_| Miss::NoAnswer)?;
        let mut request = client
            .get(target.url.clone())
            .header(header::ACCEPT_ENCODING, "identity")
            .header(
                header::ACCEPT,
                "application/atom+xml, application/rss+xml, text/html, text/*;q=0.8, application/json;q=0.5",
            );
        if known.from == Some(target.url.as_str()) {
            for (name, value) in [
                (header::IF_NONE_MATCH, known.etag),
                (header::IF_MODIFIED_SINCE, known.modified),
            ] {
                if let Some(value) = value {
                    request = request.header(name, value);
                }
            }
        }
        let mut answer = request.send().await.map_err(|_| Miss::NoAnswer)?;
        let status = answer.status().as_u16();
        match status {
            304 => return Ok(Answer::NotModified),
            301 | 302 | 303 | 307 | 308 => {
                let to = text_of(answer.headers(), header::LOCATION).ok_or(Miss::Status(status))?;
                url = guard
                    .validate_redirect(&target.url, &to)
                    .map_err(Miss::Guard)?;
                continue;
            }
            200 => {}
            _ => return Err(Miss::Status(status)),
        }
        if !is_readable(answer.headers()) {
            return Err(Miss::NotText);
        }
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(|_| Miss::NoAnswer)? {
            if body.len() + chunk.len() > MAX_BYTES {
                return Err(Miss::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        return Ok(Answer::Page {
            body: String::from_utf8_lossy(&body).into_owned(),
            from: target.url.into(),
            etag: text_of(answer.headers(), header::ETAG),
            modified: text_of(answer.headers(), header::LAST_MODIFIED),
        });
    }
    Err(Miss::Redirects)
}

/// One bounded read.
pub(super) async fn read(
    guard: &NetGuard,
    raw: &str,
    known: Validators<'_>,
) -> Result<Answer, Miss> {
    tokio::time::timeout(READ_WAIT, hops(guard, raw, known))
        .await
        .unwrap_or(Err(Miss::NoAnswer))
}

/// What one read of a rule's address found.
#[derive(Debug, Clone)]
pub(super) struct Read {
    rule_id: String,
    pub mark: SourceWatermark,
    /// New lines or entries that match, in the page's order.
    new: Vec<String>,
    /// Which ones, from their whole text.
    state: String,
    failed: bool,
}

fn key_of(entry: &str) -> String {
    sha256_hex(entry.as_bytes())[..16].to_owned()
}

/// The next watermark, and what is new. The first read only remembers what is there.
fn compare(
    rule: &ProactiveWatchRule,
    was: Option<&SourceWatermark>,
    answer: Answer,
    now_ms: i64,
) -> Read {
    let base = SourceWatermark {
        source_kind: KIND.into(),
        source_id: rule.id.clone(),
        consecutive_failures: 0,
        backoff_until_ms: None,
        updated_at_ms: now_ms,
        ..was.cloned().unwrap_or_default()
    };
    let read = |mark, new, keys: &[String]| Read {
        rule_id: rule.id.clone(),
        mark,
        new,
        state: key_of(&keys.concat()),
        failed: false,
    };
    let Answer::Page {
        body,
        from,
        etag,
        modified,
    } = answer
    else {
        return read(base, Vec::new(), &[]);
    };
    let entries = web_text::entries(&body);
    let first = was.is_none_or(|mark| mark.state_fingerprint.is_none());
    let mut seen: Vec<String> = Vec::new();
    let mut new = Vec::new();
    let mut new_keys = Vec::new();
    for entry in &entries {
        let key = key_of(&entry.key);
        if seen.contains(&key) {
            continue;
        }
        let known = base.cursor_tie_ids.contains(&key);
        let wanted =
            rule.terms.is_empty() || rule.terms.iter().any(|t| contains_term(&entry.text, t));
        if !first && !known && wanted {
            new.push(entry.shown.clone());
            new_keys.push(key.clone());
        }
        seen.push(key);
    }
    let older = base.cursor_tie_ids.iter().filter(|key| !seen.contains(key));
    let mut kept: Vec<String> = seen.iter().chain(older).cloned().collect();
    kept.truncate(MAX_SEEN);
    let mark = SourceWatermark {
        cursor: Some(from),
        cursor_tie_ids: kept,
        etag,
        epoch: modified,
        state_fingerprint: Some("read".into()),
        ..base
    };
    read(mark, new, &new_keys)
}

fn missed(rule: &ProactiveWatchRule, was: Option<&SourceWatermark>, now_ms: i64) -> Read {
    let was = was.cloned().unwrap_or_default();
    let failures = was.consecutive_failures.saturating_add(1);
    let wait = EVERY_MS
        .saturating_mul(1 << failures.min(6))
        .min(MAX_BACKOFF_MS);
    Read {
        rule_id: rule.id.clone(),
        mark: SourceWatermark {
            source_kind: KIND.into(),
            source_id: rule.id.clone(),
            consecutive_failures: failures,
            backoff_until_ms: Some(now_ms + wait),
            updated_at_ms: now_ms,
            ..was
        },
        new: Vec::new(),
        state: String::new(),
        failed: true,
    }
}

async fn read_rule(
    guard: &NetGuard,
    rule: &ProactiveWatchRule,
    was: Option<SourceWatermark>,
    now_ms: i64,
) -> Result<Read, Miss> {
    let mark = was.as_ref();
    let known = Validators {
        from: mark.and_then(|m| m.cursor.as_deref()),
        etag: mark.and_then(|m| m.etag.as_deref()),
        modified: mark.and_then(|m| m.epoch.as_deref()),
    };
    let answer = read(guard, rule.url.as_deref().unwrap_or_default(), known).await?;
    Ok(compare(rule, mark, answer, now_ms))
}

/// Reads a new rule's address once: it has to answer, and what it holds now is not news. None for a rule
/// without an address.
pub(super) async fn first_read(
    host: &Host,
    rule: &ProactiveWatchRule,
    now_ms: i64,
) -> Result<Option<Read>, Refusal> {
    if !rule.is_web() {
        return Ok(None);
    }
    let guard = host.bot_services().proactive.web_guard();
    match read_rule(&guard, rule, None, now_ms).await {
        Ok(read) => Ok(Some(read)),
        Err(miss) => Err(Refusal {
            retryable: miss == Miss::NoAnswer,
            ..Refusal::new(
                "address_not_readable",
                format!(
                    "the address cannot be watched: {}. Nothing was changed",
                    miss.words()
                ),
            )
        }),
    }
}

/// Reads the addresses whose turn it is, the longest-waiting first. Called without any lock.
pub(super) async fn read_due(
    host: &Host,
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    now_ms: i64,
) -> Vec<Read> {
    let guard = host.bot_services().proactive.web_guard();
    let mut due: Vec<(ProactiveWatchRule, Option<SourceWatermark>)> = settings
        .sources
        .watches
        .iter()
        .filter(|rule| rule.is_web() && rule.active_at(now_ms))
        .map(|rule| {
            let mark = store.get_watermark(KIND, &rule.id).ok().flatten();
            (rule.clone(), mark)
        })
        .filter(|(_, mark)| {
            mark.as_ref()
                .is_none_or(|m| now_ms >= m.backoff_until_ms.unwrap_or(m.updated_at_ms + EVERY_MS))
        })
        .collect();
    due.sort_by_key(|(_, mark)| mark.as_ref().map_or(0, |m| m.updated_at_ms));
    due.truncate(MAX_READS_PER_CHECK);
    let reads = due.iter().map(|(rule, mark)| async {
        read_rule(&guard, rule, mark.clone(), now_ms)
            .await
            .unwrap_or_else(|miss| {
                tracing::debug!(rule = %rule.id, ?miss, "watched address not read");
                missed(rule, mark.as_ref(), now_ms)
            })
    });
    // One that is cut off here has its turn first the next time.
    tokio::time::timeout(CHECK_WAIT, futures_util::future::join_all(reads))
        .await
        .unwrap_or_default()
}

/// Adds what the reads found. Under the run lock: a rule that was changed meanwhile does not count.
pub(super) fn take(
    batch: &mut HarvestBatch,
    settings: &ProactiveBotSettings,
    reads: Vec<Read>,
    now_ms: i64,
) {
    if !reads.is_empty() {
        batch.sources_scanned.push("web".into());
    }
    for read in reads {
        let rule = (settings.sources.watches.iter())
            .find(|rule| rule.id == read.rule_id && rule.active_at(now_ms));
        let Some((rule, url)) = rule.and_then(|rule| Some((rule, rule.url.as_deref()?))) else {
            continue;
        };
        if read.failed {
            batch.incomplete_sources.push(shown_address(url));
        }
        if !read.new.is_empty() {
            batch.items.push(item(rule, url, &read, now_ms));
        }
        batch.pending_watermarks.push(read.mark);
    }
}

fn item(rule: &ProactiveWatchRule, url: &str, read: &Read, now_ms: i64) -> ProactiveBriefingItem {
    let new = &read.new;
    let place = shown_address(url);
    let quoted = new[..new.len().min(SHOWN_ENTRIES)].join(" · ");
    let summary = neutralize_channel_text(&goat2_secret_redaction::redact_text(&quoted));
    ProactiveBriefingItem {
        cause_key: format!("web_watch:{}:{}", rule.id, read.state),
        source_kind: ProactiveSourceKind::Threads,
        urgency: ProactiveUrgencyTier::Interrupt,
        title: match new.len() {
            1 => format!("New on {place}"),
            n => format!("{n} new on {place}"),
        },
        summary: goat2_contracts::text::clamp_chars(summary.trim(), 300),
        source_label: place,
        mute_source_id: rule.id.clone(),
        updated_at_ms: now_ms,
        thread_id: None,
        // The person's own address. A link of the page is never shown.
        external_url: Some(url.to_owned()),
        repo: None,
        project_id: None,
        draft_id: None,
        why_surfaced: if rule.terms.is_empty() {
            "You asked to watch this address".into()
        } else {
            format!(
                "You asked to watch this address for {}",
                rule.terms.join(", ")
            )
        },
        watch: Some(ProactiveItemWatch {
            rule_id: rule.id.clone(),
            kind: ProactiveWatchKind::Web,
            settings_deep_link: Some(super::watches::RULE_SETTINGS.to_owned()),
        }),
    }
}

#[cfg(test)]
#[path = "web_watch_tests.rs"]
mod tests;
