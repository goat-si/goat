use std::collections::BTreeMap;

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
    waiting: bool,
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

    pub(super) fn admit(
        &mut self,
        connection: &str,
        channel: &str,
        bot: Option<&str>,
        now: u64,
    ) -> bool {
        let Some(state) = self
            .channels
            .get_mut(&(connection.to_owned(), channel.to_owned()))
        else {
            return bot.is_none();
        };
        let Some(sender) = bot else {
            state.waiting = false;
            return true;
        };
        let Some(next) = state.senders.get_mut(sender) else {
            return false;
        };
        if state.waiting
            || now < *next
            || state.last.is_some_and(|t| now.saturating_sub(t) < 30_000)
        {
            return false;
        }
        state.waiting = true;
        state.last = Some(now);
        *next = now.saturating_add(60_000);
        true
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
    #[test]
    fn channel_budget_and_human_reset() {
        let mut p = Policy::from_config("c:1:2,c:1:3");
        assert!(!Policy::default().admit("c", "1", Some("2"), 0));
        assert!(!p.admit("d", "1", Some("2"), 0));
        assert!(!p.admit("c", "4", Some("2"), 0));
        assert!(!p.admit("c", "1", Some("4"), 0));
        assert!(p.admit("c", "1", Some("2"), 0));
        assert!(p.admit("c", "1", None, 1));
        assert!(!p.admit("c", "1", Some("3"), 2));
        assert!(!p.admit("c", "1", Some("2"), 31_000));
        assert!(p.admit("c", "1", Some("3"), 31_000));
        assert!(!p.admit("c", "1", Some("2"), 900_000));
    }
}
