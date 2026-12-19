//! Which threads each GOAT Bot follows, and which bots follow each thread: followedByBot and followersByThread.
//!
//! The rows are `ChannelFollowedThread` (`packages/contracts/src/channelGateway.ts`), as `channel.listFollowedThreads` and
//! `channel.listBotThreads` return them per bot; a thread is named by its environment id and thread id. These indexes are
//! kept apart from the child-card lists: a card change never tells a follow key, and a follow change never tells a child
//! list.

use std::collections::{BTreeMap, BTreeSet};

/// A thread a bot follows, by the environment that holds it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FollowedThreadKey {
    pub environment_id: String,
    pub thread_id: String,
}

/// One followed thread of one bot (`ChannelFollowedThread`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowedThread {
    pub environment_id: String,
    pub thread_id: String,
    pub task_id: String,
    pub done_means: Option<String>,
    pub status: Option<String>,
    pub pull_request: Option<String>,
}

impl FollowedThread {
    pub fn key(&self) -> FollowedThreadKey {
        FollowedThreadKey {
            environment_id: self.environment_id.clone(),
            thread_id: self.thread_id.clone(),
        }
    }
}

/// What a follow change told: bots whose followed list changed, threads whose followers changed.
#[derive(Debug, Default)]
pub(crate) struct FollowTold {
    pub(crate) bots: BTreeSet<String>,
    pub(crate) threads: BTreeSet<FollowedThreadKey>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Follows {
    /// followedByBot: each bot's followed threads, in the order the host listed them.
    by_bot: BTreeMap<String, Vec<FollowedThread>>,
    /// followersByThread: the bots following each thread.
    followers: BTreeMap<FollowedThreadKey, BTreeSet<String>>,
}

impl Follows {
    /// Releases the spare capacity of every bot's followed list.
    pub(crate) fn shrink_to_fit(&mut self) {
        for rows in self.by_bot.values_mut() {
            rows.shrink_to_fit();
        }
    }

    /// Sets one bot's whole followed list, every row in the host's order (one thread may be followed for two tasks). A
    /// list equal to the held one tells nothing; otherwise the bot is told, and every thread whose rows of this bot
    /// changed (followed, unfollowed, or a row's task, status, pull request or done-when changed).
    pub(crate) fn replace(
        &mut self,
        bot_id: &str,
        rows: Vec<FollowedThread>,
        told: &mut FollowTold,
    ) {
        let held = self
            .by_bot
            .get(bot_id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if held == rows.as_slice() {
            return;
        }
        let by_thread = |rows: &[FollowedThread]| {
            let mut groups: BTreeMap<FollowedThreadKey, Vec<FollowedThread>> = BTreeMap::new();
            for row in rows {
                groups.entry(row.key()).or_default().push(row.clone());
            }
            groups
        };
        let before = by_thread(held);
        let after = by_thread(&rows);
        for (thread, rows_before) in &before {
            match after.get(thread) {
                Some(rows_after) if rows_after == rows_before => {}
                Some(_) => {
                    told.threads.insert(thread.clone());
                }
                None => {
                    if let Some(bots) = self.followers.get_mut(thread) {
                        bots.remove(bot_id);
                        if bots.is_empty() {
                            self.followers.remove(thread);
                        }
                    }
                    told.threads.insert(thread.clone());
                }
            }
        }
        for thread in after.keys().filter(|thread| !before.contains_key(*thread)) {
            self.followers
                .entry(thread.clone())
                .or_default()
                .insert(bot_id.to_owned());
            told.threads.insert(thread.clone());
        }
        if rows.is_empty() {
            self.by_bot.remove(bot_id);
        } else {
            self.by_bot.insert(bot_id.to_owned(), rows);
        }
        told.bots.insert(bot_id.to_owned());
    }

    /// The bot follows `row`'s thread for `row`'s task: every held row for the same thread and task takes the new fields
    /// in its place; with none, the row goes last.
    pub(crate) fn follow(&mut self, bot_id: &str, row: FollowedThread, told: &mut FollowTold) {
        let mut rows = self.by_bot.get(bot_id).cloned().unwrap_or_default();
        let mut found = false;
        for held in rows
            .iter_mut()
            .filter(|held| held.key() == row.key() && held.task_id == row.task_id)
        {
            *held = row.clone();
            found = true;
        }
        if !found {
            rows.push(row);
        }
        self.replace(bot_id, rows, told);
    }

    /// The bot stops following a thread, for every task (`channel.stopFollowingThread` names no task).
    pub(crate) fn unfollow(
        &mut self,
        bot_id: &str,
        thread: &FollowedThreadKey,
        told: &mut FollowTold,
    ) {
        let Some(held) = self.by_bot.get(bot_id) else {
            return;
        };
        let rows: Vec<FollowedThread> = held
            .iter()
            .filter(|row| &row.key() != thread)
            .cloned()
            .collect();
        self.replace(bot_id, rows, told);
    }

    /// Forgets every follow (an account switch): every held bot and followed thread is told.
    pub(crate) fn clear(&mut self, told: &mut FollowTold) {
        told.bots
            .extend(std::mem::take(&mut self.by_bot).into_keys());
        told.threads
            .extend(std::mem::take(&mut self.followers).into_keys());
    }

    pub(crate) fn followed_by(&self, bot_id: &str) -> Vec<FollowedThread> {
        self.by_bot.get(bot_id).cloned().unwrap_or_default()
    }

    pub(crate) fn followers_of(&self, thread: &FollowedThreadKey) -> Vec<String> {
        self.followers
            .get(thread)
            .map(|bots| bots.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Held bots and followed rows.
    pub(crate) fn sizes(&self) -> (u64, u64, u64, u64) {
        let rows = self.by_bot.values().map(|rows| rows.len() as u64).sum();
        let follows = self.followers.values().map(|bots| bots.len() as u64).sum();
        (
            self.by_bot.len() as u64,
            rows,
            self.followers.len() as u64,
            follows,
        )
    }
}
