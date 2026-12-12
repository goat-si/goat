//! Seeded differential test: random card traffic (records, removals, environment id changes, clears) over a few ids
//! and machines, checked after every step against the full scan [select_child_cards] for every candidate list, plus
//! the notification rules and an index rebuilt from the held cards. The shape follows
//! `packages/client-runtime/src/goat2/threadRegistryChildIndex.test.ts` `runDifferential`.

use goat2_client_core::indexes::{child_list_key, encode_remote_machine_thread_id};
use goat2_client_core::{
    CardIndexes, ChildCard, HeldCard, IndexSizes, LaunchedBy, select_child_cards,
};
use std::collections::BTreeSet;

/// mulberry32, as in the TypeScript test.
struct Prng(u32);

impl Prng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    fn pick<T: Clone>(&mut self, values: &[T]) -> T {
        let at = (self.next() * values.len() as f64) as usize;
        values[at.min(values.len() - 1)].clone()
    }

    fn chance(&mut self, p: f64) -> bool {
        self.next() < p
    }
}

const HOST: &str = "uuid-h";
const THREAD_IDS: [&str; 7] = ["t0", "t1", "t2", "t3", "t4", "t5", "goat2-remote:uuid-a:t1"];
const NODES: [Option<&str>; 4] = [None, Some("uuid-a"), Some("uuid-b"), Some("uuid-c")];
const ENVS: [Option<&str>; 10] = [
    None,
    Some(""),
    Some(" uuid-a "),
    Some("uuid-b"),
    Some("uuid-c"),
    Some("goat2-local"),
    Some("uuid-h"),
    Some("env-h"),
    Some("pen-x"),
    Some("\u{a0}uuid-c\u{feff}"),
];

fn candidates() -> Vec<String> {
    let mut keys: Vec<String> = THREAD_IDS.iter().map(|id| (*id).to_owned()).collect();
    for id in THREAD_IDS {
        for node in NODES.iter().flatten() {
            keys.push(encode_remote_machine_thread_id(node, id));
        }
        // This host under its own node id reads no local children.
        keys.push(encode_remote_machine_thread_id(HOST, id));
    }
    keys.extend([
        "goat2-remote:uuid%2Da:t1".to_owned(),
        "t-absent".to_owned(),
        encode_remote_machine_thread_id("uuid-z", "t0"),
    ]);
    keys
}

fn random_card(rand: &mut Prng) -> ChildCard {
    let node = rand.pick(&NODES).map(str::to_owned);
    let running = rand.chance(0.5);
    let shape = rand.next();
    let mut card = ChildCard {
        id: rand.pick(&THREAD_IDS).to_owned(),
        node_id: node,
        parent_thread_id: None,
        launched_by: None,
        title: rand.pick(&["a", "b"]).to_owned(),
        status: if running { "running" } else { "idle" }.to_owned(),
        active_run_id: running.then(|| "run".to_owned()),
        active_run_started_at: None,
        latest_run_completed_at: None,
        latest_run_outcome: None,
        latest_answer_excerpt: rand.pick(&["x", "y"]).to_owned(),
        archived_at: rand.chance(0.05).then(|| "2026-12-12T00:00:00Z".to_owned()),
        fenced: rand.chance(0.05),
        needs_you_kind: rand.chance(0.1).then(|| "approval".to_owned()),
        open_asks: 0,
        provider_instance_id: "codex".to_owned(),
        model: "model".to_owned(),
    };
    let launch = |rand: &mut Prng| LaunchedBy {
        thread_id: rand.pick(&THREAD_IDS).to_owned(),
        environment_id: rand.pick(&ENVS).map(str::to_owned),
        via: Some(
            if rand.chance(0.1) {
                "thread_launch"
            } else {
                "delegate_task"
            }
            .to_owned(),
        ),
        kind: Some(
            if rand.chance(0.1) {
                "side_chat"
            } else {
                "launch"
            }
            .to_owned(),
        ),
    };
    if shape < 0.3 {
        card.parent_thread_id = Some(rand.pick(&THREAD_IDS).to_owned());
        // A parent wins over a launch.
        if shape < 0.05 {
            card.launched_by = Some(launch(rand));
        }
    } else if shape < 0.9 {
        card.launched_by = Some(launch(rand));
    }
    card
}

/// What a child row shows of a card, for the "row changed, so told" rule (a subset of the view the indexes compare).
fn row(card: &ChildCard) -> (&str, &str, Option<&str>, Option<&str>) {
    (
        &card.title,
        &card.status,
        card.active_run_id.as_deref(),
        card.needs_you_kind.as_deref(),
    )
}

fn keys_of(list: &[HeldCard]) -> Vec<(Option<String>, String)> {
    list.iter()
        .map(|h| (h.card.node_id.clone(), h.card.id.clone()))
        .collect()
}

fn without_follows(sizes: IndexSizes) -> IndexSizes {
    IndexSizes {
        following_bots: 0,
        followed_rows: 0,
        followed_threads: 0,
        followers: 0,
        ..sizes
    }
}

fn run(seed: u32, steps: usize) {
    let mut rand = Prng(seed);
    let candidates = candidates();
    let mut indexes = CardIndexes::new(Some(HOST));
    let mut told_since_drain: BTreeSet<String> = BTreeSet::new();
    for step in 0..steps {
        let at = format!("seed {seed} step {step}");
        let before: Vec<Vec<HeldCard>> = candidates
            .iter()
            .map(|key| indexes.child_cards(key))
            .collect();
        let op = rand.next();
        let mut single_record = false;
        let told = if op < 0.6 {
            let count = 1 + (rand.next() * 4.0) as usize;
            single_record = count == 1;
            indexes.record_cards((0..count).map(|_| random_card(&mut rand)).collect())
        } else if op < 0.88 {
            let held = indexes.held_cards();
            if held.is_empty() {
                continue;
            }
            let gone = rand.pick(&held).card;
            indexes.remove_card(&gone.id, gone.node_id.as_deref())
        } else if op < 0.98 {
            indexes.set_environment_id(rand.pick(&[
                None,
                Some("env-h"),
                Some(" uuid-a "),
                Some("pen-x"),
            ]))
        } else {
            indexes.clear_cards()
        };
        let told_lists: BTreeSet<&str> = told.child_lists.iter().map(String::as_str).collect();
        told_since_drain.extend(told.child_lists.iter().cloned());

        let held: Vec<ChildCard> = indexes.held_cards().into_iter().map(|h| h.card).collect();
        for (key, previous) in candidates.iter().zip(&before) {
            let actual = indexes.child_cards(key);
            let scanned = select_child_cards(&held, key, Some(HOST), indexes.environment_id());
            let listed: Vec<&ChildCard> = actual.iter().map(|h| &h.card).collect();
            assert_eq!(listed, scanned, "{at} list {key}");
            let is_told = told_lists.contains(child_list_key(key).as_str());
            let objects_changed = previous
                .iter()
                .map(|h| h.rev)
                .ne(actual.iter().map(|h| h.rev));
            let members_changed = keys_of(previous) != keys_of(&actual);
            let row_changed = !members_changed
                && previous
                    .iter()
                    .zip(&actual)
                    .any(|(a, b)| row(&a.card) != row(&b.card));
            if members_changed {
                assert!(is_told, "{at}: {key} changed members but was not told");
            }
            if row_changed && single_record {
                assert!(is_told, "{at}: {key} row changed but was not told");
            }
            if is_told {
                assert!(objects_changed, "{at}: {key} told but unchanged");
            }
        }
        // A told key is canonical and names a list whose cards changed (lists outside the candidates included).
        for key in &told.child_lists {
            assert_eq!(
                &child_list_key(key),
                key,
                "{at}: told key {key} is canonical"
            );
        }

        // The incrementally kept index equals one built from the held cards.
        let mut fresh = CardIndexes::new(Some(HOST));
        fresh.set_environment_id(indexes.environment_id());
        fresh.record_cards(held.clone());
        assert_eq!(
            without_follows(fresh.inspect()),
            without_follows(indexes.inspect()),
            "{at}: index sizes"
        );
        for key in &candidates {
            let rebuilt: Vec<ChildCard> =
                fresh.child_cards(key).into_iter().map(|h| h.card).collect();
            let kept: Vec<ChildCard> = indexes
                .child_cards(key)
                .into_iter()
                .map(|h| h.card)
                .collect();
            assert_eq!(rebuilt, kept, "{at}: rebuilt list {key}");
        }

        if rand.chance(0.3) {
            let drained = indexes.drain_notifications();
            let expected: Vec<String> = std::mem::take(&mut told_since_drain).into_iter().collect();
            assert_eq!(
                drained.child_lists, expected,
                "{at}: drain is the union of told keys"
            );
            assert!(!indexes.has_pending_notifications());
        }
    }
    let empty = indexes.clear_cards();
    assert!(
        indexes.child_cards("t0").is_empty() && indexes.card_count() == 0,
        "{empty:?}"
    );
    assert_eq!(without_follows(indexes.inspect()), IndexSizes::default());
}

#[test]
fn incremental_lists_match_a_full_scan_under_seeded_traffic() {
    for seed in [
        1,
        7,
        42,
        2026,
        0xdead_beef,
        31_337,
        5,
        99,
        123_456,
        8_675_309,
        11,
        600,
    ] {
        run(seed, 400);
    }
}
