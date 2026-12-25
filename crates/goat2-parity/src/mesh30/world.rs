//! The mesh-30 world: 30 synthetic machines and their thread cards (PRD perf.md #14).
//!
//! This exists only to drive the renderer. Its cursor, epoch and churn rules model the
//! behaviour PRD perf.md #14 asks of a host; they are not the specification of goat2-host.

use std::collections::HashMap;

use goat2_contracts::{
    CardCursor, ChildCounts, EngineConfig, Epoch, FollowUpMode, ModelSelection, NeedsYou,
    ProjectId, ProviderInstanceId, RequestKind, ResetReason, RuntimeMode, ThreadCard, ThreadId,
    ThreadKind, ThreadStatus,
};

/// Shape of the synthetic world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldConfig {
    pub machines: usize,
    pub cards: usize,
    /// Percent of all cards changed per churn tick, spread over the machines.
    pub churn_pct: u32,
    /// Cards per machine that wait on a person from the start and never churn (a client that
    /// re-announces them on a reconnect shows a notification banner).
    pub needs_you_per_machine: usize,
    pub seed: u64,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            machines: 30,
            cards: 10_000,
            churn_pct: 5,
            needs_you_per_machine: 1,
            seed: 0x6d65_7368_3330,
        }
    }
}

/// A small deterministic generator (SplitMix64); the world needs no cryptographic randomness.
#[derive(Debug, Clone)]
pub struct SplitMix64(u64);

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// A value in `0..n` (`n > 0`).
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
    /// A UUID-shaped string (version 4 layout) for epochs and tokens.
    pub fn uuid(&mut self) -> String {
        let a = self.next_u64();
        let b = self.next_u64();
        format!(
            "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
            a >> 32,
            (a >> 16) & 0xffff,
            a & 0x0fff,
            ((b >> 48) & 0x3fff) | 0x8000,
            b & 0xffff_ffff_ffff
        )
    }
}

/// How a `subscribe_cards` was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerKind {
    /// No cursor: every card, no `cards_reset` (as goat2-host answers a cold start).
    Full,
    /// A cursor of this epoch: only the cards changed after it.
    Resume,
    /// A cursor the world cannot resume: `cards_reset`, then every card.
    Reset(ResetReason),
}

impl AnswerKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Resume => "resume",
            Self::Reset(_) => "reset",
        }
    }
    pub fn reset_reason(self) -> Option<ResetReason> {
        match self {
            Self::Reset(reason) => Some(reason),
            _ => None,
        }
    }
}

/// The answer to one `subscribe_cards`: cards in cardSeq order and the cursor for `cards_caught_up`.
#[derive(Debug, Clone)]
pub struct Answer {
    pub kind: AnswerKind,
    pub cards: Vec<ThreadCard>,
    pub cursor: CardCursor,
}

pub struct World {
    cfg: WorldConfig,
    epoch: Epoch,
    epoch_changes: u32,
    cards: Vec<ThreadCard>,
    machine_of: Vec<usize>,
    base_titles: Vec<String>,
    revisions: Vec<u32>,
    /// Per machine, the cards churn may change (needs-you cards excluded).
    churnable: Vec<Vec<usize>>,
    card_seq: u64,
    rng: SplitMix64,
}

/// Machine `m`'s project: one project per machine (the contracts have no machine field yet).
pub fn project_id(machine: usize) -> ProjectId {
    ProjectId::new(format!("mesh30-machine-{:02}", machine + 1))
}

/// Thread id of card `n` of machine `m`.
pub fn thread_id(machine: usize, n: usize) -> ThreadId {
    ThreadId::new(format!("mesh30-m{:02}-t{:04}", machine + 1, n + 1))
}

/// Share of `total` that slot `i` of `slots` gets, the remainder going to the first slots.
pub fn share(total: usize, slots: usize, i: usize) -> usize {
    total / slots + usize::from(i < total % slots)
}

impl World {
    /// The existing workload restricted to one machine, with its own epoch and sequence space.
    pub fn for_machine(machine: usize, now: &str) -> Self {
        let mut cfg = WorldConfig::default();
        assert!(machine < cfg.machines);
        cfg.seed = cfg.seed.wrapping_add(machine as u64 + 1);
        let mut world = Self::new(cfg, now);
        let indices: Vec<_> = (0..world.cards.len())
            .filter(|&i| world.machine_of[i] == machine)
            .collect();
        world.cards = indices.iter().map(|&i| world.cards[i].clone()).collect();
        world.base_titles = indices
            .iter()
            .map(|&i| world.base_titles[i].clone())
            .collect();
        world.revisions = vec![0; indices.len()];
        world.machine_of = vec![machine; indices.len()];
        world.churnable = vec![Vec::new(); world.cfg.machines];
        for (i, card) in world.cards.iter().enumerate() {
            if card.needs_you.is_none() {
                world.churnable[machine].push(i);
            }
        }
        world
    }
    pub fn new(cfg: WorldConfig, now: &str) -> Self {
        assert!(cfg.machines > 0, "at least one machine");
        let mut rng = SplitMix64::new(cfg.seed);
        let epoch = Epoch::new(rng.uuid());
        let mut cards = Vec::with_capacity(cfg.cards);
        let mut machine_of = Vec::with_capacity(cfg.cards);
        let mut base_titles = Vec::with_capacity(cfg.cards);
        let mut churnable = vec![Vec::new(); cfg.machines];
        for (m, pool) in churnable.iter_mut().enumerate() {
            for n in 0..share(cfg.cards, cfg.machines, m) {
                let index = cards.len();
                let title = format!("Machine {:02} thread {:04}", m + 1, n + 1);
                let needs_you = n < cfg.needs_you_per_machine;
                let status = if needs_you {
                    ThreadStatus::NeedsYou
                } else {
                    [
                        ThreadStatus::Idle,
                        ThreadStatus::Running,
                        ThreadStatus::Queued,
                    ][n % 3]
                        .clone()
                };
                let selection = ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                };
                cards.push(ThreadCard {
                    can_promote_to_steer: None,
                    queue_held: false,
                    queue_revision: None,
                    pre_compaction_recommended: false,
                    execution_fence: Default::default(),
                    bot_api_origin: None,
                    cache_keep_warm: None,
                    origin_client: None,
                    external_job_id: None,
                    active_background_processes: None,
                    has_delivered_conversation: None,
                    goal: None,
                    interaction_mode: None,
                    handoff_pending: None,
                    id: thread_id(m, n),
                    kind: ThreadKind::User,
                    title: title.clone(),
                    project_id: Some(project_id(m)),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    engine: EngineConfig {
                        additional_workspace_roots: None,
                        interaction_mode: None,
                        provider_instance_id: ProviderInstanceId::new("codex"),
                        model_selection: selection,
                        runtime_mode: RuntimeMode::FullAccess,
                        cwd: format!("/mesh30/machine-{:02}", m + 1),
                    },
                    engine_ref: None,
                    status,
                    active_run_id: None,
                    effective_cwd: None,
                    active_run_started_at: None,
                    created_at: None,
                    latest_user_message_at: None,
                    needs_you: needs_you.then(|| NeedsYou {
                        kind: RequestKind::Question,
                        summary: format!("Machine {:02} asks a question", m + 1),
                        request_id: None,
                    }),
                    latest_answer_excerpt: String::new(),
                    children: ChildCounts::default(),
                    follow_up_mode: FollowUpMode::Steer,
                    archived_at: None,
                    organized_parent_thread_id: None,
                    pinned_at: None,
                    pin_order_key: None,
                    workspace: None,
                    snoozed_until: None,
                    snoozed_at: None,
                    settled_at: None,
                    unsettled_at: None,
                    settled_override: None,
                    auto_settle_disabled_at: None,
                    forked_from: None,
                    title_source: None,
                    // The machine the card lives on (Part 4 wire field; projectId also names it
                    // for clients that group by project).
                    machine: Some(goat2_contracts::MachineRef {
                        node_id: format!("mesh30-machine-{:02}", m + 1),
                        name: format!("Machine {:02}", m + 1),
                    }),
                    fenced: None,
                    provider_wait: None,
                    start_hold: None,
                    run_stop: None,
                    repository_key: None,
                    root_commit_sha: None,
                    checkout: None,
                    title_regeneration: None,
                    last_title_regeneration: None,
                    needs_you_at: needs_you.then(|| now.to_owned()),
                    last_activity_at: Some(now.to_owned()),
                    latest_run_completed_at: None,
                    latest_run_outcome: None,
                    latest_run_reason: None,
                    persistence_paused_run_id: None,
                    last_snooze_wake_at: None,
                    updated_at: now.to_owned(),
                    epoch: epoch.clone(),
                    applied_seq: 1,
                    card_seq: index as u64 + 1,
                    open_asks: u32::from(needs_you),
                    unread: false,
                    woke_at: None,
                    context_usage: None,
                    open_resends: None,
                    pull_requests: None,
                    background_wake: false,
                    bot_work_kind: None,
                });
                machine_of.push(m);
                base_titles.push(title);
                if !needs_you {
                    pool.push(index);
                }
            }
        }
        let card_seq = cards.len() as u64;
        let revisions = vec![0; cards.len()];
        Self {
            cfg,
            epoch,
            epoch_changes: 0,
            cards,
            machine_of,
            base_titles,
            revisions,
            churnable,
            card_seq,
            rng,
        }
    }

    pub fn config(&self) -> &WorldConfig {
        &self.cfg
    }
    pub fn epoch(&self) -> &Epoch {
        &self.epoch
    }
    pub fn epoch_changes(&self) -> u32 {
        self.epoch_changes
    }
    pub fn card_seq(&self) -> u64 {
        self.card_seq
    }
    pub fn cards(&self) -> &[ThreadCard] {
        &self.cards
    }
    pub fn card(&self, index: usize) -> &ThreadCard {
        &self.cards[index]
    }
    pub fn machine_of(&self, index: usize) -> usize {
        self.machine_of[index]
    }
    pub fn needs_you_cards(&self) -> usize {
        self.cards.iter().filter(|c| c.needs_you.is_some()).count()
    }

    /// Cards machine `m` changes per tick: `churn_pct` of all cards, shared over the machines.
    pub fn churn_per_tick(&self, machine: usize) -> usize {
        let total = self.cfg.cards * self.cfg.churn_pct as usize / 100;
        share(total, self.cfg.machines, machine).min(self.churnable[machine].len())
    }

    /// One churn tick of machine `m`: changes status, title, excerpt and times of distinct cards
    /// and gives each a new cardSeq. Returns the changed card indexes.
    pub fn churn_machine(&mut self, machine: usize, now: &str) -> Vec<usize> {
        let k = self.churn_per_tick(machine);
        let mut changed = Vec::with_capacity(k);
        for j in 0..k {
            let pool_len = self.churnable[machine].len();
            let pick = j + self.rng.below(pool_len - j);
            self.churnable[machine].swap(j, pick);
            let index = self.churnable[machine][j];
            self.revisions[index] += 1;
            let revision = self.revisions[index];
            let statuses = [
                ThreadStatus::Idle,
                ThreadStatus::Running,
                ThreadStatus::Queued,
            ];
            let current = statuses
                .iter()
                .position(|s| *s == self.cards[index].status)
                .unwrap_or(0);
            let next = (current + 1 + self.rng.below(2)) % statuses.len();
            self.card_seq += 1;
            let card = &mut self.cards[index];
            card.status = statuses[next].clone();
            card.title = format!("{} r{revision}", self.base_titles[index]);
            card.latest_answer_excerpt =
                format!("Revision {revision} from machine {:02}.", machine + 1);
            card.updated_at = now.to_owned();
            card.last_activity_at = Some(now.to_owned());
            card.applied_seq = u64::from(revision) + 1;
            card.card_seq = self.card_seq;
            changed.push(index);
        }
        changed
    }

    /// Answer `subscribe_cards {after}` the way PRD perf.md #14 asks: no cursor is a full list,
    /// a cursor of this epoch resumes, any other cursor resets.
    pub fn subscribe(&self, after: Option<&CardCursor>) -> Answer {
        let kind = match after {
            None => AnswerKind::Full,
            Some(c) if c.epoch != self.epoch => AnswerKind::Reset(ResetReason::EpochChanged),
            Some(c) if c.card_seq > self.card_seq => AnswerKind::Reset(ResetReason::InvalidCursor),
            Some(_) => AnswerKind::Resume,
        };
        let floor = match (kind, after) {
            (AnswerKind::Resume, Some(c)) => c.card_seq,
            _ => 0,
        };
        let mut cards: Vec<ThreadCard> = self
            .cards
            .iter()
            .filter(|c| c.card_seq > floor)
            .cloned()
            .collect();
        cards.sort_by_key(|c| c.card_seq);
        Answer {
            kind,
            cards,
            cursor: CardCursor {
                remotes: Vec::new(),
                epoch: self.epoch.clone(),
                card_seq: self.card_seq,
            },
        }
    }

    /// A real epoch change (the host rebuilt its index): a new epoch, cardSeqs numbered afresh.
    pub fn new_epoch(&mut self) -> &Epoch {
        self.epoch = Epoch::new(self.rng.uuid());
        self.epoch_changes += 1;
        for (i, card) in self.cards.iter_mut().enumerate() {
            card.epoch = self.epoch.clone();
            card.card_seq = i as u64 + 1;
        }
        self.card_seq = self.cards.len() as u64;
        &self.epoch
    }

    /// Index of each thread id (for tests and lookups).
    pub fn index_by_id(&self) -> HashMap<ThreadId, usize> {
        self.cards
            .iter()
            .enumerate()
            .map(|(i, c)| (c.id.clone(), i))
            .collect()
    }
}
