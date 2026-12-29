//! Page family behaviour end to end through the dream engine: 6,000-character part-page
//! rollover, history-page rollover, routing away from `concepts/general.md`, and healing after an
//! interrupted family commit.

use std::fs;

use goat2_contracts::{MemoryDreamStatus, MemoryEpisodicRetention};
use goat2_memory::parts::FamilyMember;

use super::page_family::{FamilyFile, MAIN_HISTORY_ENTRIES, PAGE_CURRENT_BUDGET_CHARS, PageFamily};
use super::tests::{det_opts, open_test_service, write_doc};
use super::*;

fn letters(i: usize) -> String {
    format!(
        "{}{}",
        (b'a' + (i / 26) as u8) as char,
        (b'a' + (i % 26) as u8) as char
    )
}

/// A claim of ~190 chars whose fact key is `relay<xy>-port`.
fn relay_claim(i: usize, port: u32) -> String {
    format!(
        "relay{} port: {port} carries the internal pipeline traffic between the staging builders and the artifact cache, documented in the operations notebook",
        letters(i)
    )
}

fn page_with_claims(n: usize) -> String {
    let mut s = String::from(
        "---\nid: 01JE9A0000000000000000PAGE\nkind: project\ntitle: goat2\n---\n\n## Current\n",
    );
    for i in 0..n {
        s.push_str(&format!(
            "<!-- fact:relay{}-port observed:2026-11-01 src:user -->\n- {}\n",
            letters(i),
            relay_claim(i, 9000)
        ));
    }
    s
}

fn current_section(page: &str) -> String {
    let rest = &page[page.find("## Current").expect(page)..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |e| e + 3);
    rest[..end].to_owned()
}

fn episodic(svc: &MemoryService, date: &str, body: &str) {
    let dir = svc.memory_root().join("episodic").join(date);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("home-mac.md"),
        format!("# Episodic Log — {date} (device: home-mac)\n\n{body}"),
    )
    .unwrap();
}

fn user_entry(id: &str, date: &str, bullet: &str) -> String {
    format!("<!-- e:{id} src:user observed:{date} scope:shared -->\n- {bullet}\n\n")
}

fn seed_user_claim(svc: &MemoryService, date: &str, heading: &str, id: &str, bullet: &str) {
    episodic(
        svc,
        date,
        &format!("## {heading}\n{}", user_entry(id, date, bullet)),
    );
}

async fn dream(svc: &MemoryService) {
    let res = svc
        .run_transactional_dream_now(det_opts(false))
        .await
        .unwrap();
    assert_eq!(res.report.status, MemoryDreamStatus::Completed, "{res:?}");
}

async fn read(svc: &MemoryService, path: &str) -> Option<String> {
    match svc.read_file(path.to_owned(), false).await {
        Ok(doc) => Some(doc.content),
        Err(MemoryError::NotFound { .. }) => None,
        Err(e) => panic!("{path}: {e}"),
    }
}

fn file(path: &str, member: Option<FamilyMember>, content: &str) -> FamilyFile {
    FamilyFile {
        path: path.to_owned(),
        member,
        content: content.to_owned(),
        revision: Some("r".to_owned()),
    }
}

fn family_write(path: &str, base: &str, new: &str) -> FamilyWrite {
    FamilyWrite {
        req: EditRequest {
            path: path.to_owned(),
            content: new.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: DREAM_ACTOR.to_owned(),
            source: None,
        },
        base_sha256: sha256_str_hex(base),
        new_sha256: sha256_str_hex(new),
        archive_entries: Vec::new(),
        retire: false,
    }
}

#[tokio::test]
async fn oversized_page_rolls_into_part_pages_and_corrections_reach_them() {
    let (_dir, svc, _) = open_test_service(true);
    write_doc(&svc, "projects/goat2.md", &page_with_claims(40)).await;
    seed_user_claim(
        &svc,
        "2026-12-05",
        "10:00 UTC · thread:t1 · project:goat2",
        "01JE9A00000000000000000001",
        &relay_claim(40, 9100),
    );
    dream(&svc).await;

    let main = read(&svc, "projects/goat2.md").await.unwrap();
    let part2 = read(&svc, "projects/goat2/part-2.md")
        .await
        .expect("part 2 written");
    assert!(
        current_section(&main).chars().count() <= PAGE_CURRENT_BUDGET_CHARS + 200,
        "{main}"
    );
    assert!(
        main.contains("Continued in: [part 2](goat2/part-2.md)"),
        "{main}"
    );
    assert!(part2.contains("parent: projects/goat2.md"), "{part2}");
    assert!(
        part2.contains("Continued from: [goat2](../goat2.md)"),
        "{part2}"
    );
    // Lossless: every claim is in exactly one file.
    for i in 0..=40 {
        let claim = relay_claim(i, if i == 40 { 9100 } else { 9000 });
        assert_eq!(
            main.matches(&claim).count() + part2.matches(&claim).count(),
            1,
            "claim {i}"
        );
    }
    assert!(part2.contains(&relay_claim(40, 9100)));

    // A correction of a claim living on part 2 supersedes it there and records history on main.
    let moved = (0..40)
        .find(|i| part2.contains(&relay_claim(*i, 9000)))
        .unwrap();
    seed_user_claim(
        &svc,
        "2026-12-06",
        "11:00 UTC · thread:t1 · project:goat2",
        "01JE9A00000000000000000002",
        &relay_claim(moved, 7777),
    );
    dream(&svc).await;
    let main2 = read(&svc, "projects/goat2.md").await.unwrap();
    let part2b = read(&svc, "projects/goat2/part-2.md").await.unwrap();
    let all_current = format!("{}{}", current_section(&main2), current_section(&part2b));
    assert!(
        !all_current.contains(&relay_claim(moved, 9000)),
        "old claim still current"
    );
    assert_eq!(all_current.matches(&relay_claim(moved, 7777)).count(), 1);
    let history = main2.split_once("## History").expect(&main2).1;
    assert!(history.contains(&relay_claim(moved, 9000)), "{main2}");

    // Project-scoped search reaches the part page.
    let hits = svc
        .search_hybrid(goat2_memory::search::HybridSearchV2Request {
            query: format!("relay{} port", letters(40)),
            scope: Some(goat2_contracts::MemoryScope::Project),
            project_key: Some("goat2".to_owned()),
            limit: Some(5),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        hits.hits
            .iter()
            .any(|h| h.path == "projects/goat2/part-2.md")
    );
}

#[tokio::test]
async fn history_beyond_ten_entries_moves_to_the_history_page() {
    let (_dir, svc, _) = open_test_service(true);
    let mut page = String::from(
        "---\nkind: concept\ntitle: workflow\n---\n\n## Current\n<!-- fact:relayzz-port observed:2026-11-01 src:user -->\n- relayzz port: 1\n\n## History\n",
    );
    for i in 0..12 {
        page.push_str(&format!(
            "<!-- fact:old{i} observed:2026-10-01 superseded:2026-10-0{} src:user -->\n- [2026-10-01] old workflow rule number {i}\n",
            1 + i % 9
        ));
    }
    write_doc(&svc, "concepts/workflow.md", &page).await;
    seed_user_claim(
        &svc,
        "2026-12-05",
        "10:00 UTC · thread:t1",
        "01JE9A00000000000000000003",
        "relayzz port: 2",
    );
    dream(&svc).await;

    let main = read(&svc, "concepts/workflow.md").await.unwrap();
    let hist = read(&svc, "concepts/workflow/history.md")
        .await
        .expect("history page");
    let main_history = main.split_once("## History").unwrap().1;
    let entries = main_history.lines().filter(|l| l.starts_with("- ")).count();
    assert_eq!(entries, MAIN_HISTORY_ENTRIES, "{main}");
    assert!(
        main_history.contains("relayzz port: 1"),
        "newest entry stays on main"
    );
    for i in 0..12 {
        let line = format!("old workflow rule number {i}\n");
        assert_eq!(
            main.matches(&line).count() + hist.matches(&line).count(),
            1,
            "entry {i}"
        );
    }
    assert!(hist.contains("old workflow rule number 0"));
    assert!(hist.contains("parent: concepts/workflow.md"));
}

#[tokio::test]
async fn unclassified_facts_go_to_the_inbox_and_legacy_general_facts_stay_put() {
    let (_dir, svc, _) = open_test_service(true);
    write_doc(
        &svc,
        "concepts/general.md",
        "---\nkind: concept\ntitle: general\n---\n\n## Current\n<!-- fact:lunch-place observed:2026-11-01 src:user -->\n- lunch place: the noodle bar\n",
    )
    .await;
    episodic(
        &svc,
        "2026-12-05",
        &format!(
            "## 10:00 UTC · thread:t1\n{}{}{}",
            user_entry(
                "01JE9A00000000000000000004",
                "2026-12-05",
                "Correction: lunch place: the taco stand"
            ),
            user_entry(
                "01JE9A00000000000000000005",
                "2026-12-05",
                "The coffee machine is on floor three."
            ),
            user_entry(
                "01JE9A00000000000000000006",
                "2026-12-05",
                "Squash-merge each PR once fast CI is green."
            ),
        ),
    );
    dream(&svc).await;

    let general = read(&svc, "concepts/general.md").await.unwrap();
    let (current, history) = general.split_once("## History").expect(&general);
    assert!(current.contains("the taco stand"), "{general}");
    assert!(history.contains("the noodle bar"), "{general}");
    assert!(!general.contains("coffee machine") && !general.contains("Squash-merge"));
    assert!(
        read(&svc, "concepts/inbox.md")
            .await
            .unwrap()
            .contains("coffee machine")
    );
    assert!(
        read(&svc, "concepts/workflow.md")
            .await
            .unwrap()
            .contains("Squash-merge")
    );
}

#[tokio::test]
async fn a_hand_edited_part_still_consolidates_and_a_foreign_section_is_left_alone() {
    let (_dir, svc, _) = open_test_service(true);
    write_doc(&svc, "projects/goat2.md", &page_with_claims(40)).await;
    seed_user_claim(
        &svc,
        "2026-12-05",
        "10:00 UTC · project:goat2",
        "01JE9A00000000000000000007",
        &relay_claim(40, 9100),
    );
    dream(&svc).await;
    let part = read(&svc, "projects/goat2/part-2.md").await.unwrap();
    write_doc(
        &svc,
        "projects/goat2/part-2.md",
        &format!("{part}- hand note: keep the relay map printed\n"),
    )
    .await;
    seed_user_claim(
        &svc,
        "2026-12-06",
        "10:00 UTC · project:goat2",
        "01JE9A00000000000000000008",
        "hand note: keep the relay map in the wiki",
    );
    dream(&svc).await;
    let main = read(&svc, "projects/goat2.md").await.unwrap();
    let part = read(&svc, "projects/goat2/part-2.md").await.unwrap();
    assert!(format!("{main}{part}").contains("keep the relay map in the wiki"));
    assert!(
        main.split_once("## History")
            .expect(&main)
            .1
            .contains("keep the relay map printed")
    );

    // A foreign section on a part makes the family single-page again: the part is untouched.
    let foreign = format!("{part}\n## Notes\n- owner scratch\n");
    write_doc(&svc, "projects/goat2/part-2.md", &foreign).await;
    seed_user_claim(
        &svc,
        "2026-12-07",
        "10:00 UTC · project:goat2",
        "01JE9A00000000000000000009",
        &relay_claim(41, 9200),
    );
    dream(&svc).await;
    assert_eq!(
        read(&svc, "projects/goat2/part-2.md").await.unwrap(),
        foreign
    );
    assert!(
        read(&svc, "projects/goat2.md")
            .await
            .unwrap()
            .contains(&relay_claim(41, 9200))
    );
}

#[test]
fn an_interrupted_family_commit_heals_without_loss() {
    let main = page_with_claims(40);
    let fam = PageFamily::from_files(
        "projects/goat2.md",
        vec![file("projects/goat2.md", None, &main)],
    );
    let consolidated = format!(
        "{main}<!-- fact:relay{}-port observed:2026-12-05 src:user -->\n- {}\n",
        letters(40),
        relay_claim(40, 9100)
    );
    let outputs = fam.split(&consolidated, "2026-12-05").unwrap();
    let part = outputs
        .iter()
        .find(|o| o.path == "projects/goat2/part-2.md")
        .unwrap();
    assert!(
        outputs[0].path.ends_with("part-2.md"),
        "parts are written before main on a first split"
    );

    let crashed = PageFamily::from_files(
        "projects/goat2.md",
        vec![
            file("projects/goat2.md", None, &main),
            file(
                "projects/goat2/part-2.md",
                Some(FamilyMember::Part(2)),
                &part.new_content,
            ),
        ],
    );
    let merged = crashed.merged_base();
    for i in 0..40 {
        assert_eq!(
            merged.matches(&relay_claim(i, 9000)).count(),
            1,
            "claim {i}"
        );
    }
    assert_eq!(merged.matches(&relay_claim(40, 9100)).count(), 1);
    assert!(!merged.contains("Continued"));
    let healed = crashed.split(&merged, "2026-12-06").unwrap();
    let mut union = String::new();
    for o in &healed {
        union.push_str(&o.new_content);
    }
    for f in &crashed.files {
        if !healed.iter().any(|o| o.path == f.path) {
            union.push_str(&f.content);
        }
    }
    for i in 0..40 {
        assert_eq!(union.matches(&relay_claim(i, 9000)).count(), 1, "claim {i}");
    }
    // Re-splitting a healed family is a fixed point.
    let files = crashed
        .files
        .iter()
        .map(|f| {
            let content = healed
                .iter()
                .find(|o| o.path == f.path)
                .map_or(f.content.clone(), |o| o.new_content.clone());
            file(&f.path, f.member, &content)
        })
        .collect();
    let settled = PageFamily::from_files("projects/goat2.md", files);
    assert!(
        settled
            .split(&settled.merged_base(), "2026-12-07")
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn reverting_one_member_of_a_split_reverts_the_whole_family() {
    let (_dir, svc, _) = open_test_service(true);
    write_doc(&svc, "projects/goat2.md", &page_with_claims(40)).await;
    seed_user_claim(
        &svc,
        "2026-12-05",
        "10:00 UTC · project:goat2",
        "01JE9A0000000000000000000A",
        &relay_claim(40, 9100),
    );
    dream(&svc).await;
    assert!(read(&svc, "projects/goat2/part-2.md").await.is_some());
    let run = svc
        .list_history_runs(Some(5), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.files.iter().any(|f| f.path == "projects/goat2/part-2.md"))
        .expect("dream run with the split");
    svc.revert_run(
        run.run_id.clone(),
        Some("projects/goat2/part-2.md".to_owned()),
    )
    .await
    .unwrap();
    let main = read(&svc, "projects/goat2.md").await.unwrap_or_default();
    let part = read(&svc, "projects/goat2/part-2.md")
        .await
        .unwrap_or_default();
    for i in 0..40 {
        let claim = relay_claim(i, 9000);
        assert!(
            main.contains(&claim) || part.contains(&claim),
            "claim {i} lost by revert"
        );
    }
    assert!(!main.contains("Continued in:"), "{main}");
}

#[tokio::test]
async fn a_family_write_checks_every_member_before_writing_any() {
    let (_dir, svc, _) = open_test_service(true);
    write_doc(&svc, "projects/goat2.md", "## Current\n- a\n- b\n").await;
    let main_base = read(&svc, "projects/goat2.md").await.unwrap();
    write_doc(
        &svc,
        "projects/goat2.md",
        "## Current\n- a\n- b\n- edited\n",
    )
    .await;
    let writes = vec![
        family_write("projects/goat2/part-2.md", "", "## Current\n- b\n"),
        family_write("projects/goat2.md", &main_base, "## Current\n- a\n"),
    ];
    let res = svc
        .write_family_v2(writes, dream_commit_write_options())
        .await;
    assert!(matches!(res, Err(MemoryError::Conflict { .. })), "{res:?}");
    assert!(
        read(&svc, "projects/goat2/part-2.md").await.is_none(),
        "receiver written"
    );
    assert!(
        read(&svc, "projects/goat2.md")
            .await
            .unwrap()
            .contains("edited")
    );
}

#[tokio::test]
async fn a_skipped_page_keeps_its_expired_episodic_shard() {
    let (_dir, svc, _) = open_test_service(true);
    let mut big = String::from("---\nkind: project\ntitle: big\n---\n\nNotes.\n");
    while big.len() < 65_430 {
        big.push_str("Prose line that keeps the page near its byte cap for this test.\n");
    }
    big.push_str("\n## Current\n- seed\n");
    write_doc(&svc, "projects/big.md", &big).await;
    write_doc(
        &svc,
        "projects/big/part-2.md",
        "## Current\n- x\n\n## Notes\n- foreign\n",
    )
    .await;
    let bullet = "relayqq port: 4242 is reserved for the big project relay";
    seed_user_claim(
        &svc,
        "2026-01-02",
        "10:00 UTC · project:big",
        "01JE9A0000000000000000000B",
        bullet,
    );
    let mut opts = det_opts(false);
    opts.episodic_retention = MemoryEpisodicRetention::Days30;
    let res = svc.run_transactional_dream_now(opts).await.unwrap();
    assert!(
        res.report
            .conflicts
            .iter()
            .any(|c| c.path == "projects/big.md")
    );
    let shard =
        fs::read_to_string(svc.memory_root().join("episodic/2026-01-02/home-mac.md")).unwrap();
    assert!(shard.contains(bullet), "unconsumed entry pruned: {shard}");
}

#[test]
fn merging_drops_only_exact_crash_copies() {
    let main = "---\ntitle: p\n---\n\n## Current\n<!-- fact:a observed:2026-01-01 src:user -->\n- Same words.\n";
    let part = "---\ntitle: p (part 2)\nparent: projects/p.md\n---\n\nContinued from: [p](../p.md)\n\n## Current\n<!-- fact:b observed:2026-02-02 src:assistant -->\n- Same words.\n<!-- fact:a observed:2026-01-01 src:user -->\n- Same words.\n";
    let fam = PageFamily::from_files(
        "projects/p.md",
        vec![
            file("projects/p.md", None, main),
            file("projects/p/part-2.md", Some(FamilyMember::Part(2)), part),
        ],
    );
    let merged = fam.merged_base();
    assert_eq!(
        merged
            .matches("fact:b observed:2026-02-02 src:assistant")
            .count(),
        1
    );
    assert_eq!(
        merged
            .matches("fact:a observed:2026-01-01 src:user")
            .count(),
        1
    );
    assert_eq!(merged.matches("- Same words.").count(), 2, "{merged}");
}

#[test]
fn an_external_edit_to_a_written_receiver_stops_the_family() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = goat2_memory::MemoryStore::open(dir.path(), "home-mac").unwrap();
    store
        .write_file(EditRequest {
            path: "projects/goat2.md".to_owned(),
            content: "## Current\n- a\n- b\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "test".to_owned(),
            source: None,
        })
        .unwrap();
    let main_base = store.read_file("projects/goat2.md", false).unwrap().content;
    let root = dir.path().to_path_buf();
    let writes = vec![
        family_write("projects/goat2/part-2.md", "", "## Current\n- b\n"),
        family_write("projects/goat2.md", &main_base, "## Current\n- a\n"),
    ];
    let results = crate::memory::service::apply_family_writes(
        &mut store,
        writes,
        &dream_commit_write_options(),
        |path, _| {
            if path == "projects/goat2/part-2.md" {
                fs::write(root.join(path), "## Current\n- edited away\n").unwrap();
            }
        },
    )
    .unwrap();
    assert!(matches!(results[0], Ok(FamilyWriteOutcome::Written(_))));
    assert!(
        matches!(results[1], Err(MemoryError::Conflict { .. })),
        "{results:?}"
    );
    let main = store.read_file("projects/goat2.md", false).unwrap().content;
    assert!(
        main.contains("- b"),
        "main shrank after its receiver changed: {main}"
    );
}

#[tokio::test]
async fn project_rollover_names_new_members_before_commit() {
    let (_dir, svc, _) = open_test_service(true);
    let id = "38ad751d-d84f-a82d-eabc-111111111111";
    svc.set_label_resolver(std::sync::Arc::new(crate::memory::labels::tests::Fixed));
    let main = format!("projects/{id}.md");
    let family = PageFamily::load(&svc, &main).await.unwrap();
    let raw = page_with_claims(40).replace("title: goat2", &format!("title: {id}"));
    let outputs = family.split(&raw, "2026-12-05").unwrap();
    assert!(outputs.len() >= 2);
    for out in outputs {
        let fields = goat2_memory::io::parse_frontmatter(&out.new_content).fields;
        assert_eq!(fields["projectname"], "goat2");
        if out.path == main {
            assert_eq!(fields["title"], "goat2");
        } else {
            assert!(fields["title"].starts_with("goat2 · Part "));
            assert_eq!(fields["parent"], main);
            assert!(out.new_content.contains("Continued from: [goat2]"));
        }
    }
}

#[tokio::test]
async fn single_legacy_project_accepts_new_claim_and_renamed_metadata() {
    let (dir, svc, _) = open_test_service(true);
    let id = "38ad751d-d84f-a82d-eabc-111111111111";
    let path = format!("projects/{id}.md");
    let initial = format!(
        "---\nkind: project\ntitle: {id}\ncustom: keep\n---\n\n## Current\n- Preserve this note.\n"
    );
    write_doc(&svc, &path, &initial).await;
    svc.set_label_resolver(std::sync::Arc::new(crate::memory::labels::tests::Fixed));
    seed_user_claim(
        &svc,
        "2026-12-05",
        &format!("10:00 UTC · thread:t1 · project:{id}"),
        "01JE9A00000000000000000001",
        &relay_claim(40, 9100),
    );
    dream(&svc).await;
    drop(svc);
    let reopened = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
    let content = read(&reopened, &path).await.unwrap();
    assert!(content.contains(&relay_claim(40, 9100)), "{content}");
    assert!(content.contains("Preserve this note."));
    let fields = goat2_memory::io::parse_frontmatter(&content).fields;
    assert_eq!(fields["custom"], "keep");
    assert_eq!(fields["projectname"], "goat2");
    assert_eq!(fields["title"], "goat2");
}
