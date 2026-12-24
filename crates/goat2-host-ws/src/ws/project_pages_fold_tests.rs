//! The held set against a client that folds as launchFold.ts does: after any change, the cards it has
//! plus the page counts must give the same list as every card would.

use super::*;
use std::collections::BTreeMap;

const HOME: &str = "home";

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.next(100) < percent
    }
}

fn blank(node: Option<&str>, id: &str, project: usize) -> ThreadCard {
    let mut c: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    c.id = ThreadId::from(id);
    c.machine = node.map(|n| goat2_contracts::MachineRef {
        node_id: n.into(),
        name: n.into(),
    });
    c.kind = ThreadKind::User;
    c.project_id = Some(format!("p{project}").into());
    c.repository_key = Some(format!("repo{project}"));
    c.parent = None;
    c.launched_by = None;
    c.bot_id = None;
    c.bot_work_kind = None;
    c.pinned_at = None;
    c.snoozed_until = None;
    c.settled_at = None;
    c.settled_override = None;
    c.archived_at = None;
    c.needs_you = None;
    c.open_asks = 0;
    c.unread = false;
    c.active_run_id = None;
    c.status = ThreadStatus::Idle;
    c.latest_run_outcome = Some(LatestRunOutcome::Completed);
    c.workspace = None;
    c.children = Default::default();
    c
}

fn launch(id: &str, node: Option<&str>, own: Option<&str>) -> goat2_contracts::LaunchLineage {
    let environment = (node != own).then(|| node.unwrap_or(HOME));
    serde_json::from_value(serde_json::json!({
        "kind": "launch", "threadId": id, "environmentId": environment,
        "environmentLabel": null, "threadTitle": null
    }))
    .unwrap()
}

type Cards = BTreeMap<LauncherKey, ThreadCard>;
type Pages = HashMap<GroupKey, ProjectCardPage>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Lift {
    Attention,
    Working,
    Unseen,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Row {
    threads: u32,
    running: u32,
    attention: u32,
    failed: u32,
    lift: Option<Lift>,
}

/// launchFold.ts and sidebarPartitionCache.ts over the cards of one project, or of all of them.
struct View<'a> {
    cards: &'a Cards,
    pages: &'a Pages,
    visible: HashSet<LauncherKey>,
    asks: HashSet<LauncherKey>,
    candidates: HashMap<LauncherKey, Vec<LauncherKey>>,
    folds: HashSet<LauncherKey>,
    rows: BTreeMap<LauncherKey, Row>,
}

impl<'a> View<'a> {
    fn new(cards: &'a Cards, pages: &'a Pages, scope: Option<usize>) -> Self {
        let scope = scope.map(|p| format!("repo{p}"));
        let refs: HashMap<LauncherKey, &ThreadCard> =
            cards.iter().map(|(k, c)| (k.clone(), c)).collect();
        // launchFold.ts resolveRow: a subagent's owner stands in for it.
        let row = |mut key: LauncherKey| {
            for _ in 0..MAX_CHAIN {
                match &refs.get(&key)?.parent {
                    None => return Some(key),
                    Some(parent) => key.1.clone_from(&parent.thread_id.0),
                }
            }
            None
        };
        let visible: HashSet<LauncherKey> = cards
            .iter()
            .filter(|(_, c)| {
                c.parent.is_none()
                    && c.archived_at.is_none()
                    && scope
                        .as_ref()
                        .is_none_or(|s| c.repository_key.as_ref() == Some(s))
            })
            .map(|(k, _)| k.clone())
            .collect();
        let asks = cards
            .iter()
            .filter(|(_, c)| c.parent.is_some() && c.open_asks > 0)
            .filter_map(|(k, _)| row(k.clone()))
            .collect();
        let mut candidates: HashMap<LauncherKey, Vec<LauncherKey>> = HashMap::new();
        let mut folds = HashSet::new();
        for (key, card) in cards.iter().filter(|(k, _)| visible.contains(*k)) {
            if card.pinned_at.is_some() {
                continue;
            }
            let Some(lineage) = &card.launched_by else {
                continue;
            };
            let target = resolve_launcher_target(key.0.as_deref(), lineage, Some(HOME));
            if let Some(owner) = row(target).filter(|o| visible.contains(o) && o != key) {
                candidates.entry(owner).or_default().push(key.clone());
                folds.insert(key.clone());
            }
        }
        let mut view = Self {
            cards,
            pages,
            visible,
            asks,
            candidates,
            folds,
            rows: BTreeMap::new(),
        };
        for key in cards.keys() {
            if view.visible.contains(key) && !view.folds.contains(key) {
                view.decide(key);
            }
        }
        view
    }

    /// The lift of a row with what is under it, and whether its dot is red.
    fn decide(&mut self, key: &LauncherKey) -> (Option<Lift>, bool) {
        let card = &self.cards[key];
        let mut row = Row::default();
        let mut failed_below = false;
        for child in self.candidates.get(key).cloned().unwrap_or_default() {
            let (lift, failed) = self.decide(&child);
            let settled = |c: &ThreadCard| c.settled_override == Some(SettledOverride::Settled);
            let finished = matches!(lift, None | Some(Lift::Unseen));
            if lift.is_some() && card.snoozed_until.is_some()
                || finished && settled(card) && !settled(&self.cards[&child])
            {
                self.folds.remove(&child);
                continue;
            }
            row.threads += 1;
            row.running += u32::from(lift == Some(Lift::Working));
            row.attention += u32::from(lift == Some(Lift::Attention));
            row.failed += u32::from(finished && failed);
            failed_below |= finished && failed;
            row.lift = [row.lift, lift].into_iter().flatten().min();
        }
        let held = self.pages.get(&(key.clone(), false));
        row.threads += held.map_or(0, |page| page.remaining);
        if held.is_some_and(|page| page.unread_count > 0) {
            row.lift = Some(row.lift.unwrap_or(Lift::Unseen));
        }
        let own = if card.open_asks > 0 || self.asks.contains(key) {
            Some(Lift::Attention)
        } else if card.status == ThreadStatus::Running || card.children.running > 0 {
            Some(Lift::Working)
        } else {
            (card.unread && self.folds.contains(key)).then_some(Lift::Unseen)
        };
        let lift = [own, row.lift].into_iter().flatten().min();
        let failed = failed_below || card.unread && card.status == ThreadStatus::Failed;
        self.rows.insert(key.clone(), row);
        (lift, failed)
    }

    fn roots(&self) -> Vec<&LauncherKey> {
        let mut roots: Vec<_> = self.visible.difference(&self.folds).collect();
        roots.sort_unstable();
        roots
    }
}

struct World {
    rng: Rng,
    next: usize,
    truth: Cards,
    fold: Fold,
    client: Cards,
    pages: Pages,
}

const NODES: [Option<&str>; 3] = [None, Some("a"), Some("b")];

impl World {
    fn new(seed: u64, threads: usize) -> Self {
        let mut world = Self {
            rng: Rng(seed),
            next: 0,
            truth: Cards::new(),
            fold: Fold::new(Order::Updated, Some(HOME.into())),
            client: Cards::new(),
            pages: Pages::new(),
        };
        for _ in 0..threads {
            world.grow();
        }
        world.count_children();
        let keys: Vec<LauncherKey> = world.truth.keys().cloned().collect();
        for key in keys {
            world.dress(&key);
        }
        world.count_children();
        world
    }

    fn fleet(&self) -> Vec<(Option<&str>, &ThreadCard)> {
        self.truth
            .iter()
            .map(|(k, c)| (k.0.as_deref(), c))
            .collect()
    }

    fn pick(&mut self) -> LauncherKey {
        let at = self.rng.next(self.truth.len());
        self.truth.keys().nth(at).unwrap().clone()
    }

    fn grow(&mut self) -> LauncherKey {
        self.next += 1;
        let id = format!("t{:04}", self.next);
        let owner = (!self.truth.is_empty() && self.rng.chance(85)).then(|| self.pick());
        let mut node = NODES[self.rng.next(3)];
        let mut project = self.rng.next(2);
        let (mut parent, mut launched_by) = (None, None);
        if let Some(owner) = &owner {
            let card = &self.truth[owner];
            if self.rng.chance(90) {
                project = usize::from(card.repository_key.as_deref() == Some("repo1"));
            }
            let own = NODES
                .into_iter()
                .find(|n| n.map(str::to_owned) == owner.0)
                .unwrap();
            if self.rng.chance(45) {
                node = own;
                parent = Some(goat2_contracts::ParentRef::new(
                    owner.1.as_str().into(),
                    "item".into(),
                ));
            } else {
                if self.rng.chance(80) {
                    node = own;
                }
                launched_by = Some(launch(&owner.1, own, node));
            }
        }
        let mut card = blank(node, &id, project);
        card.updated_at = format!(
            "2026-12-01T{:02}:{:02}:00Z",
            self.next / 60 % 24,
            self.next % 60
        );
        if parent.is_some() {
            card.kind = ThreadKind::Worker;
        }
        card.parent = parent;
        card.launched_by = launched_by;
        let key = key_of(node, &card.id);
        self.truth.insert(key.clone(), card);
        key
    }

    /// Gives a thread one state it could have.
    fn dress(&mut self, key: &LauncherKey) {
        let roll = self.rng.next(100);
        let (settled, unread) = (self.rng.chance(25), self.rng.chance(35));
        let card = self.truth.get_mut(key).unwrap();
        card.status = ThreadStatus::Idle;
        card.latest_run_outcome = Some(LatestRunOutcome::Completed);
        card.open_asks = 0;
        card.archived_at = None;
        card.snoozed_until = None;
        card.settled_override = settled.then_some(SettledOverride::Settled);
        // The host flags no subagent as unread work of its own on a parent's row.
        card.unread = unread;
        match roll {
            0..=5 => {
                card.status = ThreadStatus::Running;
                card.active_run_id = Some("run".into());
                card.unread = false;
                return;
            }
            6..=8 => {
                card.status = ThreadStatus::NeedsYou;
                card.active_run_id = Some("run".into());
                card.open_asks = 1;
                return;
            }
            9..=18 => {
                card.status = ThreadStatus::Failed;
                card.latest_run_outcome = Some(LatestRunOutcome::Failed);
            }
            19..=21 => card.archived_at = Some("2026-12-02T00:00:00Z".into()),
            22..=24 => card.snoozed_until = Some("2027-01-01T00:00:00Z".into()),
            _ => {}
        }
        card.active_run_id = None;
    }

    /// The host's own counts of each parent's subagents. Returns the parents whose counts moved.
    fn count_children(&mut self) -> Vec<LauncherKey> {
        let mut counts: HashMap<LauncherKey, goat2_contracts::ChildCounts> = HashMap::new();
        for (key, card) in &self.truth {
            let Some(parent) = &card.parent else { continue };
            let count = counts
                .entry((key.0.clone(), parent.thread_id.0.clone()))
                .or_default();
            count.total += 1;
            if card.archived_at.is_none() {
                count.running += u32::from(card.active_run_id.is_some());
                count.needs_you += card.open_asks.min(1);
            }
        }
        let mut moved = Vec::new();
        for (key, card) in &mut self.truth {
            let next = counts.remove(key).unwrap_or_default();
            if card.children != next {
                card.children = next;
                moved.push(key.clone());
            }
        }
        moved
    }

    fn bootstrap(&mut self) {
        let mut fold = std::mem::take(&mut self.fold);
        fold.project(&self.fleet(), None, 0);
        self.fold = fold;
        let sent = self.truth.iter();
        let sent = sent.filter(|(k, _)| !self.fold.held.contains_key(*k));
        self.client
            .extend(sent.map(|(k, c)| (k.clone(), c.clone())));
        self.pages.clear();
        let pages = self.fold.all_pages(None);
        self.take_pages(pages);
    }

    fn take_pages(&mut self, pages: Vec<ProjectCardPage>) {
        for page in pages {
            let owner = (page.node_id.clone(), page.parent_thread_id.clone().unwrap());
            assert_eq!(page.before.is_some(), page.remaining > 0);
            self.pages.insert((owner, page.subagents), page);
        }
    }

    fn receive(&mut self, keys: impl IntoIterator<Item = ChildKey>) {
        for (node, id) in keys {
            let key = (node, id.0);
            if let Some(card) = self.truth.get(&key) {
                self.client.insert(key, card.clone());
            }
        }
    }

    fn publish(&mut self, key: &LauncherKey) {
        let card = self.truth[key].clone();
        if let Some(named) = self.fold.card(key.0.as_deref(), &card) {
            self.receive(named);
            self.client.insert(key.clone(), card);
        }
    }

    fn step(&mut self) {
        let mut changed = Vec::new();
        match self.rng.next(13) {
            0 => {
                let key = self.pick();
                self.truth.remove(&key);
                let released = self.fold.removed(key.0.as_deref(), &key.1.as_str().into());
                self.receive(released);
                self.client.remove(&key);
            }
            1 | 2 => changed.push(self.grow()),
            3 => {
                let key = self.pick();
                let read = self.truth.get_mut(&key).unwrap();
                read.unread = !read.unread && read.active_run_id.is_none();
                changed.push(key);
            }
            4 | 5 if !self.pages.is_empty() => {
                let mut groups: Vec<GroupKey> = self.pages.keys().cloned().collect();
                groups.sort_unstable();
                let group = groups[self.rng.next(groups.len())].clone();
                let unread_only = !group.1 && self.rng.chance(30);
                self.read(group, unread_only);
            }
            7 => {
                // Frames were dropped: what had been sent comes again, and nothing that is still held.
                let again = self.fold.resend();
                self.receive(again);
            }
            6 => {
                // One machine answers again: the client drops it and takes the new answer.
                let node = NODES[1 + self.rng.next(2)];
                self.fold.reset(node);
                self.client.retain(|k, _| k.0.as_deref() != node);
                self.pages.retain(|group, _| group.0.0.as_deref() != node);
                self.reads_in_between();
                let mut fold = std::mem::take(&mut self.fold);
                let revealed = fold.project(&self.fleet(), Some(node), 0);
                self.fold = fold;
                let fresh: Vec<ChildKey> = self
                    .truth
                    .keys()
                    .filter(|k| k.0.as_deref() == node && !self.fold.held.contains_key(*k))
                    .map(|k| child_key(k.clone()))
                    .collect();
                self.receive(fresh);
                self.receive(revealed);
                // An answer for one machine replaces every page the client has of it.
                self.pages.retain(|group, _| group.0.0.as_deref() != node);
                let pages = self.fold.all_pages(node);
                self.take_pages(pages);
            }
            8 if self.rng.chance(25) => {
                // Everything starts over.
                self.fold.reset(None);
                self.client.clear();
                self.pages.clear();
                self.reads_in_between();
                self.bootstrap();
            }
            _ => {
                let key = self.pick();
                self.dress(&key);
                changed.push(key);
            }
        }
        for key in changed {
            self.publish(&key);
        }
        for key in self.count_children() {
            self.publish(&key);
        }
        let pages = self.fold.updates();
        self.take_pages(pages);
    }

    /// Reads answered after a reset and before the cards are chosen again.
    fn reads_in_between(&mut self) {
        for _ in 0..self.rng.next(3) {
            let mut groups: Vec<GroupKey> = self.fold.groups.keys().cloned().collect();
            groups.sort_unstable();
            if groups.is_empty() || self.rng.chance(50) {
                let key = self.pick();
                let card = self.truth[&key].clone();
                let named = self.fold.sent(key.0.as_deref(), &card);
                self.receive(named);
                self.client.insert(key, card);
            } else {
                let group = groups[self.rng.next(groups.len())].clone();
                self.read(group, false);
            }
        }
    }

    fn read(&mut self, group: GroupKey, unread_only: bool) {
        let before = self.pages.get(&group).and_then(|page| page.before.clone());
        let read = self
            .fold
            .read(group.0, group.1, unread_only, before.as_deref())
            .unwrap();
        self.receive(read.named);
        self.receive(read.rows);
        self.take_pages(vec![read.page]);
        let pages = self.fold.updates();
        self.take_pages(pages);
    }

    fn check(&self, at: &str) {
        let none = Pages::new();
        for scope in [None, Some(0), Some(1)] {
            let full = View::new(&self.truth, &none, scope);
            let seen = View::new(&self.client, &self.pages, scope);
            assert_eq!(seen.roots(), full.roots(), "{at}, scope {scope:?}: roots");
            for (key, row) in &seen.rows {
                assert_eq!(
                    Some(row),
                    full.rows.get(key),
                    "{at}, scope {scope:?}: {key:?}"
                );
            }
        }
        let subagents = |cards: &Cards, owner: &LauncherKey| {
            let of = |(k, c): &(&LauncherKey, &ThreadCard)| {
                k.0 == owner.0 && c.parent.as_ref().is_some_and(|p| p.thread_id.0 == owner.1)
            };
            cards.iter().filter(of).count() as u32
        };
        for (key, card) in &self.client {
            assert_eq!(card, &self.truth[key], "{at}: {key:?} is stale");
            for named in names(key.0.as_deref(), card, Some(HOME)) {
                assert!(
                    !self.truth.contains_key(&named) || self.client.contains_key(&named),
                    "{at}: {key:?} without {named:?}"
                );
            }
            let held = self
                .pages
                .get(&(key.clone(), true))
                .map_or(0, |p| p.remaining);
            assert_eq!(
                subagents(&self.client, key) + held,
                subagents(&self.truth, key),
                "{at}: {key:?}"
            );
        }
        for (key, card) in &self.truth {
            let busy = card.active_run_id.is_some() || card.open_asks > 0;
            let red = card.unread && card.status == ThreadStatus::Failed;
            assert!(
                !(busy || red) || self.client.contains_key(key),
                "{at}: {key:?} must be sent"
            );
        }
    }
}

#[test]
fn cards_and_pages_always_give_the_full_list() {
    let mut held = 0;
    for seed in 0..150 {
        let size = 20 + (seed as usize * 7) % 160;
        let mut world = World::new(seed, size);
        world.bootstrap();
        held += world.fold.held.len();
        world.check(&format!("seed {seed}, first answer"));
        for step in 0..60 {
            world.step();
            world.check(&format!("seed {seed}, step {step}"));
        }
        for _ in 0..500 {
            let Some(group) = world
                .pages
                .iter()
                .filter(|(_, p)| p.remaining > 0)
                .map(|(g, _)| g.clone())
                .min()
            else {
                break;
            };
            world.read(group, false);
        }
        assert_eq!(
            world.client, world.truth,
            "seed {seed}: paging reaches every card"
        );
        assert!(world.fold.held.is_empty());
    }
    assert!(held > 2000, "the generator holds too little: {held}");
}

#[test]
fn a_finished_family_is_held_and_one_running_descendant_shows_its_whole_chain() {
    let mut world = World::new(1, 0);
    let mut add = |id: &str, owner: Option<(&str, bool)>| {
        let mut card = blank(None, id, 0);
        match owner {
            Some((owner, true)) => {
                card.kind = ThreadKind::Worker;
                card.parent = Some(goat2_contracts::ParentRef::new(owner.into(), "item".into()));
            }
            Some((owner, false)) => card.launched_by = Some(launch(owner, None, None)),
            None => {}
        }
        world.truth.insert((None, id.into()), card);
    };
    add("root", None);
    // Newer than the thread under test, so they fill the ten rows a launcher keeps.
    for i in 0..10 {
        add(&format!("a{i}"), Some(("root", false)));
    }
    add("quiet", Some(("root", false)));
    add("nested", Some(("quiet", false)));
    add("nested-child", Some(("nested", true)));
    world.count_children();
    for i in 0..10 {
        let card = world.truth.get_mut(&(None, format!("a{i}"))).unwrap();
        card.updated_at = "2027-01-01T00:00:00Z".into();
    }
    world.bootstrap();
    let held: BTreeSet<&str> = world.fold.held.keys().map(|k| k.1.as_str()).collect();
    assert_eq!(held, BTreeSet::from(["nested", "nested-child", "quiet"]));
    world.check("quiet");
    let key = (None, "nested-child".to_owned());
    let card = world.truth.get_mut(&key).unwrap();
    card.status = ThreadStatus::Running;
    card.active_run_id = Some("run".into());
    let named = world.fold.card(None, &world.truth[&key].clone()).unwrap();
    let named: Vec<&str> = named.iter().map(|(_, id)| id.as_str()).collect();
    assert_eq!(named, ["quiet", "nested"], "owners go out first");
    assert!(world.fold.held.is_empty());
}

#[test]
fn every_unread_thread_under_a_launcher_comes_in_one_read() {
    let mut world = World::new(1, 0);
    let mut add = |id: String, owner: Option<&str>, unread: bool| {
        let mut card = blank(None, &id, 0);
        card.launched_by = owner.map(|owner| launch(owner, None, None));
        card.unread = unread;
        world.truth.insert((None, id), card);
    };
    add("root".into(), None, false);
    for i in 0..10 {
        add(format!("a{i}"), Some("root"), false);
    }
    add("middle".into(), Some("root"), false);
    for i in 0..150 {
        add(format!("u{i}"), Some("middle"), true);
    }
    for i in 0..10 {
        world
            .truth
            .get_mut(&(None, format!("a{i}")))
            .unwrap()
            .updated_at = "2027-01-01T00:00:00Z".into();
    }
    world.bootstrap();
    let root = ((None, "root".to_owned()), false);
    assert_eq!(world.pages[&root].unread_count, 150);
    world.read(root, true);
    assert!(world.pages.values().all(|page| page.unread_count == 0));
    assert_eq!(world.client, world.truth);
}

#[test]
fn a_loop_in_copied_records_is_never_held() {
    let mut world = World::new(1, 0);
    for (id, by) in [("x", "y"), ("y", "x")] {
        let mut card = blank(None, id, 0);
        card.launched_by = Some(launch(by, None, None));
        world.truth.insert((None, id.into()), card);
    }
    world.bootstrap();
    assert!(world.fold.held.is_empty());
}
