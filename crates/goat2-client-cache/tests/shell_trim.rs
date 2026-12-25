//! The limit of the offline card list: the newest cards stay, and no saved cursor outlives the cards it describes.

mod support;

use goat2_client_cache::{
    CacheWrite, CardQueryFilter, ClientCache, ReadClass, ShellCardRecord, WriteClass,
};
use support::open_cache;

fn card(index: usize, archived: bool) -> ShellCardRecord {
    ShellCardRecord {
        machine_id: format!("m{}", index % 3),
        thread_id: format!("t{index:04}"),
        project_id: "p".into(),
        parent_thread_id: None,
        title: format!("Card {index}"),
        status: "idle".into(),
        running: false,
        needs_you: false,
        archived,
        updated_at_ms: index as i64,
        card_seq: 1,
        payload: b"{}".to_vec(),
        launcher_key: None,
        is_root: true,
        priority_flags: 0,
    }
}

fn write(cache: &ClientCache, op: CacheWrite) {
    cache.write(1, WriteClass::Essential, op).expect("write");
}

fn seed(cache: &ClientCache, cards: Vec<ShellCardRecord>) {
    write(cache, CacheWrite::UpsertShellCards { cards });
    for key in ["cursor:1:a", "cursor:1:b", "other"] {
        write(
            cache,
            CacheWrite::PutKv {
                key: key.into(),
                value: b"v".to_vec(),
                version: 1,
                updated_at_ms: 1,
                expires_at_ms: None,
            },
        );
    }
    write(
        cache,
        CacheWrite::TrimShellCards {
            keep: 200,
            clear_kv_prefix: "cursor:".into(),
        },
    );
}

fn has_kv(cache: &ClientCache, key: &str) -> bool {
    let found = cache.get_kv(1, ReadClass::Required, key, None).expect("kv");
    found.value.is_some()
}

fn ids(cache: &ClientCache) -> Vec<String> {
    let filter = CardQueryFilter::default();
    let page = cache
        .query_cards(1, ReadClass::Required, &filter, None, 256)
        .expect("cards");
    page.value.cards.into_iter().map(|c| c.thread_id).collect()
}

#[test]
fn the_newest_200_cards_stay_and_the_cursors_go() {
    let (_dir, _db, cache) = open_cache(1);
    seed(&cache, (0..230).map(|i| card(i, false)).collect());
    let left = ids(&cache);
    assert_eq!(left.len(), 200);
    assert_eq!(left.first().map(String::as_str), Some("t0229"));
    assert_eq!(left.last().map(String::as_str), Some("t0030"));
    assert!(!has_kv(&cache, "cursor:1:a") && !has_kv(&cache, "cursor:1:b"));
    assert!(has_kv(&cache, "other"));
    let summary = cache
        .shell_summary(1, ReadClass::Required)
        .expect("summary");
    assert_eq!(summary.value.total_cards, 200);
    assert!(cache.verify_consistency(1).expect("verify").is_empty());
}

#[test]
fn a_list_within_the_limit_keeps_its_cards_and_cursors() {
    let (_dir, _db, cache) = open_cache(1);
    seed(&cache, (0..200).map(|i| card(i, false)).collect());
    assert_eq!(ids(&cache).len(), 200);
    assert!(has_kv(&cache, "cursor:1:a") && has_kv(&cache, "cursor:1:b"));
}

#[test]
fn archived_cards_go_before_older_cards_that_are_not() {
    let (_dir, _db, cache) = open_cache(1);
    seed(&cache, (0..210).map(|i| card(i, i >= 205)).collect());
    let left = ids(&cache);
    assert_eq!(left.len(), 200);
    assert_eq!(left.first().map(String::as_str), Some("t0204"));
    assert_eq!(left.last().map(String::as_str), Some("t0005"));
}

#[test]
fn busy_children_do_not_push_out_the_rows_of_the_list() {
    let (_dir, _db, cache) = open_cache(1);
    let child = |i| ShellCardRecord {
        parent_thread_id: Some("t0000".into()),
        is_root: false,
        ..card(i, false)
    };
    let roots = (0..150).map(|i| card(i, false));
    seed(&cache, roots.chain((150..400).map(child)).collect());
    let left = ids(&cache);
    assert_eq!(left.len(), 200);
    assert_eq!(left.iter().filter(|id| id.as_str() < "t0150").count(), 150);
    assert_eq!(left.first().map(String::as_str), Some("t0399"));
}
