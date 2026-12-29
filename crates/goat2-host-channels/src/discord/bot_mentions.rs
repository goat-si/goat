use std::{collections::BTreeMap, sync::Mutex};

pub(super) fn question<'a>(text: &'a str, receiver: &str) -> Option<&'a str> {
    let (mention, body) = text.trim().split_once(char::is_whitespace)?;
    let id = mention.strip_prefix("<@")?.strip_suffix('>')?;
    let body = body.trim();
    (id.strip_prefix('!').unwrap_or(id) == receiver
        && !receiver.is_empty()
        && !body.is_empty()
        && !body.starts_with(['/', '!', '>']))
    .then_some(body)
}

#[derive(Default)]
pub(super) struct Policy {
    channels: BTreeMap<(String, String), Channel>,
}

#[derive(Default)]
struct Channel {
    last: Option<u64>,
    sequence: u64,
    pending: bool,
    last_bot: u64,
    last_human: u64,
    senders: BTreeMap<String, u64>,
}

impl Policy {
    pub(super) fn from_config(config: &str) -> Self {
        let mut policy = Self::default();
        for entry in config.split(',') {
            let fields: Vec<_> = entry.trim().split(':').collect();
            let [connection, channel, sender] = fields.as_slice() else {
                continue;
            };
            if connection.is_empty()
                || ![channel, sender]
                    .iter()
                    .all(|id| id.parse::<u64>().is_ok_and(|n| n > 0))
            {
                continue;
            }
            policy
                .channels
                .entry((connection.to_string(), channel.to_string()))
                .or_default()
                .senders
                .insert(sender.to_string(), 0);
        }
        policy
    }
}

pub(crate) struct Reservation<'a> {
    policy: &'a Mutex<Policy>,
    key: (String, String),
    sender: Option<String>,
    sequence: u64,
    now: u64,
}

impl<'a> Reservation<'a> {
    pub(super) fn reserve(
        policy: &'a Mutex<Policy>,
        connection: &str,
        channel: &str,
        bot: Option<&str>,
        now: u64,
    ) -> Result<Option<Self>, ()> {
        let key = (connection.to_owned(), channel.to_owned());
        let mut locked = policy.lock().map_err(|_| ())?;
        let Some(state) = locked.channels.get_mut(&key) else {
            return bot.is_none().then_some(None).ok_or(());
        };
        if let Some(sender) = bot {
            if state.pending
                || state.last_bot > state.last_human
                || now < *state.senders.get(sender).ok_or(())?
                || state.last.is_some_and(|t| now.saturating_sub(t) < 30_000)
            {
                return Err(());
            }
            state.pending = true;
        }
        state.sequence += 1;
        Ok(Some(Self {
            policy,
            key,
            sender: bot.map(str::to_owned),
            sequence: state.sequence,
            now,
        }))
    }

    pub(crate) fn commit(mut self) {
        let mut locked = self.policy.lock().unwrap_or_else(|e| e.into_inner());
        let state = locked
            .channels
            .get_mut(&self.key)
            .expect("configured channel");
        // Admission order decides whether a human came after this bot, even when delivery finishes out of order.
        if let Some(sender) = self.sender.take() {
            state.pending = false;
            state.last_bot = self.sequence;
            state.last = Some(self.now);
            state
                .senders
                .insert(sender, self.now.saturating_add(60_000));
        } else {
            state.last_human = state.last_human.max(self.sequence);
        }
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if self.sender.is_some() {
            let mut locked = self.policy.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(state) = locked.channels.get_mut(&self.key) {
                state.pending = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_questions_only() {
        assert_eq!(
            question("<@!12> what changed?", "12"),
            Some("what changed?")
        );
        for text in [
            "reply",
            "> <@12> hi",
            "<@&12> hi",
            "<@13> hi",
            "<@12> /approve",
            "<@12>",
        ] {
            assert_eq!(question(text, "12"), None);
        }
    }
    fn admit(p: &Mutex<Policy>, c: &str, ch: &str, bot: Option<&str>, now: u64) -> bool {
        let Ok(turn) = Reservation::reserve(p, c, ch, bot, now) else {
            return false;
        };
        if let Some(turn) = turn {
            turn.commit();
        }
        true
    }

    #[test]
    fn concurrent_duplicate_cancellation_and_human_reset() {
        let p = Mutex::new(Policy::from_config("c:1:2,c:1:3"));
        let reserve = |bot, now| {
            Reservation::reserve(&p, "c", "1", bot, now)
                .unwrap()
                .unwrap()
        };
        let old_human = reserve(None, 0);
        let pending = reserve(Some("2"), 1);
        std::thread::scope(|scope| {
            scope.spawn(|| assert!(!admit(&p, "c", "1", Some("2"), 1)));
        });
        drop(pending);
        reserve(Some("2"), 2).commit();
        old_human.commit();
        assert!(!admit(&p, "c", "1", Some("3"), 70_000));
        reserve(None, 70_001).commit();
        let pending = reserve(Some("3"), 70_002);
        reserve(None, 70_003).commit();
        pending.commit();
        assert!(admit(&p, "c", "1", Some("2"), 110_000));
    }

    #[test]
    fn channel_budget_and_human_reset() {
        let p = Mutex::new(Policy::from_config("c:1:2,c:1:3"));
        assert!(!admit(
            &Mutex::new(Policy::default()),
            "c",
            "1",
            Some("2"),
            0
        ));
        assert!(!admit(&p, "d", "1", Some("2"), 0));
        assert!(!admit(&p, "c", "4", Some("2"), 0));
        assert!(!admit(&p, "c", "1", Some("4"), 0));
        assert!(admit(&p, "c", "1", Some("2"), 0));
        assert!(admit(&p, "c", "1", None, 1));
        assert!(!admit(&p, "c", "1", Some("3"), 2));
        assert!(!admit(&p, "c", "1", Some("2"), 31_000));
        assert!(admit(&p, "c", "1", Some("3"), 31_000));
        assert!(!admit(&p, "c", "1", Some("2"), 900_000));
    }
}
