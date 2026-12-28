//! First channels: when Slack or Discord is connected and nobody chose channels yet, the host picks a
//! few public ones the bot can already read and says so in the main chat.
//!
//! No model takes part. The names come from the platform's own channel list and are only compared and
//! shown, so nothing written in a channel can steer the choice. Joining, private channels and direct
//! messages are out of reach here.
//!
//! No change goes unsaid: an open record with the channels is saved before the settings, and closed after
//! the message is in the chat. A record found open is finished first ([finish_open]), and its channels
//! are not read until then ([untold]).

use std::collections::BTreeSet;

use goat2_contracts::{
    LogEvent, NotificationSource, NotifyKind, ProactiveBotSettings, ProactiveChannelAddedBy,
    ProactiveDeliveryMode, ProactiveLevel, ProactiveSourceKind, ProactiveWatchedChannel,
    UserNotified,
};
use goat2_host_channels::watch::{ReadCheck, WatchChannel};
use goat2_host_core::core::Host;
use serde::{Deserialize, Serialize};

use super::channels::{self, clean_name, platform_name, platforms};
use super::checkpoint::verify_fence_now;
use super::engine::{authorize_main, main_busy, now_ms};
use super::scheduler::is_quiet_hours_now;
use super::store::{ProactiveStore, SourceWatermark};
use super::synthesis;
use crate::bot::HostBots;

/// Channels added at most for one platform.
const MAX_FIRST: usize = 5;
/// Channels tried at most, so a server full of unreadable ones ends the search.
const MAX_TRIED: usize = 10;
const RETRY_MS: i64 = 15 * 60 * 1000;
const MAX_RETRY_MS: i64 = 4 * 60 * 60 * 1000;
const RECORD_KIND: &str = "first_channels";
/// Chat lines looked through for a message that was already sent.
const CHAT_LINES: usize = 400;

/// Words that say a channel is about work.
const WORK: [&str; 46] = [
    "alerts",
    "announce",
    "announcement",
    "announcements",
    "backend",
    "bug",
    "bugs",
    "ci",
    "customer",
    "customers",
    "data",
    "deploy",
    "deploys",
    "deployment",
    "design",
    "dev",
    "development",
    "eng",
    "engineering",
    "feedback",
    "frontend",
    "incident",
    "incidents",
    "infra",
    "launch",
    "mobile",
    "ops",
    "platform",
    "product",
    "project",
    "qa",
    "release",
    "releases",
    "roadmap",
    "security",
    "support",
    "team",
    "web",
    "개발",
    "공지",
    "디자인",
    "릴리즈",
    "배포",
    "운영",
    "장애",
    "프로젝트",
];
/// Words that say a channel is not.
const SOCIAL: [&str; 27] = [
    "chat",
    "fun",
    "food",
    "games",
    "gaming",
    "intro",
    "intros",
    "introductions",
    "jokes",
    "lounge",
    "lunch",
    "meme",
    "memes",
    "music",
    "offtopic",
    "off",
    "pets",
    "random",
    "rules",
    "social",
    "sports",
    "watercooler",
    "welcome",
    "자유",
    "잡담",
    "점심",
    "인사",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Why {
    /// Shares a word with this local project.
    Project(String),
    /// Its name is about work.
    Work,
    /// The bot was already in it.
    Joined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Pick {
    id: String,
    name: String,
    connection: String,
    why: Why,
}

/// What is about to change and be said, saved before either happens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Open {
    source: ProactiveSourceKind,
    picks: Vec<Pick>,
    korean: bool,
    text: String,
}

/// The step's memory between passes of the loop.
#[derive(Debug)]
pub(super) struct Step {
    /// A record may be open: after a start, and after a message that was not saved.
    check_open: bool,
    tries: [(i64, u32); 2],
}

impl Default for Step {
    fn default() -> Self {
        Self {
            check_open: true,
            tries: [(0, 0); 2],
        }
    }
}

fn key(source: ProactiveSourceKind) -> &'static str {
    match source {
        ProactiveSourceKind::Discord => "discord",
        _ => "slack",
    }
}

fn open_record(
    store: &ProactiveStore,
    source: ProactiveSourceKind,
) -> Result<Option<Open>, String> {
    let saved = store.get_watermark(RECORD_KIND, key(source))?;
    Ok(saved
        .and_then(|row| row.state_fingerprint)
        .and_then(|text| serde_json::from_str(&text).ok()))
}

fn save_record(store: &ProactiveStore, open: &Open, now: i64) -> Result<(), String> {
    store.upsert_watermark(&SourceWatermark {
        source_kind: RECORD_KIND.into(),
        source_id: key(open.source).into(),
        state_fingerprint: Some(serde_json::to_string(open).map_err(|e| e.to_string())?),
        updated_at_ms: now,
        ..Default::default()
    })
}

fn close_record(store: &ProactiveStore, source: ProactiveSourceKind) -> Result<(), String> {
    store.delete_watermark(RECORD_KIND, key(source))
}

/// The keys of channels that were added and not told yet.
pub(super) fn untold(store: &ProactiveStore) -> Vec<String> {
    ProactiveSourceKind::CHANNEL_SOURCES
        .into_iter()
        .filter_map(|source| open_record(store, source).ok().flatten())
        .flat_map(|open| {
            let source = open.source;
            open.picks
                .into_iter()
                .filter_map(move |pick| source.channel_key(&pick.id))
        })
        .collect()
}

/// Whether first channels may be picked for `source`: nobody chose anything there, and the person can
/// be told in the chat.
fn wanted(settings: &ProactiveBotSettings, source: ProactiveSourceKind) -> bool {
    let sources = &settings.sources;
    let prefix = source.channel_key("").unwrap_or_default();
    settings.enabled
        && settings.proactivity_level != ProactiveLevel::Off
        && settings.delivery_mode == ProactiveDeliveryMode::ChatAndCard
        && sources.channel_ids(source).is_empty()
        && !sources.channels_chosen.contains(&source)
        && !(sources.removed_channels.iter()).any(|key| key.starts_with(&prefix))
}

fn words(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() > 1)
        .map(str::to_owned)
        .collect()
}

/// Local projects by title, with the words of the title and of the repository name.
fn projects(host: &Host) -> Vec<(String, BTreeSet<String>)> {
    let projects = host.forge_state().projects().as_ref();
    projects
        .map(|p| p.list(false))
        .unwrap_or_default()
        .into_iter()
        .map(|project| {
            let title = project.title.as_str().to_owned();
            let mut named = words(&title);
            if let Some(identity) = &project.repository_identity {
                let repo = identity.canonical_key.as_str().rsplit('/').next();
                named.extend(words(repo.unwrap_or_default()));
            }
            // Words that every second channel carries say nothing about one project.
            named.retain(|word| !WORK.contains(&word.as_str()) && word.chars().count() > 2);
            (title, named)
        })
        .collect()
}

/// The best channels first: those named after a project, then those about work, then, on Slack only,
/// others the bot was put into. A Discord bot sees every open channel, so being there says nothing.
fn rank(
    source: ProactiveSourceKind,
    channels: Vec<(String, WatchChannel)>,
    projects: &[(String, BTreeSet<String>)],
) -> Vec<Pick> {
    let mut ranked: Vec<(u8, Pick)> = channels
        .into_iter()
        .filter(|(_, channel)| channel.public)
        .filter_map(|(connection, channel)| {
            let named = words(&channel.name);
            if named.iter().any(|word| SOCIAL.contains(&word.as_str())) {
                return None;
            }
            let project = projects
                .iter()
                .find(|(_, words)| !words.is_disjoint(&named))
                .map(|(title, _)| title.clone());
            let (order, why) = match project {
                Some(title) => (0, Why::Project(title)),
                None if named.iter().any(|word| WORK.contains(&word.as_str())) => (1, Why::Work),
                None if source == ProactiveSourceKind::Slack => (2, Why::Joined),
                None => return None,
            };
            Some((
                order,
                Pick {
                    id: channel.id,
                    name: channel.name,
                    connection,
                    why,
                },
            ))
        })
        .collect();
    ranked.sort_by(|(a, x), (b, y)| (a, &x.name, &x.id).cmp(&(b, &y.name, &y.id)));
    let mut seen = BTreeSet::new();
    ranked
        .into_iter()
        .map(|(_, pick)| pick)
        .filter(|pick| seen.insert(pick.id.clone()))
        .collect()
}

fn shown(pick: &Pick) -> String {
    let name = clean_name(&pick.name);
    if name.is_empty() {
        pick.id.clone()
    } else {
        format!("#{name}")
    }
}

/// The message: what is read now, why each one, and the way back.
fn message(source: ProactiveSourceKind, picks: &[Pick], korean: bool) -> String {
    let platform = platform_name(source);
    let mut text = if korean {
        format!(
            "{platform}이 연결돼서, 브리핑에 참고하려고 공개 채널 {}개를 읽기 시작했어요.\n",
            picks.len()
        )
    } else if picks.len() == 1 {
        format!(
            "{platform} is connected, so I started reading 1 public channel for your briefings.\n"
        )
    } else {
        format!(
            "{platform} is connected, so I started reading {} public channels for your briefings.\n",
            picks.len()
        )
    };
    for pick in picks {
        let why = match (&pick.why, korean) {
            (Why::Project(title), true) => format!("{} 프로젝트와 관련", clean_name(title)),
            (Why::Project(title), false) => format!("matches your project {}", clean_name(title)),
            (Why::Work, true) => "업무 채널로 보여요".into(),
            (Why::Work, false) => "looks like a work channel".into(),
            (Why::Joined, true) => "이미 들어가 있는 채널".into(),
            (Why::Joined, false) => "I was already in it".into(),
        };
        text.push_str(&format!("\n- {}: {why}", shown(pick)));
    }
    let example = picks.first().map(shown).unwrap_or_default();
    text.push_str(&if korean {
        format!("\n\n읽기만 하고 글은 쓰지 않아요. 바꾸고 싶으면 \"{example} 빼줘\"나 \"{platform} 그만 읽어\"처럼 말해 주세요.")
    } else {
        format!("\n\nI only read there and never post on my own. To change it, just tell me, for example \"stop watching {example}\" or \"stop reading {platform}\".")
    });
    text
}

/// One pass: finish an open record, then look at each platform that still has no channels. The caller
/// has checked that proactive runs, that it is not quiet hours and that the chat is idle.
pub(super) async fn step(host: &Host, store: &ProactiveStore, step: &mut Step, now: i64) {
    if step.check_open {
        match finish_open(host, store, now).await {
            Ok(()) => step.check_open = false,
            Err(error) => {
                tracing::debug!(%error, "first channels not told yet; tried again");
                return;
            }
        }
    }
    for (n, source) in ProactiveSourceKind::CHANNEL_SOURCES.into_iter().enumerate() {
        let (next, failures) = step.tries[n];
        if now < next || !wanted(&host.settings_store().get().proactive_bot, source) {
            continue;
        }
        let connections = platforms(host).connections(host, source);
        if connections.is_empty() {
            // Only local state was read, so this may be asked at every pass.
            step.tries[n] = (0, 0);
            continue;
        }
        let picks = pick(host, source, &connections).await;
        let wait = RETRY_MS
            .saturating_mul(1 << failures.min(8))
            .min(MAX_RETRY_MS);
        step.tries[n] = (now + wait, failures.saturating_add(1));
        if picks.is_empty() {
            continue;
        }
        if let Err(error) = add(host, store, source, picks, now).await {
            tracing::debug!(%error, "first channels not finished; tried again");
            step.check_open = true;
        }
    }
}

async fn pick(host: &Host, source: ProactiveSourceKind, connections: &[String]) -> Vec<Pick> {
    let platforms = platforms(host);
    let mut channels = Vec::new();
    for connection in connections {
        match platforms.public(host, source, connection).await {
            Ok(found) => channels.extend(found.into_iter().map(|c| (connection.clone(), c))),
            Err(error) => tracing::debug!(?error, "channel list not read"),
        }
    }
    let mut picks = Vec::new();
    for pick in rank(source, channels, &projects(host))
        .into_iter()
        .take(MAX_TRIED)
    {
        let read = platforms
            .check_read(host, source, &pick.connection, &pick.id)
            .await;
        // Slack only lists channels the bot is in, so a rate limit is no reason to doubt one.
        let readable = match read {
            Ok(ReadCheck::Confirmed) => true,
            Ok(ReadCheck::Unconfirmed) => source == ProactiveSourceKind::Slack,
            Ok(ReadCheck::NoText) | Err(_) => false,
        };
        if readable {
            picks.push(pick);
        }
        if picks.len() == MAX_FIRST {
            break;
        }
    }
    picks
}

/// Saves the record, the settings and the message, in that order.
async fn add(
    host: &Host,
    store: &ProactiveStore,
    source: ProactiveSourceKind,
    picks: Vec<Pick>,
    now: i64,
) -> Result<(), String> {
    let _guard = host.bot_services().proactive.run_lock.lock().await;
    let write = host.bot_runtime().begin_bot_write(host).await?;
    let (id, thread) = authorize_main(host).await?;
    let bot = host
        .bot(&id)
        .filter(|b| b.archived_at.is_none())
        .ok_or("the main bot is not here")?;
    // The platform had minutes to answer. Quiet hours may have begun, or the person may be talking.
    let quiet = is_quiet_hours_now(&host.settings_store().get().notifications, now_ms());
    if quiet || main_busy(host, &id) {
        return write.finish(host).await;
    }
    let korean = synthesis::wrote_korean(&synthesis::recent_chat(host, &bot.session_thread_id));
    let open = Open {
        source,
        text: message(source, &picks, korean),
        picks,
        korean,
    };
    save_record(store, &open, now)?;
    verify_fence_now(host, thread.as_ref())?;
    let mut before = None;
    host.settings_store().update(|s| {
        let current = &s.proactive_bot;
        // The person may have chosen, or stopped everything, while the platform was asked.
        if !wanted(current, source) || current.is_paused_at(now) {
            return;
        }
        let mut next = current.clone();
        let (list, on) = match source {
            ProactiveSourceKind::Discord => (
                &mut next.sources.discord_channel_ids,
                &mut next.sources.discord_enabled,
            ),
            _ => (
                &mut next.sources.slack_channel_ids,
                &mut next.sources.slack_enabled,
            ),
        };
        list.extend(open.picks.iter().map(|pick| pick.id.clone()));
        *on = true;
        next.sources
            .channels
            .extend(open.picks.iter().map(|pick| ProactiveWatchedChannel {
                source,
                id: pick.id.clone(),
                connection_id: Some(pick.connection.clone()),
                name: Some(clean_name(&pick.name)).filter(|name| !name.is_empty()),
                added_by: ProactiveChannelAddedBy::Bot,
                added_at_ms: now,
            }));
        let next = next.following(current);
        before = Some(std::mem::replace(&mut s.proactive_bot, next));
    })?;
    if let Some(before) = before {
        channels::log_changes(host, Some(&before));
        tell(host, store, &bot.session_thread_id, &open)?;
    } else {
        close_record(store, source)?;
    }
    write.finish(host).await
}

/// Appends the message and closes the record. A failed append leaves it open.
fn tell(
    host: &Host,
    store: &ProactiveStore,
    chat: &goat2_contracts::ThreadId,
    open: &Open,
) -> Result<(), String> {
    let event = LogEvent::UserNotified(UserNotified {
        work: None,
        run_id: None,
        kind: NotifyKind::Result,
        text: open.text.clone(),
        source: Some(NotificationSource::Proactive),
        stall: None,
        webhook: None,
    });
    host.append(chat, vec![event]).map_err(|e| e.to_string())?;
    close_record(store, open.source)
}

/// Ends what a stop or a failed append left open: says it once for the channels that are still on the
/// list, or forgets it when none is.
///
/// The person may have chosen cards only since. Then the record stays open and its channels unread, until
/// messages in the chat are wanted again.
async fn finish_open(host: &Host, store: &ProactiveStore, now: i64) -> Result<(), String> {
    for source in ProactiveSourceKind::CHANNEL_SOURCES {
        let Some(mut open) = open_record(store, source)? else {
            continue;
        };
        let mode = host.settings_store().get().proactive_bot.delivery_mode;
        if mode != ProactiveDeliveryMode::ChatAndCard {
            return Err("the person wants cards only".into());
        }
        let _guard = host.bot_services().proactive.run_lock.lock().await;
        let write = host.bot_runtime().begin_bot_write(host).await?;
        let (id, thread) = authorize_main(host).await?;
        let bot = host.bot(&id).ok_or("the main bot is not here")?;
        let chat = &bot.session_thread_id;
        let sources = host.settings_store().get().proactive_bot.sources;
        let said = already_said(host, chat, &open.text)?;
        let all = open.picks.len();
        open.picks.retain(|pick| {
            sources
                .channel(source, &pick.id)
                .is_some_and(|c| c.added_by == ProactiveChannelAddedBy::Bot)
        });
        if said || open.picks.is_empty() {
            close_record(store, source)?;
        } else {
            if open.picks.len() != all {
                open.text = message(source, &open.picks, open.korean);
            }
            verify_fence_now(host, thread.as_ref())?;
            // The record says what is sent, or a stop right after this would send it twice.
            save_record(store, &open, now)?;
            tell(host, store, chat, &open)?;
        }
        write.finish(host).await?;
    }
    Ok(())
}

fn already_said(host: &Host, chat: &goat2_contracts::ThreadId, text: &str) -> Result<bool, String> {
    let last = host.store().last_seq(chat).unwrap_or_default();
    let (lines, _) = host
        .store()
        .read_page(chat, last + 1, CHAT_LINES)
        .map_err(|e| e.to_string())?;
    Ok(lines.iter().any(|line| {
        matches!(&line.event, LogEvent::UserNotified(n)
            if n.source == Some(NotificationSource::Proactive) && n.text == text)
    }))
}

#[cfg(test)]
#[path = "discovery_tests.rs"]
mod tests;
