use crate::{BoardError, BoardResult, limits::*};
use goat2_contracts::{BoardEventId, BoardEventKind, BoardMemberId, BoardPrincipal};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoopGuard {
    roots: Vec<Root>,
    pairs: Vec<Pair>,
    rates: Vec<Rate>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Root {
    id: BoardEventId,
    authors: Vec<BoardMemberId>,
    at: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pair {
    root: BoardEventId,
    author: BoardMemberId,
    recipient: BoardMemberId,
    at: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rate {
    author: BoardMemberId,
    posts: Vec<u64>,
    blocked_until: u64,
}
pub struct HopCheck<'a> {
    pub author: &'a BoardPrincipal,
    pub author_is_owner: bool,
    pub to: &'a [BoardMemberId],
    pub root_event_id: &'a BoardEventId,
    pub reply_to: Option<ReplyParent<'a>>,
    pub now_ms: u64,
}
pub struct ReplyParent<'a> {
    pub hop: u32,
    pub kind: &'a BoardEventKind,
    pub author: &'a BoardPrincipal,
}
impl LoopGuard {
    pub fn check(&self, c: &HopCheck<'_>) -> BoardResult<u32> {
        let BoardPrincipal::Member { member_id } = c.author else {
            return Ok(0);
        };
        if c.reply_to
            .as_ref()
            .is_some_and(|p| *p.kind == BoardEventKind::System)
        {
            return Err(BoardError::Forbidden(
                "cannot reply to a system event".into(),
            ));
        }
        let hop = c.reply_to.as_ref().map_or(0, |p| p.hop.saturating_add(1));
        if hop > MAX_AUTO_HOPS {
            return Err(BoardError::HopLimit {
                hop,
                max: MAX_AUTO_HOPS,
            });
        }
        if !c.author_is_owner
            && let Some(root) = self.roots.iter().find(|r| &r.id == c.root_event_id)
            && let Some(i) = root.authors.iter().rposition(|a| a == member_id)
            && root.authors[i + 1..].iter().any(|a| a != member_id)
        {
            return Err(BoardError::LoopDetected);
        }
        if let Some(rate) = self.rates.iter().find(|r| &r.author == member_id) {
            if c.now_ms < rate.blocked_until {
                return Err(BoardError::RateLimited {
                    retry_after_ms: rate.blocked_until - c.now_ms,
                });
            }
            if rate
                .posts
                .iter()
                .filter(|&&t| c.now_ms.saturating_sub(t) < RATE_WINDOW_MS)
                .count()
                >= RATE_MAX_EVENTS
            {
                return Err(BoardError::RateLimited {
                    retry_after_ms: RATE_PENALTY_MS,
                });
            }
        }
        for recipient in c.to {
            if let Some(pair) = self.pairs.iter().find(|p| {
                &p.root == c.root_event_id && &p.author == member_id && &p.recipient == recipient
            }) {
                let elapsed = c.now_ms.saturating_sub(pair.at);
                if elapsed < PAIR_COOLDOWN_MS {
                    return Err(BoardError::Cooldown {
                        retry_after_ms: PAIR_COOLDOWN_MS - elapsed,
                    });
                }
            }
        }
        Ok(hop)
    }
    /// Call after a rate-limit rejection to persist the penalty; do not extend an existing penalty.
    pub fn note_rate_trip(&mut self, author: &BoardPrincipal, now_ms: u64) {
        if let BoardPrincipal::Member { member_id } = author
            && let Some(rate) = self.rates.iter_mut().find(|r| &r.author == member_id)
            && now_ms >= rate.blocked_until
        {
            rate.blocked_until = now_ms.saturating_add(RATE_PENALTY_MS);
        }
    }
    pub fn record(&mut self, c: &HopCheck<'_>, _hop: u32) {
        self.prune(c.now_ms);
        match c.author {
            BoardPrincipal::Person => {
                self.roots.retain(|r| &r.id != c.root_event_id);
            }
            BoardPrincipal::System => (),
            BoardPrincipal::Member { member_id } => {
                if c.author_is_owner
                    && let Some(root) = self.roots.iter_mut().find(|r| &r.id == c.root_event_id)
                {
                    root.at = c.now_ms;
                }
                if !c.author_is_owner {
                    if !self.roots.iter().any(|r| &r.id == c.root_event_id) {
                        self.roots.push(Root {
                            id: c.root_event_id.clone(),
                            authors: vec![],
                            at: c.now_ms,
                        });
                    }
                    let root = self
                        .roots
                        .iter_mut()
                        .find(|r| &r.id == c.root_event_id)
                        .expect("root inserted");
                    root.authors.push(member_id.clone());
                    if root.authors.len() > 64 {
                        root.authors.remove(0);
                    }
                    root.at = c.now_ms;
                }
                for recipient in c.to {
                    self.pairs.retain(|p| {
                        !(&p.root == c.root_event_id
                            && &p.author == member_id
                            && &p.recipient == recipient)
                    });
                    self.pairs.push(Pair {
                        root: c.root_event_id.clone(),
                        author: member_id.clone(),
                        recipient: recipient.clone(),
                        at: c.now_ms,
                    });
                }
                if !self.rates.iter().any(|r| &r.author == member_id) {
                    self.rates.push(Rate {
                        author: member_id.clone(),
                        posts: vec![],
                        blocked_until: 0,
                    });
                }
                self.rates
                    .iter_mut()
                    .find(|r| &r.author == member_id)
                    .expect("rate inserted")
                    .posts
                    .push(c.now_ms);
            }
        }
    }
    pub fn prune(&mut self, now_ms: u64) {
        self.roots
            .retain(|r| now_ms.saturating_sub(r.at) < RATE_PENALTY_MS);
        self.pairs
            .retain(|p| now_ms.saturating_sub(p.at) < PAIR_COOLDOWN_MS);
        for rate in &mut self.rates {
            rate.posts
                .retain(|&t| now_ms.saturating_sub(t) < RATE_WINDOW_MS);
        }
        self.rates
            .retain(|r| !r.posts.is_empty() || now_ms < r.blocked_until);
    }
}
