//! push/1 launch fold on one cards subscription (`subscribe_cards.options.foldLaunched`; lane
//! goat2_perf_host_push). Which launched threads fold under their launcher, which of their changes
//! the client is not sent ([goat2_contracts::ROUTINE_CARD_FIELDS]), and each launcher's
//! `launch_fold` summary. Pure: the cards task feeds it every card it answers or relays.
//!
//! GOAT 1: a launched thread folds under its launcher's row (`foldsUnderLauncherRow`,
//! launchFold.ts @ 916b5ccc1b2: `launch` kind, not `delegate_task` unless on another machine,
//! not a subagent, not pinned), and a group's dots read each thread's state (`ownLaunchLift` /
//! `launchStateOfLift`, threadLaunchState.ts:36-107). GOAT 1 also unfolds live work under a snoozed
//! launcher and unsettled work under a settled one; here a snoozed or settled launcher folds
//! nothing, so a thread that could show its own row always gets every frame.

use std::collections::{BTreeSet, HashMap, HashSet};

use goat2_contracts::{
    CardKey as WireKey, LAUNCH_FOLD_DOTS_MAX, LaunchDot, LaunchDotState, LaunchFoldSummary,
    LaunchLineageKind, LaunchLineageVia, ThreadCard, ThreadId, ThreadStatus,
};

use super::push::{CardKey, key_of};

/// What the subscription knows of one card.
struct Entry {
    /// The launcher this card folds under, when it is a foldable launched thread.
    launcher: Option<CardKey>,
    /// As a launcher: snoozed or settled, so nothing folds under it.
    unfolds_children: bool,
    /// A foldable launched thread: the version the client holds (None: not known, e.g. a card a
    /// resumed subscription's answer did not send, so its next change goes out), a newer one not
    /// sent, and the newest one seen (sent on opening when the client's version is not known).
    last_sent: Option<ThreadCard>,
    withheld: Option<ThreadCard>,
    latest: Option<ThreadCard>,
    state: LaunchDotState,
    unread: bool,
    created_at: Option<String>,
}

/// Whether a card frame goes out.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Send,
    Withhold,
}

pub(super) struct LaunchFolds {
    /// This host's node id: a launch record naming it points at a local thread.
    this_node: Option<String>,
    open: HashSet<CardKey>,
    cards: HashMap<CardKey, Entry>,
    children: HashMap<CardKey, BTreeSet<CardKey>>,
    /// The summary last sent per launcher (absent: none sent, or sent without one).
    sent: HashMap<CardKey, LaunchFoldSummary>,
    dirty: BTreeSet<CardKey>,
    /// A launcher changed whether it folds (snoozed, settled, removed) or an answer started over:
    /// threads that stop being folded may hold versions the client lacks ([LaunchFolds::release]).
    release_pending: bool,
}

pub(super) fn from_wire(key: &WireKey) -> CardKey {
    (key.node_id.clone(), key.thread_id.clone())
}

fn to_wire(key: &CardKey) -> WireKey {
    WireKey {
        thread_id: key.1.clone(),
        node_id: key.0.clone(),
    }
}

/// GOAT 1 `launchStateOfLift(ownLaunchLift(..))` read from a GOAT 2 card.
fn dot_state(card: &ThreadCard) -> LaunchDotState {
    if card.needs_you.is_some() || card.status == ThreadStatus::NeedsYou {
        LaunchDotState::Attention
    } else if card.active_run_id.is_some()
        || matches!(card.status, ThreadStatus::Running | ThreadStatus::Queued)
    {
        LaunchDotState::Working
    } else {
        LaunchDotState::Finished
    }
}

/// The card with every routine field blanked: two versions equal here differ only in those.
fn without_routine(card: &ThreadCard) -> ThreadCard {
    let mut c = card.clone();
    c.card_seq = 0;
    c.applied_seq = 0;
    c.updated_at = String::new();
    c.latest_answer_excerpt = String::new();
    c.context_usage = None;
    c
}

pub(super) fn routine_only(before: &ThreadCard, after: &ThreadCard) -> bool {
    without_routine(before) == without_routine(after)
}

fn rank(state: &LaunchDotState) -> u8 {
    match state {
        LaunchDotState::Attention => 0,
        LaunchDotState::Working => 1,
        _ => 2,
    }
}

impl LaunchFolds {
    pub(super) fn new(this_node: Option<String>, open: &[WireKey]) -> Self {
        Self {
            this_node,
            open: open.iter().map(from_wire).collect(),
            cards: HashMap::new(),
            children: HashMap::new(),
            sent: HashMap::new(),
            dirty: BTreeSet::new(),
            release_pending: false,
        }
    }

    /// The launcher a card folds under (GOAT 1 `foldsUnderLauncherRow`).
    fn launcher_of(&self, card: &ThreadCard) -> Option<CardKey> {
        let by = card.launched_by.as_ref()?;
        if by.kind != LaunchLineageKind::Launch || card.pinned_at.is_some() || card.parent.is_some()
        {
            return None;
        }
        let env = by.environment_id.as_ref().map(|e| e.as_str().to_owned());
        if by.via == Some(LaunchLineageVia::DelegateTask) && env.is_none() {
            return None;
        }
        let node = match env {
            Some(e) if self.this_node.as_deref() == Some(e.as_str()) => None,
            Some(e) => Some(e),
            None => card.machine.as_ref().map(|m| m.node_id.clone()),
        };
        Some((node, ThreadId::from(by.thread_id.as_str())))
    }

    fn folded(&self, key: &CardKey, launcher: &CardKey) -> bool {
        !self.open.contains(key)
            && !self.open.contains(launcher)
            && self
                .cards
                .get(launcher)
                .is_some_and(|l| !l.unfolds_children)
    }

    /// Start over after an answer: `current` is every card the host has now, `sent` exactly what the
    /// answer sent (or confirmed through `known`). Only those are versions the client is known to
    /// hold; every other folded thread's next change goes out, and opening its group sends it.
    pub(super) fn reset<'a>(
        &mut self,
        current: impl IntoIterator<Item = &'a ThreadCard>,
        sent: &[ThreadCard],
    ) {
        self.cards.clear();
        self.children.clear();
        for card in current {
            self.record(card.clone());
            if let Some(entry) = self.cards.get_mut(&key_of(card)) {
                entry.last_sent = None;
            }
        }
        for card in sent {
            self.note_sent(card);
        }
        self.dirty.extend(self.children.keys().cloned());
        self.dirty.extend(self.sent.keys().cloned());
        self.release_pending = true;
    }

    /// A version the client was sent outside [LaunchFolds::on_card] (an answer, a machine's start over).
    pub(super) fn note_sent(&mut self, card: &ThreadCard) {
        let key = key_of(card);
        let newer_known = self
            .cards
            .get(&key)
            .and_then(|e| e.latest.as_ref())
            .is_some_and(|l| l.card_seq > card.card_seq);
        if newer_known {
            if let Some(entry) = self.cards.get_mut(&key) {
                entry.last_sent = Some(card.clone());
            }
        } else {
            self.record(card.clone());
        }
    }

    /// Note a card the client now holds (sent, or held in its cache).
    fn record(&mut self, card: ThreadCard) {
        let key = key_of(&card);
        let launcher = self.launcher_of(&card);
        let unfolds = card.snoozed_until.is_some() || card.settled_at.is_some();
        if let Some(old) = self.cards.get(&key) {
            if old.unfolds_children != unfolds {
                self.dirty.insert(key.clone());
                self.release_pending = true;
            }
            if let Some(l) = old.launcher.clone()
                && Some(&l) != launcher.as_ref()
            {
                self.dirty.insert(l.clone());
                if let Some(set) = self.children.get_mut(&l) {
                    set.remove(&key);
                }
            }
        }
        if let Some(l) = &launcher {
            self.children
                .entry(l.clone())
                .or_default()
                .insert(key.clone());
            self.dirty.insert(l.clone());
        }
        let entry = Entry {
            state: dot_state(&card),
            unread: card.unread,
            created_at: card.created_at.as_ref().map(|t| t.0.clone()),
            unfolds_children: unfolds,
            last_sent: launcher.is_some().then(|| card.clone()),
            latest: launcher.is_some().then_some(card),
            withheld: None,
            launcher,
        };
        self.cards.insert(key, entry);
    }

    /// A card frame about to go out: withheld when the card is folded, not focused, and only its
    /// routine fields changed since the version the client holds.
    pub(super) fn on_card(&mut self, card: &ThreadCard, focused: bool) -> Verdict {
        let key = key_of(card);
        let launcher = self.launcher_of(card);
        if let (Some(l), Some(entry)) = (&launcher, self.cards.get_mut(&key))
            && !focused
            && entry.launcher.as_ref() == Some(l)
            && entry
                .last_sent
                .as_ref()
                .is_some_and(|sent| routine_only(sent, card))
        {
            let l = l.clone();
            if self.folded(&key, &l) {
                if let Some(entry) = self.cards.get_mut(&key) {
                    entry.withheld = Some(card.clone());
                    entry.latest = Some(card.clone());
                }
                return Verdict::Withhold;
            }
        }
        self.record(card.clone());
        Verdict::Send
    }

    /// A machine-scoped reset: the client drops every card of that machine.
    pub(super) fn drop_machine(&mut self, node: &str) {
        let gone: Vec<CardKey> = self
            .cards
            .keys()
            .filter(|(n, _)| n.as_deref() == Some(node))
            .cloned()
            .collect();
        for key in gone {
            self.on_removed(&key);
        }
    }

    pub(super) fn on_removed(&mut self, key: &CardKey) {
        if let Some(entry) = self.cards.remove(key)
            && let Some(l) = entry.launcher
        {
            if let Some(set) = self.children.get_mut(&l) {
                set.remove(key);
            }
            self.dirty.insert(l);
        }
        if self.children.contains_key(key) || self.sent.contains_key(key) {
            self.dirty.insert(key.clone());
            self.release_pending = true;
        }
    }

    /// The client's open set changed: the newest version of every thread that stops being folded
    /// and has one the client was not sent, to send now.
    pub(super) fn set_open(&mut self, open: &[WireKey]) -> Vec<ThreadCard> {
        self.open = open.iter().map(from_wire).collect();
        self.release_pending = true;
        self.release()
    }

    /// After a launcher stopped folding (snoozed, settled, removed, its group opened) or an answer:
    /// the newest version of every launched thread that is not folded now and holds one the client
    /// was not sent (withheld, or the client's version is not known), to send now. Nothing when no
    /// such change happened since the last call.
    pub(super) fn release(&mut self) -> Vec<ThreadCard> {
        if !std::mem::take(&mut self.release_pending) {
            return Vec::new();
        }
        let mut out = Vec::new();
        let keys: Vec<CardKey> = self.cards.keys().cloned().collect();
        for key in keys {
            let Some(l) = self.cards.get(&key).and_then(|e| e.launcher.clone()) else {
                continue;
            };
            self.dirty.insert(l.clone());
            if self.folded(&key, &l) {
                continue;
            }
            let Some(entry) = self.cards.get_mut(&key) else {
                continue;
            };
            // what was withheld, or the newest version when the client's is not known
            let card = match entry.withheld.take() {
                Some(card) => Some(card),
                None if entry.last_sent.is_none() => entry.latest.clone(),
                None => None,
            };
            if let Some(card) = card {
                entry.last_sent = Some(card.clone());
                out.push(card);
            }
        }
        out
    }

    fn summary(&self, launcher: &CardKey) -> Option<LaunchFoldSummary> {
        let mut folded: Vec<(&CardKey, &Entry)> = self
            .children
            .get(launcher)?
            .iter()
            .filter(|k| self.folded(k, launcher))
            .filter_map(|k| self.cards.get(k).map(|e| (k, e)))
            .collect();
        if folded.is_empty() {
            return None;
        }
        let count = |s: LaunchDotState| folded.iter().filter(|(_, e)| e.state == s).count() as u32;
        let summary_counts = (
            count(LaunchDotState::Attention),
            count(LaunchDotState::Working),
            count(LaunchDotState::Finished),
        );
        folded.sort_by(|(ka, a), (kb, b)| {
            rank(&a.state)
                .cmp(&rank(&b.state))
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| ka.cmp(kb))
        });
        Some(LaunchFoldSummary {
            total: folded.len() as u32,
            attention: summary_counts.0,
            working: summary_counts.1,
            finished: summary_counts.2,
            unread: folded.iter().filter(|(_, e)| e.unread).count() as u32,
            dots: folded
                .iter()
                .take(LAUNCH_FOLD_DOTS_MAX)
                .map(|(k, e)| LaunchDot {
                    card: to_wire(k),
                    state: e.state.clone(),
                })
                .collect(),
        })
    }

    /// Launchers whose summary changed since it was last sent, with the new one (None: no folded
    /// thread any more). A launcher whose own card the client does not hold is skipped.
    pub(super) fn take_changed(&mut self) -> Vec<(WireKey, Option<LaunchFoldSummary>)> {
        let mut out = Vec::new();
        for launcher in std::mem::take(&mut self.dirty) {
            if !self.cards.contains_key(&launcher) && !self.sent.contains_key(&launcher) {
                continue;
            }
            let next = self.summary(&launcher);
            if self.sent.get(&launcher) == next.as_ref() {
                continue;
            }
            match &next {
                Some(s) => self.sent.insert(launcher.clone(), s.clone()),
                None => self.sent.remove(&launcher),
            };
            out.push((to_wire(&launcher), next));
        }
        out
    }
}

#[cfg(test)]
impl LaunchFolds {
    /// Tests: an answer that sent every card.
    fn reset_all<const N: usize>(&mut self, cards: [&ThreadCard; N]) {
        let all: Vec<ThreadCard> = cards.iter().map(|c| (*c).clone()).collect();
        self.reset(all.iter(), &all);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CARD: &str =
        include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");

    fn card(id: &str, seq: u64) -> ThreadCard {
        let mut c: ThreadCard = serde_json::from_str(CARD).unwrap();
        c.id = ThreadId::from(id);
        c.card_seq = seq;
        c.applied_seq = seq;
        c.parent = None;
        c.pinned_at = None;
        c.snoozed_until = None;
        c.settled_at = None;
        c.launched_by = None;
        c.needs_you = None;
        c.active_run_id = None;
        c.status = ThreadStatus::Idle;
        c
    }

    fn launched(id: &str, seq: u64, launcher: &str) -> ThreadCard {
        let mut c = card(id, seq);
        c.launched_by = Some(
            serde_json::from_value(
                json!({"kind": "launch", "threadId": launcher, "environmentId": null, "environmentLabel": null, "threadTitle": null, "via": "thread_launch"}),
            )
            .unwrap(),
        );
        c
    }

    fn routine(mut c: ThreadCard, seq: u64) -> ThreadCard {
        c.card_seq = seq;
        c.applied_seq = seq;
        c.updated_at = format!("2026-12-04T00:00:{:02}Z", seq % 60);
        c.latest_answer_excerpt = format!("step {seq}");
        c
    }

    fn local(id: &str) -> WireKey {
        WireKey {
            thread_id: ThreadId::from(id),
            node_id: None,
        }
    }

    #[test]
    fn a_folded_child_gets_no_frame_for_routine_changes_only() {
        let mut f = LaunchFolds::new(Some("me".into()), &[]);
        let l = card("l", 1);
        let c = launched("c", 2, "l");
        f.reset_all([&l, &c]);
        let first = f.take_changed();
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(first[0].1.as_ref().unwrap().total, 1);
        for seq in 3..10 {
            assert_eq!(
                f.on_card(&routine(c.clone(), seq), false),
                Verdict::Withhold
            );
        }
        assert!(
            f.take_changed().is_empty(),
            "no summary change on routine changes"
        );
        // a state change goes out and moves the summary
        let mut running = routine(c.clone(), 10);
        running.status = ThreadStatus::Running;
        running.active_run_id = Some("run".into());
        assert_eq!(f.on_card(&running, false), Verdict::Send);
        let changed = f.take_changed();
        assert_eq!(changed[0].1.as_ref().unwrap().working, 1);
    }

    #[test]
    fn focus_open_and_missing_launcher_send_everything() {
        let c = launched("c", 2, "l");
        let mut f = LaunchFolds::new(None, &[]);
        f.reset_all([&c]);
        assert_eq!(
            f.on_card(&routine(c.clone(), 3), false),
            Verdict::Send,
            "no launcher card held"
        );
        let l = card("l", 1);
        let mut f = LaunchFolds::new(None, &[]);
        f.reset_all([&l, &c]);
        assert_eq!(
            f.on_card(&routine(c.clone(), 3), true),
            Verdict::Send,
            "focused"
        );
        let mut f = LaunchFolds::new(None, &[local("l")]);
        f.reset_all([&l, &c]);
        assert_eq!(
            f.on_card(&routine(c.clone(), 3), false),
            Verdict::Send,
            "group open"
        );
        let mut snoozed = l.clone();
        snoozed.snoozed_until = Some("2030-01-01T00:00:00Z".into());
        let mut f = LaunchFolds::new(None, &[]);
        f.reset_all([&snoozed, &c]);
        assert_eq!(
            f.on_card(&routine(c.clone(), 3), false),
            Verdict::Send,
            "snoozed launcher"
        );
        let mut pinned = c.clone();
        pinned.pinned_at = Some("2026-12-04T00:00:00Z".into());
        let mut f = LaunchFolds::new(None, &[]);
        f.reset_all([&l, &pinned]);
        assert_eq!(
            f.on_card(&routine(pinned, 3), false),
            Verdict::Send,
            "pinned"
        );
    }

    #[test]
    fn opening_a_group_sends_the_withheld_versions() {
        let l = card("l", 1);
        let c = launched("c", 2, "l");
        let mut f = LaunchFolds::new(None, &[]);
        f.reset_all([&l, &c]);
        f.take_changed();
        let newest = routine(c.clone(), 7);
        assert_eq!(f.on_card(&routine(c.clone(), 5), false), Verdict::Withhold);
        assert_eq!(f.on_card(&newest, false), Verdict::Withhold);
        assert_eq!(f.set_open(&[local("l")]), vec![newest.clone()]);
        let cleared = f.take_changed();
        assert_eq!(
            cleared,
            vec![(local("l"), None)],
            "nothing folded while open"
        );
        assert!(f.set_open(&[]).is_empty(), "nothing left to send");
        assert_eq!(f.take_changed()[0].1.as_ref().unwrap().total, 1);
        // the next routine change compares against what the client got when the group opened
        assert_eq!(f.on_card(&routine(newest, 8), false), Verdict::Withhold);
    }

    #[test]
    fn a_remote_launch_record_naming_this_host_points_at_a_local_launcher() {
        let l = card("l", 1);
        let mut c = launched("c", 2, "l");
        c.machine = Some(serde_json::from_value(json!({"nodeId": "far", "name": "far"})).unwrap());
        c.launched_by = Some(
            serde_json::from_value(json!({"kind": "launch", "threadId": "l", "environmentId": "me", "environmentLabel": null, "threadTitle": null, "via": "delegate_task"}))
                .unwrap(),
        );
        let mut f = LaunchFolds::new(Some("me".into()), &[]);
        f.reset_all([&l, &c]);
        assert_eq!(f.on_card(&routine(c, 3), false), Verdict::Withhold);
    }

    #[test]
    fn summary_counts_states_and_orders_dots() {
        let l = card("l", 1);
        let mut kids = Vec::new();
        for i in 0..10 {
            let mut c = launched(&format!("c{i}"), 10 + i, "l");
            match i % 3 {
                0 => {
                    c.needs_you = Some(goat2_contracts::NeedsYou {
                        kind: goat2_contracts::RequestKind::Approval,
                        summary: "x".into(),
                    })
                }
                1 => c.status = ThreadStatus::Running,
                _ => c.unread = true,
            }
            kids.push(c);
        }
        let mut f = LaunchFolds::new(None, &[]);
        let all: Vec<ThreadCard> = std::iter::once(&l).chain(kids.iter()).cloned().collect();
        f.reset(all.iter(), &all);
        let (_, s) = f.take_changed().pop().unwrap();
        let s = s.unwrap();
        assert_eq!(
            (s.total, s.attention, s.working, s.finished, s.unread),
            (10, 4, 3, 3, 3)
        );
        assert_eq!(s.dots.len(), LAUNCH_FOLD_DOTS_MAX);
        assert!(
            s.dots
                .windows(2)
                .all(|w| rank(&w[0].state) <= rank(&w[1].state))
        );
        f.on_removed(&(None, ThreadId::from("l")));
        assert_eq!(
            f.take_changed(),
            vec![(local("l"), None)],
            "launcher gone: summary cleared"
        );
    }

    #[test]
    fn after_a_resumed_answer_the_next_change_and_an_opening_send_what_the_client_may_lack() {
        let l = card("l", 1);
        let c = launched("c", 2, "l");
        let newer = routine(c.clone(), 9);
        // the answer for the client's cursor sent nothing of c: its version is unknown
        let mut f = LaunchFolds::new(None, &[]);
        f.reset([&l, &newer], &[]);
        assert_eq!(
            f.set_open(&[local("l")]),
            vec![newer.clone()],
            "opening sends the newest version"
        );
        let mut f = LaunchFolds::new(None, &[]);
        f.reset([&l, &newer], &[]);
        assert_eq!(
            f.on_card(&routine(c.clone(), 10), false),
            Verdict::Send,
            "first change after a resume goes out"
        );
        assert_eq!(f.on_card(&routine(c.clone(), 11), false), Verdict::Withhold);
        // the answer sent an older version than the host holds now: compared against what was sent
        let mut f = LaunchFolds::new(None, &[]);
        f.reset([&l, &newer], &[l.clone(), c.clone()]);
        assert_eq!(f.on_card(&routine(c.clone(), 12), false), Verdict::Withhold);
        assert_eq!(f.set_open(&[local("l")]), vec![routine(c, 12)]);
    }

    #[test]
    fn a_launcher_that_stops_folding_releases_what_was_withheld() {
        let l = card("l", 1);
        let c = launched("c", 2, "l");
        let mut f = LaunchFolds::new(None, &[]);
        f.reset_all([&l, &c]);
        assert!(f.release().is_empty(), "nothing withheld after the answer");
        let newest = routine(c.clone(), 5);
        assert_eq!(f.on_card(&newest, false), Verdict::Withhold);
        assert!(f.release().is_empty(), "no launcher change yet");
        let mut snoozed = l.clone();
        snoozed.card_seq = 6;
        snoozed.snoozed_until = Some("2030-01-01T00:00:00Z".into());
        assert_eq!(f.on_card(&snoozed, false), Verdict::Send);
        assert_eq!(
            f.release(),
            vec![newest.clone()],
            "the child shows its own row now"
        );
        assert_eq!(
            f.on_card(&routine(c.clone(), 7), false),
            Verdict::Send,
            "not folded under a snoozed launcher"
        );
        // a removed launcher releases too
        let mut f = LaunchFolds::new(None, &[]);
        f.reset_all([&l, &c]);
        assert_eq!(f.on_card(&newest, false), Verdict::Withhold);
        f.on_removed(&(None, ThreadId::from("l")));
        assert_eq!(f.release(), vec![newest]);
    }
}
