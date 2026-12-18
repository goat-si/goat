use super::*;
use goat2_contracts::ThreadCard;

const CARD: &str = include_str!("../../goat2-contracts/tests/fixtures/thread_card/example.json");
/// 2026-12-08T00:00:00Z, the first second of a 30 s bucket.
const T0: i64 = 1_796_688_000;

fn at(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn card(id: &str, status: &str, title: &str, secs: i64) -> ThreadCard {
    let mut v: serde_json::Value = serde_json::from_str(CARD).unwrap();
    v["id"] = id.into();
    v["status"] = status.into();
    v["title"] = title.into();
    v["updatedAt"] = at(secs).into();
    if status == "needs_you" {
        v["needsYou"] = serde_json::json!({"kind": "approval", "summary": "Run cargo test?"});
        v["needsYouAt"] = at(secs).into();
    }
    serde_json::from_value(v).unwrap()
}

/// Deterministic 64-bit LCG for the synthetic fleet.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
}

fn apply_all(dir: &mut LiveHeadDirectory, deltas: &[LiveHeadDelta]) {
    for d in deltas {
        dir.apply_delta(d).unwrap();
    }
}

#[test]
fn only_live_cards_project_and_titles_are_cut_on_whole_characters() {
    assert_eq!(LiveHead::from_card(&card("a", "idle", "x", T0)), None);
    assert_eq!(LiveHead::from_card(&card("a", "failed", "x", T0)), None);
    let r = LiveHead::from_card(&card("a", "running", "x", T0 + 29)).unwrap();
    assert_eq!(r.status, LiveHeadStatus::Running);
    assert_eq!(r.activity_bucket_30s, (T0 as u64) / 30);
    assert_eq!(r.needs_you_kind, None);

    let mut idle_with_run = card("b", "idle", "x", T0);
    idle_with_run.active_run_id = Some(goat2_contracts::RunId::new("run-1"));
    assert_eq!(
        LiveHead::from_card(&idle_with_run).unwrap().status,
        LiveHeadStatus::Running
    );

    let mut fenced: serde_json::Value =
        serde_json::to_value(card("c", "running", "x", T0)).unwrap();
    fenced["fenced"] = serde_json::json!({"at": at(T0), "reason": "log_write_failed"});
    let fenced: ThreadCard = serde_json::from_value(fenced).unwrap();
    assert!(fenced.fenced.is_some());
    assert_eq!(LiveHead::from_card(&fenced), None);

    let n = LiveHead::from_card(&card("d", "needs_you", "x", T0)).unwrap();
    assert_eq!(n.status, LiveHeadStatus::NeedsYou);
    assert_eq!(n.needs_you_kind.as_deref(), Some("approval"));
    assert_eq!(
        n.request_hash.as_ref().map(String::len),
        Some(REQUEST_HASH_HEX_LEN)
    );

    let long = "한국어 제목과 이모지 🐐🐐 그리고 아주 긴 설명이 계속 이어지는 스레드 제목입니다 정말로 길어요";
    let h = LiveHead::from_card(&card("e", "running", &format!("  {long}\n"), T0)).unwrap();
    assert_eq!(h.title_short.chars().count(), LIVE_HEAD_TITLE_MAX_CHARS);
    assert!(long.starts_with(&h.title_short));
    let ctl = LiveHead::from_card(&card("f", "running", "a\tb\u{7}c", T0)).unwrap();
    assert_eq!(ctl.title_short, "a b c");
}

#[test]
fn token_streaming_inside_a_bucket_never_advances_seq_or_hash() {
    let mut t = LiveHeadTracker::new("m1", 1, DEFAULT_LIVE_HEADS_PER_MACHINE);
    let mut c = card("a", "running", "Streaming run", T0);
    let first = t.card_changed(&c).expect("a new live thread is a change");
    assert_eq!(first.digest_seq, 1);
    let (seq, hash) = (t.digest_seq(), t.content_hash());
    for i in 0..1_000u64 {
        c.card_seq += 1;
        c.applied_seq += 1;
        c.latest_answer_excerpt = format!("token {i}");
        c.updated_at = at(T0 + (i % 30) as i64);
        assert_eq!(t.card_changed(&c), None, "update {i} churned the digest");
    }
    assert_eq!((t.digest_seq(), t.content_hash()), (seq, hash));

    c.updated_at = at(T0 + 30);
    let next = t.card_changed(&c).expect("a new bucket is one change");
    assert_eq!((next.digest_seq, next.added_or_updated.len()), (2, 1));
}

#[test]
fn the_cap_ranks_needs_you_first_and_counts_overflow_honestly() {
    let mut t = LiveHeadTracker::new("m1", 1, 4);
    for (i, id) in ["r1", "r2", "r3"].iter().enumerate() {
        t.card_changed(&card(id, "running", "r", T0 + 30 * i as i64));
    }
    for id in ["n1", "n2", "n3"] {
        t.card_changed(&card(id, "needs_you", "n", T0));
    }
    let d = t.digest();
    let ids: Vec<&str> = d.heads.iter().map(|h| h.thread_id.as_str()).collect();
    assert_eq!(ids, ["n1", "n2", "n3", "r3"]);
    assert_eq!(d.overflow, 2);
    assert_eq!(d.content_hash, live_heads_hash(&d.heads, 2));

    let delta = t.card_removed(&ThreadId::new("n2")).unwrap();
    assert_eq!(delta.removed_ids, ["n2"]);
    assert_eq!(
        delta
            .added_or_updated
            .iter()
            .map(|h| h.thread_id.as_str())
            .collect::<Vec<_>>(),
        ["r2"]
    );
    assert_eq!(delta.overflow, 1);
    assert_eq!(
        t.card_changed(&card("n1", "idle", "n", T0))
            .unwrap()
            .removed_ids,
        ["n1"]
    );
    assert_eq!(t.digest().overflow, 0);
    assert_eq!(t.live_count(), 4);
    // A thread that was never live changes nothing.
    assert_eq!(t.card_changed(&card("z", "idle", "z", T0)), None);
    assert_eq!(t.card_removed(&ThreadId::new("z")), None);
}

#[test]
fn the_directory_applies_strictly_in_order_and_refuses_what_does_not_hash() {
    let mut t = LiveHeadTracker::new("m1", 7, 8);
    let mut dir = LiveHeadDirectory::new(4);
    assert!(dir.needs_pull("m1", &t.content_hash()));
    dir.apply_digest(t.digest()).unwrap();
    assert!(!dir.needs_pull("m1", &t.content_hash()));
    assert!(!dir.observe_poke(&t.poke()));

    let d1 = t.card_changed(&card("a", "running", "a", T0)).unwrap();
    let d2 = t.card_changed(&card("b", "needs_you", "b", T0)).unwrap();
    let d3 = t.card_removed(&ThreadId::new("a")).unwrap();
    assert!(dir.observe_poke(&t.poke()));
    dir.apply_delta(&d1).unwrap();
    assert_eq!(dir.apply_delta(&d3), Err(LiveHeadError::Gap));
    dir.apply_delta(&d2).unwrap();
    assert_eq!(dir.apply_delta(&d1), Err(LiveHeadError::Stale));
    assert_eq!(dir.apply_delta(&d2), Err(LiveHeadError::Stale));
    dir.apply_delta(&d3).unwrap();
    assert!(!dir.observe_poke(&t.poke()));
    assert_eq!(
        dir.machine("m1").unwrap().heads,
        t.digest()
            .heads
            .into_iter()
            .map(|h| (h.thread_id.clone(), h))
            .collect()
    );

    // A stale poke never asks for a pull, even with another hash.
    let mut old = t.poke();
    old.digest_seq = 1;
    old.content_hash = [9; 32];
    assert!(!dir.observe_poke(&old));

    // Tampered delta: refused, nothing changes.
    let before = dir.machine("m1").unwrap().clone();
    let mut bad = t.card_changed(&card("c", "running", "c", T0)).unwrap();
    bad.added_or_updated[0].title_short = "forged".into();
    assert_eq!(dir.apply_delta(&bad), Err(LiveHeadError::HashMismatch));
    assert_eq!(dir.machine("m1").unwrap(), &before);

    // Tampered digest and an older digest are refused; a newer epoch replaces whatever the hub held.
    let mut forged = t.digest();
    forged.overflow += 1;
    assert_eq!(dir.apply_digest(forged), Err(LiveHeadError::HashMismatch));
    let mut older = t.digest();
    older.digest_seq = 2;
    older.content_hash = live_heads_hash(&older.heads, older.overflow);
    assert_eq!(dir.apply_digest(older), Err(LiveHeadError::Stale));
    let restarted = LiveHeadTracker::new("m1", 8, 8);
    dir.apply_digest(restarted.digest()).unwrap();
    assert_eq!(dir.machine("m1").unwrap().digest_seq, 0);
    assert!(dir.machine("m1").unwrap().heads.is_empty());
    assert_eq!(dir.apply_delta(&d1), Err(LiveHeadError::Stale));

    let mut dup = t.digest();
    dup.store_epoch = 9;
    dup.heads.push(dup.heads[0].clone());
    assert!(matches!(
        dir.apply_digest(dup),
        Err(LiveHeadError::DuplicateHead(_))
    ));
    assert!(dir.remove_machine("m1"));
    assert_eq!(dir.apply_delta(&d1), Err(LiveHeadError::Gap));
}

#[test]
fn the_directory_refuses_a_machine_past_its_cap_and_oversized_heads() {
    let mut dir = LiveHeadDirectory::new(1);
    dir.apply_digest(LiveHeadTracker::new("m1", 1, 4).digest())
        .unwrap();
    assert_eq!(
        dir.apply_digest(LiveHeadTracker::new("m2", 1, 4).digest()),
        Err(LiveHeadError::Full)
    );
    let mut t = LiveHeadTracker::new("m1", 2, 4);
    t.card_changed(&card("a", "running", "a", T0));
    let mut d = t.digest();
    d.heads[0].title_short = "x".repeat(LIVE_HEAD_TITLE_MAX_CHARS + 1);
    assert!(matches!(
        dir.apply_digest(d),
        Err(LiveHeadError::InvalidHead(_))
    ));
}

#[test]
fn wire_form_round_trips_with_a_hex_hash() {
    let mut t = LiveHeadTracker::new("m1", 3, 8);
    let delta = t.card_changed(&card("a", "needs_you", "a", T0)).unwrap();
    let json = serde_json::to_value(&delta).unwrap();
    assert_eq!(json["contentHash"].as_str().unwrap().len(), 64);
    assert!(json["addedOrUpdated"][0]["activityBucket30s"].is_u64());
    assert_eq!(
        serde_json::from_value::<LiveHeadDelta>(json).unwrap(),
        delta
    );
    let digest = t.digest();
    let back: LiveHeadDigest =
        serde_json::from_str(&serde_json::to_string(&digest).unwrap()).unwrap();
    assert_eq!(back, digest);
    let poke = serde_json::to_string(&t.poke()).unwrap();
    assert!(poke.len() < 160, "poke is {} bytes", poke.len());
    assert!(
        serde_json::from_str::<LiveHeadPoke>(
            &poke.replace("\"contentHash\":\"", "\"contentHash\":\"Z")
        )
        .is_err()
    );
    assert_eq!(parse_hash(&"ab".repeat(32)), Some([0xab; 32]));
    assert_eq!(parse_hash(&"AB".repeat(32)), None);
}

#[test]
fn random_changes_replayed_as_deltas_match_the_trackers_digest() {
    let mut rng = Lcg(42);
    let mut t = LiveHeadTracker::new("m1", 1, 16);
    let mut dir = LiveHeadDirectory::new(4);
    dir.apply_digest(t.digest()).unwrap();
    let statuses = ["running", "needs_you", "idle", "failed"];
    for step in 0..5_000i64 {
        let id = format!("t{}", rng.next() % 64);
        let delta = if rng.next().is_multiple_of(10) {
            t.card_removed(&ThreadId::new(id))
        } else {
            let s = statuses[(rng.next() % 4) as usize];
            t.card_changed(&card(&id, s, "t", T0 + step))
        };
        if let Some(d) = delta {
            dir.apply_delta(&d).unwrap();
        }
    }
    let m = dir.machine("m1").unwrap();
    let digest = t.digest();
    assert_eq!(
        (m.digest_seq, m.overflow, m.content_hash),
        (digest.digest_seq, digest.overflow, digest.content_hash)
    );
    assert_eq!(m.heads.values().cloned().collect::<Vec<_>>(), digest.heads);
}

/// 60 busy machines with 1,000 live threads between them (FLEET-P2 gate).
#[test]
fn sixty_busy_machines_with_a_thousand_live_threads() {
    const MACHINES: usize = 60;
    const THREADS: usize = 1_000;
    let mut rng = Lcg(7);
    let providers = ["codex", "claude", "cursor-agent", "opencode"];
    let words = [
        "Fix", "fleet", "live", "heads", "digest", "리뷰", "migrate", "store", "Pen 2", "relay",
        "flake", "UI",
    ];
    let mut trackers: Vec<LiveHeadTracker> = (0..MACHINES)
        .map(|m| {
            LiveHeadTracker::new(
                format!("node{m:02}abcdefghijklmnopq"),
                1_796_688_000_000,
                DEFAULT_LIVE_HEADS_PER_MACHINE,
            )
        })
        .collect();
    let mut cards: Vec<(usize, ThreadCard)> = Vec::with_capacity(THREADS);
    for i in 0..THREADS {
        let m = i % MACHINES;
        // Every machine's first thread runs; about one in five of the rest needs you.
        let status = if i >= MACHINES && rng.next().is_multiple_of(5) {
            "needs_you"
        } else {
            "running"
        };
        let title: Vec<&str> = (0..8)
            .map(|_| words[(rng.next() % words.len() as u64) as usize])
            .collect();
        let mut v = serde_json::to_value(card(
            &format!("thr_{i:04}{:022}", rng.next()),
            status,
            &title.join(" "),
            T0,
        ))
        .unwrap();
        v["engine"]["providerInstanceId"] = providers[i % providers.len()].into();
        if i % 3 == 0 {
            v["parent"] = serde_json::json!({"threadId": format!("thr_parent{:020}", rng.next()), "byItemId": "item-1"});
        }
        if i % 4 == 0 {
            v["launchedBy"] = serde_json::json!({"kind": "launch", "threadId": "thr_launcher", "environmentId": "node00abcdefghijklmnopq", "environmentLabel": null, "threadTitle": null});
        }
        if i % 7 == 0 {
            v["unread"] = true.into();
        }
        let c: ThreadCard = serde_json::from_value(v).unwrap();
        assert!(trackers[m].card_changed(&c).is_some());
        cards.push((m, c));
    }

    // Size: what a hub pulls for the whole fleet once.
    let digests: Vec<LiveHeadDigest> = trackers.iter().map(LiveHeadTracker::digest).collect();
    let raw: usize = digests
        .iter()
        .map(|d| serde_json::to_vec(d).unwrap().len())
        .sum();
    let heads: usize = digests.iter().map(|d| d.heads.len()).sum();
    let pokes: usize = trackers
        .iter()
        .map(|t| serde_json::to_vec(&t.poke()).unwrap().len())
        .sum();
    println!(
        "live_heads fleet: {MACHINES} machines, {heads} heads, {raw} B raw digests ({} B/head), {pokes} B of pokes",
        raw / heads
    );
    assert_eq!(heads, THREADS);
    assert!(digests.iter().all(|d| d.overflow == 0));
    assert!((150_000..=260_000).contains(&raw), "raw digests {raw} B");

    // 1,000 token-streaming updates inside the bucket: zero churn anywhere.
    let before: Vec<(u64, [u8; 32])> = trackers
        .iter()
        .map(|t| (t.digest_seq(), t.content_hash()))
        .collect();
    let mut churn = 0;
    for k in 0..1_000usize {
        let (m, c) = &mut cards[(rng.next() % THREADS as u64) as usize];
        c.card_seq += 1;
        c.latest_answer_excerpt = format!("streamed token {k}");
        c.updated_at = at(T0 + (k % 30) as i64);
        churn += usize::from(trackers[*m].card_changed(c).is_some());
    }
    let after: Vec<(u64, [u8; 32])> = trackers
        .iter()
        .map(|t| (t.digest_seq(), t.content_hash()))
        .collect();
    println!("live_heads fleet: {churn} digest changes over 1000 token updates");
    assert_eq!(churn, 0);
    assert_eq!(before, after);

    // A hub with zero card links: pokes, pulls on mismatch only, and sees every busy machine.
    let mut dir = LiveHeadDirectory::new(crate::MAX_FLEET_MACHINES);
    let mut pulls = 0;
    for t in &trackers {
        if dir.observe_poke(&t.poke()) {
            dir.apply_digest(t.digest()).unwrap();
            pulls += 1;
        }
    }
    assert_eq!(pulls, MACHINES);
    assert!(trackers.iter().all(|t| !dir.observe_poke(&t.poke())));
    let running_machines: BTreeSet<&str> = dir
        .rows()
        .filter(|(_, h)| h.status == LiveHeadStatus::Running)
        .map(|(n, _)| n)
        .collect();
    println!(
        "live_heads fleet: {}/{MACHINES} busy machines visible with 0 card links",
        running_machines.len()
    );
    assert_eq!(running_machines.len(), MACHINES);
    assert_eq!(dir.rows().count(), THREADS);

    // One machine moves on: one poke, one delta, nothing else pulls.
    let (m, c) = &mut cards[0];
    c.updated_at = at(T0 + 31);
    let delta = trackers[*m].card_changed(c).unwrap();
    apply_all(&mut dir, &[delta]);
    assert!(trackers.iter().all(|t| !dir.observe_poke(&t.poke())));
}

#[test]
fn a_newer_poke_with_the_held_hash_moves_the_version_up_so_deltas_follow_on() {
    // Restart with the same published content: same hash, new epoch.
    let mut t = LiveHeadTracker::new("m1", 1, 8);
    t.card_changed(&card("a", "running", "a", T0));
    let mut dir = LiveHeadDirectory::new(4);
    dir.apply_digest(t.digest()).unwrap();
    let mut restarted = LiveHeadTracker::new("m1", 2, 8);
    restarted.card_changed(&card("a", "running", "a", T0));
    assert_eq!(restarted.content_hash(), t.content_hash());
    assert!(!dir.observe_poke(&restarted.poke()));
    assert_eq!(dir.machine("m1").unwrap().store_epoch, 2);
    let next = restarted
        .card_changed(&card("b", "needs_you", "b", T0))
        .unwrap();
    dir.apply_delta(&next).unwrap();
    assert!(!dir.observe_poke(&restarted.poke()));

    // A -> B -> A while the hub missed both changes.
    let mut t = LiveHeadTracker::new("m2", 1, 8);
    t.card_changed(&card("a", "running", "a", T0));
    dir.apply_digest(t.digest()).unwrap();
    t.card_changed(&card("a", "needs_you", "a", T0)).unwrap();
    t.card_changed(&card("a", "running", "a", T0)).unwrap();
    assert!(!dir.observe_poke(&t.poke()));
    assert_eq!(dir.machine("m2").unwrap().digest_seq, t.digest_seq());
    let d = t.card_changed(&card("c", "running", "c", T0)).unwrap();
    dir.apply_delta(&d).unwrap();
}

#[test]
fn oversized_or_duplicated_deltas_are_refused_before_anything_changes() {
    let mut t = LiveHeadTracker::new("m1", 1, 8);
    let mut dir = LiveHeadDirectory::new(4);
    dir.apply_digest(t.digest()).unwrap();
    let good = t.card_changed(&card("a", "running", "a", T0)).unwrap();
    let before = dir.machine("m1").unwrap().clone();

    let mut many = good.clone();
    many.removed_ids = (0..=MAX_LIVE_HEADS_PER_MACHINE)
        .map(|i| format!("x{i}"))
        .collect();
    assert_eq!(dir.apply_delta(&many), Err(LiveHeadError::TooManyHeads));
    let mut long = good.clone();
    long.removed_ids = vec!["x".repeat(MAX_LIVE_HEAD_ID_BYTES + 1)];
    assert!(matches!(
        dir.apply_delta(&long),
        Err(LiveHeadError::InvalidHead(_))
    ));
    let mut dup = good.clone();
    dup.added_or_updated.push(dup.added_or_updated[0].clone());
    assert!(matches!(
        dir.apply_delta(&dup),
        Err(LiveHeadError::DuplicateHead(_))
    ));
    let mut both = good.clone();
    both.removed_ids = vec!["a".into()];
    assert!(matches!(
        dir.apply_delta(&both),
        Err(LiveHeadError::DuplicateHead(_))
    ));
    assert_eq!(dir.machine("m1").unwrap(), &before);
    dir.apply_delta(&good).unwrap();
}

#[test]
fn a_reset_that_finds_the_same_heads_changes_nothing_and_a_real_change_is_one_applicable_delta() {
    let cards = vec![
        card("t-a", "running", "Alpha", T0),
        card("t-b", "needs_you", "Beta", T0 + 5),
        card("t-c", "idle", "Gamma", T0),
    ];
    let mut tracker = LiveHeadTracker::new("node-a", 7, 64);
    let first = tracker.reset(cards.iter()).expect("two live heads publish");
    let mut dir = LiveHeadDirectory::new(8);
    dir.apply_digest(tracker.digest()).unwrap();
    let (seq, hash) = (tracker.digest_seq(), tracker.content_hash());
    assert_eq!(first.added_or_updated.len(), 2);
    // a rebuild over the same store (token streaming moved updatedAt inside the bucket) is silent
    let mut streamed = cards.clone();
    streamed[0].updated_at = at(T0 + 20);
    assert!(tracker.reset(streamed.iter()).is_none());
    assert_eq!((tracker.digest_seq(), tracker.content_hash()), (seq, hash));
    // a thread finishing is one delta the hub applies in order
    streamed[0].status = goat2_contracts::ThreadStatus::Idle;
    let delta = tracker
        .reset(streamed.iter())
        .expect("t-a left the live set");
    assert_eq!(delta.removed_ids, vec!["t-a".to_owned()]);
    dir.apply_delta(&delta).unwrap();
    assert!(!dir.needs_pull("node-a", &tracker.content_hash()));
}

#[test]
fn held_heads_project_to_the_fleet_contract_with_the_same_json() {
    let mut tracker = LiveHeadTracker::new("node-a", 7, 64);
    tracker.card_changed(&card("t-b", "needs_you", "Beta", T0));
    let mut dir = LiveHeadDirectory::new(8);
    dir.apply_digest(tracker.digest()).unwrap();
    let fleet = dir.machine("node-a").unwrap().to_fleet();
    let digest = serde_json::to_value(tracker.digest()).unwrap();
    let wire = serde_json::to_value(&fleet).unwrap();
    assert_eq!(wire["heads"], digest["heads"]);
    assert_eq!(wire["contentHash"], digest["contentHash"]);
    assert_eq!(wire["digestSeq"], 1);
    let back: goat2_contracts::FleetLiveHeads = serde_json::from_value(wire).unwrap();
    assert_eq!(back, fleet);
}

#[test]
fn a_hub_holding_a_recent_version_catches_up_from_kept_deltas_alone() {
    let mut t = LiveHeadTracker::new("m", 7, 64);
    t.card_changed(&card("a", "running", "a", T0));
    t.card_changed(&card("b", "needs_you", "b", T0));
    let mut hub = LiveHeadDirectory::new(4);
    hub.apply_digest(t.digest()).unwrap();
    let held = t.digest_seq();
    assert_eq!(t.deltas_since(7, held), None, "nothing new");

    // An activity bucket tick moves one head: the catch-up carries that head only.
    t.card_changed(&card("a", "running", "a", T0 + 30));
    t.card_changed(&card("c", "running", "c", T0 + 31));
    let deltas = t.deltas_since(7, held).expect("kept");
    assert_eq!(deltas.len(), 2);
    assert_eq!(deltas[0].added_or_updated.len(), 1);
    let delta_bytes: usize = deltas
        .iter()
        .map(|d| serde_json::to_vec(d).unwrap().len())
        .sum();
    let digest_bytes = serde_json::to_vec(&t.digest()).unwrap().len();
    assert!(
        delta_bytes < digest_bytes,
        "{delta_bytes} >= {digest_bytes}"
    );
    apply_all(&mut hub, &deltas);
    let m = hub.machine("m").unwrap();
    assert_eq!(
        (m.digest_seq, m.content_hash),
        (t.digest_seq(), t.content_hash())
    );

    // Another epoch, or a version older than the kept deltas, needs the whole digest.
    assert_eq!(t.deltas_since(6, held), None);
    for n in 0..(KEPT_LIVE_HEAD_DELTAS as i64 + 4) {
        t.card_changed(&card("a", "running", "a", T0 + 60 + 30 * n));
    }
    assert_eq!(t.deltas_since(7, held), None, "fell out of the kept deltas");
    let recent = t.digest_seq() - KEPT_LIVE_HEAD_DELTAS as u64;
    assert_eq!(
        t.deltas_since(7, recent).map(|d| d.len()),
        Some(KEPT_LIVE_HEAD_DELTAS)
    );
}

#[test]
fn a_delta_batch_applies_as_one_change_or_not_at_all() {
    let mut t = LiveHeadTracker::new("m", 7, 64);
    t.card_changed(&card("a", "running", "a", T0));
    let mut hub = LiveHeadDirectory::new(4);
    hub.apply_digest(t.digest()).unwrap();
    let held = hub.machine("m").unwrap().clone();
    let mut deltas = vec![
        t.card_changed(&card("b", "running", "b", T0)).unwrap(),
        t.card_changed(&card("c", "running", "c", T0)).unwrap(),
    ];
    // A broken second delta: nothing changes, not even the first one.
    let mut broken = deltas.clone();
    broken[1].content_hash = [0; 32];
    assert_eq!(hub.apply_deltas(&broken), Err(LiveHeadError::HashMismatch));
    assert_eq!(hub.machine("m").unwrap(), &held);
    // Another machine's delta in the batch is refused the same way.
    let mut mixed = deltas.clone();
    mixed[1].node_id = "other".into();
    assert_eq!(hub.apply_deltas(&mixed), Err(LiveHeadError::InvalidNode));
    assert_eq!(hub.machine("m").unwrap(), &held);
    // The whole batch applies; applied again, it is all held already and changes nothing.
    assert_eq!(hub.apply_deltas(&deltas), Ok(true));
    assert_eq!(hub.machine("m").unwrap().content_hash, t.content_hash());
    assert_eq!(hub.apply_deltas(&deltas), Ok(false));
    deltas.clear();
    assert_eq!(hub.apply_deltas(&deltas), Ok(false));
}
