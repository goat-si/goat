//! Open native Slack streams of one connection (`apps/engine-helper/src/slack/streams.ts`): when
//! Slack will close each one (10 minutes) and its content mode (markdown text or chunks, which one
//! stream cannot mix). Times are wall-clock epoch milliseconds passed in by the caller.

use std::collections::VecDeque;

use super::agent_api::SLACK_STREAM_MAX_LIFETIME_MS;

/// `SlackStreamMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamMode {
    Markdown,
    Chunks,
}

/// `SlackStreamCheck`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamCheck {
    /// Started before this runtime knew it (a restart in between): Slack judges.
    Unknown,
    Open {
        expires_at_ms: u64,
    },
    Expired {
        expires_at_ms: u64,
    },
    ModeMismatch {
        mode: StreamMode,
    },
}

#[derive(Debug, Clone)]
struct OpenStream {
    key: String,
    started_at_ms: u64,
    mode: Option<StreamMode>,
}

const DEFAULT_MAX_OPEN_STREAMS: usize = 256;

/// `SlackStreamRegistry` (insertion-ordered; the oldest entry goes first past the cap).
#[derive(Debug)]
pub struct StreamRegistry {
    lifetime_ms: u64,
    max_entries: usize,
    streams: VecDeque<OpenStream>,
}

impl Default for StreamRegistry {
    fn default() -> Self {
        Self::new(SLACK_STREAM_MAX_LIFETIME_MS, DEFAULT_MAX_OPEN_STREAMS)
    }
}

fn key(channel: &str, ts: &str) -> String {
    format!("{channel}:{ts}")
}

impl StreamRegistry {
    pub fn new(lifetime_ms: u64, max_entries: usize) -> Self {
        Self {
            lifetime_ms,
            max_entries: max_entries.max(1),
            streams: VecDeque::new(),
        }
    }

    fn find(&self, channel: &str, ts: &str) -> Option<&OpenStream> {
        let k = key(channel, ts);
        self.streams.iter().find(|s| s.key == k)
    }

    /// Records a started stream; returns when Slack will have closed it.
    pub fn open(&mut self, channel: &str, ts: &str, mode: Option<StreamMode>, now_ms: u64) -> u64 {
        // Expired entries stay one extra lifetime so a late append still hears "expired".
        let lifetime = self.lifetime_ms;
        self.streams
            .retain(|s| now_ms < s.started_at_ms.saturating_add(lifetime.saturating_mul(2)));
        let k = key(channel, ts);
        self.streams.retain(|s| s.key != k);
        self.streams.push_back(OpenStream {
            key: k,
            started_at_ms: now_ms,
            mode,
        });
        while self.streams.len() > self.max_entries {
            self.streams.pop_front();
        }
        now_ms.saturating_add(self.lifetime_ms)
    }

    /// Checks an append before it is sent; changes nothing.
    pub fn check(&self, channel: &str, ts: &str, mode: StreamMode, now_ms: u64) -> StreamCheck {
        let Some(entry) = self.find(channel, ts) else {
            return StreamCheck::Unknown;
        };
        let expires_at_ms = entry.started_at_ms.saturating_add(self.lifetime_ms);
        if now_ms >= expires_at_ms {
            return StreamCheck::Expired { expires_at_ms };
        }
        match entry.mode {
            Some(current) if current != mode => StreamCheck::ModeMismatch { mode: current },
            _ => StreamCheck::Open { expires_at_ms },
        }
    }

    /// Records the content mode once Slack accepted an append in it.
    pub fn commit_mode(&mut self, channel: &str, ts: &str, mode: StreamMode) {
        let k = key(channel, ts);
        if let Some(entry) = self.streams.iter_mut().find(|s| s.key == k)
            && entry.mode.is_none()
        {
            entry.mode = Some(mode);
        }
    }

    /// Whether a known stream has outlived Slack's limit (false when unknown).
    pub fn is_expired(&self, channel: &str, ts: &str, now_ms: u64) -> bool {
        self.find(channel, ts)
            .is_some_and(|e| now_ms >= e.started_at_ms.saturating_add(self.lifetime_ms))
    }

    /// Forgets a stream once Slack stopped it.
    pub fn close(&mut self, channel: &str, ts: &str) {
        let k = key(channel, ts);
        self.streams.retain(|s| s.key != k);
    }

    pub fn len(&self) -> usize {
        self.streams.len()
    }

    pub fn is_empty(&self) -> bool {
        self.streams.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_expire_after_ten_minutes_and_keep_their_mode() {
        let mut registry = StreamRegistry::default();
        let expires = registry.open("C1", "1.1", None, 1_000);
        assert_eq!(expires, 1_000 + SLACK_STREAM_MAX_LIFETIME_MS);
        assert_eq!(
            registry.check("C1", "1.1", StreamMode::Markdown, 2_000),
            StreamCheck::Open {
                expires_at_ms: expires
            }
        );
        registry.commit_mode("C1", "1.1", StreamMode::Markdown);
        assert_eq!(
            registry.check("C1", "1.1", StreamMode::Chunks, 2_000),
            StreamCheck::ModeMismatch {
                mode: StreamMode::Markdown
            }
        );
        assert_eq!(
            registry.check("C1", "1.1", StreamMode::Markdown, expires),
            StreamCheck::Expired {
                expires_at_ms: expires
            }
        );
        assert!(registry.is_expired("C1", "1.1", expires));
        assert_eq!(
            registry.check("C9", "1.1", StreamMode::Markdown, 0),
            StreamCheck::Unknown
        );
        registry.close("C1", "1.1");
        assert!(registry.is_empty());
    }

    #[test]
    fn the_registry_is_bounded_and_prunes_old_streams() {
        let mut registry = StreamRegistry::new(10, 2);
        registry.open("C1", "1.1", None, 0);
        registry.open("C1", "1.2", None, 0);
        registry.open("C1", "1.3", None, 0);
        assert_eq!(registry.len(), 2);
        assert_eq!(
            registry.check("C1", "1.1", StreamMode::Markdown, 1),
            StreamCheck::Unknown
        );
        registry.open("C2", "2.1", None, 20);
        assert_eq!(registry.len(), 1, "entries past two lifetimes are pruned");
    }
}
