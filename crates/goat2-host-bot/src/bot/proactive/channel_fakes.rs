//! Connected Slack and Discord accounts for tests, here and in the crates above.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::ProactiveSourceKind;
use goat2_host_channels::discord_passive::DiscordPassiveMessage;
use goat2_host_channels::watch::{PageMiss, ReadCheck, WatchChannel, WatchError};
use goat2_host_core::core::Host;
use serde_json::{Value, json};

use super::channels::{Platforms, platform_name};
use crate::bot::HostBots;

/// One channel as one connection sees it.
#[derive(Debug, Clone)]
pub struct FakeChannel {
    pub source: ProactiveSourceKind,
    pub connection: &'static str,
    pub id: &'static str,
    pub name: &'static str,
    pub public: bool,
    pub found: Result<(), WatchError>,
    pub read: Result<ReadCheck, WatchError>,
    /// Texts of new messages, all from people.
    pub messages: Vec<&'static str>,
}

/// A public, readable channel without messages.
pub fn channel(
    source: ProactiveSourceKind,
    connection: &'static str,
    id: &'static str,
    name: &'static str,
) -> FakeChannel {
    FakeChannel {
        source,
        connection,
        id,
        name,
        public: true,
        found: Ok(()),
        read: Ok(ReadCheck::Confirmed),
        messages: Vec::new(),
    }
}

#[derive(Debug)]
pub struct FakePlatforms {
    channels: Mutex<Vec<FakeChannel>>,
    running: Mutex<Vec<(ProactiveSourceKind, &'static str)>>,
    asked: Mutex<Vec<String>>,
    held: tokio::sync::watch::Sender<bool>,
    /// Slack: messages a page, and pages it still lets through (None: no limit).
    page: Mutex<(usize, Option<usize>)>,
    /// The time of the newest messages, in seconds.
    since: i64,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl FakePlatforms {
    /// Puts these connections and channels in place of the host's own.
    pub fn install(
        host: &Host,
        running: &[(ProactiveSourceKind, &'static str)],
        channels: Vec<FakeChannel>,
    ) -> Arc<Self> {
        let fake = Arc::new(Self {
            channels: Mutex::new(channels),
            running: Mutex::new(running.to_vec()),
            asked: Mutex::default(),
            held: tokio::sync::watch::channel(false).0,
            page: Mutex::new((30, None)),
            since: chrono::Utc::now().timestamp(),
        });
        host.bot_services().proactive.platforms.set(fake.clone());
        fake
    }

    /// Every question so far, such as `find Slack team-a C0ENG`.
    pub fn asked(&self) -> Vec<String> {
        lock(&self.asked).clone()
    }

    pub fn change(&self, change: impl FnOnce(&mut Vec<FakeChannel>)) {
        change(&mut lock(&self.channels));
    }

    pub fn run_only(&self, running: &[(ProactiveSourceKind, &'static str)]) {
        *lock(&self.running) = running.to_vec();
    }

    /// While held, lookups wait.
    pub fn hold(&self, on: bool) {
        self.held.send_replace(on);
    }

    /// Slack answers with short pages and lets only so many through.
    pub fn limit(&self, page_size: usize, pages: usize) {
        *lock(&self.page) = (page_size, Some(pages));
    }

    async fn ask(
        &self,
        what: &str,
        source: ProactiveSourceKind,
        connection: &str,
        id: &str,
    ) -> Result<FakeChannel, WatchError> {
        lock(&self.asked).push(format!(
            "{what} {} {connection} {id}",
            platform_name(source)
        ));
        let mut held = self.held.subscribe();
        let _ = held.wait_for(|held| !held).await;
        lock(&self.channels)
            .iter()
            .find(|c| c.source == source && c.connection == connection && c.id == id)
            .cloned()
            .ok_or(WatchError::NotFound)
    }
}

fn described(channel: &FakeChannel) -> WatchChannel {
    WatchChannel {
        id: channel.id.into(),
        name: channel.name.into(),
        public: channel.public,
    }
}

#[async_trait]
impl Platforms for FakePlatforms {
    fn connections(&self, _: &Host, source: ProactiveSourceKind) -> Vec<String> {
        lock(&self.running)
            .iter()
            .filter(|(s, _)| *s == source)
            .map(|(_, id)| (*id).to_owned())
            .collect()
    }

    async fn find(
        &self,
        _: &Host,
        source: ProactiveSourceKind,
        connection: &str,
        id: &str,
    ) -> Result<WatchChannel, WatchError> {
        let channel = self.ask("find", source, connection, id).await?;
        channel.found.clone().map(|()| described(&channel))
    }

    async fn check_read(
        &self,
        _: &Host,
        source: ProactiveSourceKind,
        connection: &str,
        id: &str,
    ) -> Result<ReadCheck, WatchError> {
        self.ask("check", source, connection, id).await?.read
    }

    async fn public(
        &self,
        _: &Host,
        source: ProactiveSourceKind,
        connection: &str,
    ) -> Result<Vec<WatchChannel>, WatchError> {
        let channels = lock(&self.channels);
        Ok(channels
            .iter()
            .filter(|c| c.source == source && c.connection == connection && c.public)
            .map(described)
            .collect())
    }

    /// Newest first and page by page, between `oldest` and `latest`, as Slack does.
    async fn slack_page(
        &self,
        _: &Host,
        connection: &str,
        params: Value,
    ) -> Result<Value, PageMiss> {
        let id = params["channelId"].as_str().unwrap_or_default();
        let source = ProactiveSourceKind::Slack;
        let channel = self.ask("read", source, connection, id).await;
        let channel = channel.map_err(|_| PageMiss::Refused)?;
        channel.read.clone().map_err(|_| PageMiss::Refused)?;
        let size = {
            let mut page = lock(&self.page);
            match &mut page.1 {
                Some(0) => return Err(PageMiss::Later),
                Some(left) => *left -= 1,
                None => {}
            }
            page.0
        };
        let since = self.since;
        let bound = |name: &str| params[name].as_str().map(str::to_owned);
        let below = bound("cursor").or_else(|| bound("latest"));
        let mut found: Vec<(String, &str)> = channel
            .messages
            .iter()
            .enumerate()
            .map(|(n, text)| (format!("{since}.{n:06}"), *text))
            .filter(|(ts, _)| bound("oldest").is_none_or(|oldest| *ts > oldest))
            .filter(|(ts, _)| below.as_ref().is_none_or(|below| ts < below))
            .collect();
        found.reverse();
        let more = found.len() > size;
        found.truncate(size);
        let next = found.last().filter(|_| more).map(|(ts, _)| ts.clone());
        let messages: Vec<Value> = found
            .iter()
            .map(|(ts, text)| json!({ "ts": ts, "user": "U0ANN", "text": text }))
            .collect();
        Ok(json!({ "messages": messages, "hasMore": more, "nextCursor": next }))
    }

    async fn discord_messages(
        &self,
        _: &Host,
        connection: &str,
        id: &str,
        after: Option<&str>,
        _: u8,
    ) -> Option<Vec<DiscordPassiveMessage>> {
        let source = ProactiveSourceKind::Discord;
        let channel = self.ask("read", source, connection, id).await.ok()?;
        channel.read.clone().ok()?;
        let from: u64 = after.and_then(|a| a.parse().ok()).unwrap_or_default();
        let messages = channel.messages.iter().zip(1..);
        Some(
            messages
                .map(|(text, n)| DiscordPassiveMessage {
                    id: (from + n).to_string(),
                    channel_id: id.into(),
                    author_id: "9".into(),
                    author_username: "ann".into(),
                    author_is_bot: false,
                    content: (*text).into(),
                    timestamp: chrono::Utc::now().to_rfc3339(),
                    referenced_message_id: None,
                    mentions_user_ids: Vec::new(),
                })
                .collect(),
        )
    }
}
