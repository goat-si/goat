// Parity-Pair: packages/goat2-client/src/cardSync.ts
//! Where launcher threads live, over the held cards: `makeLauncherOwnerIndex` in `packages/goat2-client/src/cardSync.ts`.
//!
//! The TypeScript index builds itself from the live card map on its first question and is then kept by `add` /
//! `remove` right after each map write; this one is kept from the start, which answers every question the same.

use super::card::CardKey;
use super::remote_id::{js_trim, trimmed_non_empty};
use std::collections::{BTreeMap, BTreeSet};

/// The environment id a launch names for "the host that wrote this card".
pub const LOCAL_LAUNCHER_ENVIRONMENT_ID: &str = "goat2-local";

/// The machine holding a launcher thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    /// The host this client is connected to (TypeScript `null`).
    Host,
    /// A remote machine, by node id.
    Node(String),
    /// Unknown: the thread id is held on more than one machine, or on none (TypeScript `undefined`).
    Unknown,
}

impl Owner {
    /// The owner as a parent machine: `Some(None)` for the host, `None` when unknown.
    pub(crate) fn node(&self) -> Option<Option<&str>> {
        match self {
            Self::Host => Some(None),
            Self::Node(node) => Some(Some(node)),
            Self::Unknown => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LauncherOwners {
    host_node_id: Option<String>,
    environment_id: Option<String>,
    cards_by_node: BTreeMap<String, u64>,
    local_ids: BTreeSet<String>,
    remote_holders: BTreeMap<String, BTreeSet<String>>,
}

impl LauncherOwners {
    pub(crate) fn new(host_node_id: Option<String>, environment_id: Option<String>) -> Self {
        Self {
            host_node_id,
            environment_id,
            ..Self::default()
        }
    }

    /// Builds the index over `cards`, as the TypeScript index does on its first question.
    pub(crate) fn over<'a>(
        host_node_id: Option<String>,
        environment_id: Option<String>,
        cards: impl IntoIterator<Item = &'a CardKey>,
    ) -> Self {
        let mut owners = Self::new(host_node_id, environment_id);
        for key in cards {
            owners.add(key);
        }
        owners
    }

    pub(crate) fn set_environment_id(&mut self, environment_id: Option<String>) {
        self.environment_id = environment_id;
    }

    /// A card the indexed map now holds.
    pub(crate) fn add(&mut self, key: &CardKey) {
        let Some(node) = &key.node_id else {
            self.local_ids.insert(key.thread_id.clone());
            return;
        };
        *self.cards_by_node.entry(node.clone()).or_default() += 1;
        self.remote_holders
            .entry(key.thread_id.clone())
            .or_default()
            .insert(node.clone());
    }

    /// A card the indexed map no longer holds.
    pub(crate) fn remove(&mut self, key: &CardKey) {
        let Some(node) = &key.node_id else {
            self.local_ids.remove(&key.thread_id);
            return;
        };
        if let Some(count) = self.cards_by_node.get_mut(node) {
            *count -= 1;
            if *count == 0 {
                self.cards_by_node.remove(node);
            }
        }
        if let Some(holders) = self.remote_holders.get_mut(&key.thread_id) {
            holders.remove(node);
            if holders.is_empty() {
                self.remote_holders.remove(&key.thread_id);
            }
        }
    }

    /// `ownerOf(ref, child)`: no launcher machine -> the child's machine; this host's names -> the host; a machine whose
    /// cards are held -> that machine; else the one machine holding the launcher id (the host when only it does), and
    /// unknown when several do or none.
    pub(crate) fn owner_of(
        &self,
        launcher_thread_id: &str,
        launcher_environment_id: Option<&str>,
        child_node_id: Option<&str>,
    ) -> Owner {
        let Some(env) = trimmed_non_empty(launcher_environment_id) else {
            return child_node_id.map_or(Owner::Host, |node| Owner::Node(node.to_owned()));
        };
        if env == LOCAL_LAUNCHER_ENVIRONMENT_ID
            || self.host_node_id.as_deref() == Some(env)
            || self.environment_id.as_deref() == Some(env)
        {
            return Owner::Host;
        }
        if self.cards_by_node.contains_key(env) {
            return Owner::Node(env.to_owned());
        }
        let held_here = self.local_ids.contains(launcher_thread_id);
        match self.remote_holders.get(launcher_thread_id) {
            None if held_here => Owner::Host,
            None => Owner::Unknown,
            Some(holders) if holders.len() > 1 || held_here => Owner::Unknown,
            Some(holders) => holders
                .first()
                .map_or(Owner::Unknown, |node| Owner::Node(node.clone())),
        }
    }
}

/// `environmentId?.trim() || undefined`.
pub(crate) fn normalize_environment_id(environment_id: Option<&str>) -> Option<String> {
    environment_id
        .map(js_trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}
