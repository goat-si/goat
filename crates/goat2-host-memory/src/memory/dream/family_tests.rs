//! Page family behaviour end to end through the dream engine: 6,000-character part-page
//! rollover, history-page rollover, routing away from `concepts/general.md`, and healing after an
//! interrupted family commit.

use std::fs;

use goat2_contracts::{MemoryDreamStatus, MemoryEpisodicRetention};
use goat2_memory::parts::FamilyMember;

use super::page_family::{FamilyFile, MAIN_HISTORY_ENTRIES, PAGE_CURRENT_BUDGET_CHARS, PageFamily};
use super::*;

fn letters(i: usize) -> String {
    let a = (b'a' + (i / 26) as u8) as char;
    let b = (b'a' + (i % 26) as u8) as char;
    format!("{a}{b}")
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
    let start = page.find("## Current").expect(page);
    let rest = &page[start..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |e| e + 3);
    rest[..end].to_owned()
}

async fn open() -> (tempfile::TempDir, std::sync::Arc<MemoryService>) {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
    (dir, svc)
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

async fn dream(svc: &MemoryService) {
    let res = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            dry_run: false,
            force: true,
            require_l1_approval: false,
            episodic_retention: MemoryEpisodicRetention::Never,
            model_policy: Some(DreamModelPolicy::DeterministicOnly),
            ..TransactionalDreamOptions::default()
        })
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

async fn write(svc: &MemoryService, path: &str, content: &str) {
    svc.write_file(EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "test".to_owned(),
        source: None,
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn oversized_page_rolls_into_part_pages_and_corrections_reach_them() {
    let (_dir, svc) = open().await;
    write(&svc, "projects/goat2.md", &page_with_claims(40)).await;
    episodic(
        &svc,
        "2026-12-05",
        &format!(
            "## 10:00 UTC · thread:t1 · project:goat2\n{}",
            user_entry(
                "01JE9A00000000000000000001",
                "2026-12-05",
                &relay_claim(40, 9100)
            )
        ),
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
        let n = main.matches(&claim).count() + part2.matches(&claim).count();
        assert_eq!(n, 1, "claim {i} found {n} times");
    }
    // The newest claim fills the part, not the main page.
    assert!(part2.contains(&relay_claim(40, 9100)));

    // A correction of a claim living on part 2 supersedes it there and records history on main.
    let moved = (0..40)
        .find(|i| part2.contains(&relay_claim(*i, 9000)))
        .unwrap();
    episodic(
        &svc,
        "2026-12-06",
        &format!(
            "## 11:00 UTC · thread:t1 · project:goat2\n{}",
            user_entry(
                "01JE9A00000000000000000002",
                "2026-12-06",
                &relay_claim(moved, 7777)
            )
        ),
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
            .any(|h| h.path == "projects/goat2/part-2.md"),
        "{:?}",
        hits.hits.iter().map(|h| &h.path).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn history_beyond_ten_entries_moves_to_the_history_page() {
    let (_dir, svc) = open().await;
    let mut page = String::from(
        "---\nkind: concept\ntitle: workflow\n---\n\n## Current\n<!-- fact:relayzz-port observed:2026-11-01 src:user -->\n- relayzz port: 1\n\n## History\n",
    );
    for i in 0..12 {
        page.push_str(&format!(
            "<!-- fact:old{i} observed:2026-10-01 superseded:2026-10-0{} src:user -->\n- [2026-10-01] old workflow rule number {i}\n",
            1 + i % 9
        ));
    }
    write(&svc, "concepts/workflow.md", &page).await;
    episodic(
        &svc,
        "2026-12-05",
        &format!(
            "## 10:00 UTC · thread:t1\n{}",
            user_entry(
                "01JE9A00000000000000000003",
                "2026-12-05",
                "relayzz port: 2"
            )
        ),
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
    let (_dir, svc) = open().await;
    write(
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
    assert!(!general.contains("coffee machine"));
    assert!(!general.contains("Squash-merge"));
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
    let (_dir, svc) = open().await;
    write(&svc, "projects/goat2.md", &page_with_claims(40)).await;
    episodic(
        &svc,
        "2026-12-05",
        &format!(
            "## 10:00 UTC · project:goat2\n{}",
            user_entry(
                "01JE9A00000000000000000007",
                "2026-12-05",
                &relay_claim(40, 9100)
            )
        ),
    );
    dream(&svc).await;
    let part = read(&svc, "projects/goat2/part-2.md").await.unwrap();
    // The owner adds a bullet by hand to the part page.
    write(
        &svc,
        "projects/goat2/part-2.md",
        &format!("{part}- hand note: keep the relay map printed\n"),
    )
    .await;
    episodic(
        &svc,
        "2026-12-06",
        &format!(
            "## 10:00 UTC · project:goat2\n{}",
            user_entry(
                "01JE9A00000000000000000008",
                "2026-12-06",
                "hand note: keep the relay map in the wiki"
            )
        ),
    );
    dream(&svc).await;
    let main = read(&svc, "projects/goat2.md").await.unwrap();
    let part = read(&svc, "projects/goat2/part-2.md").await.unwrap();
    let both = format!("{main}{part}");
    assert!(both.contains("keep the relay map in the wiki"));
    let history = main.split_once("## History").expect(&main).1;
    assert!(history.contains("keep the relay map printed"), "{main}");

    // A foreign section on a part makes the family single-page again: the part is untouched.
    let foreign = format!("{part}\n## Notes\n- owner scratch\n");
    write(&svc, "projects/goat2/part-2.md", &foreign).await;
    episodic(
        &svc,
        "2026-12-07",
        &format!(
            "## 10:00 UTC · project:goat2\n{}",
            user_entry(
                "01JE9A00000000000000000009",
                "2026-12-07",
                &relay_claim(41, 9200)
            )
        ),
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

fn file(path: &str, member: Option<FamilyMember>, content: &str) -> FamilyFile {
    FamilyFile {
        path: path.to_owned(),
        member,
        content: content.to_owned(),
        revision: Some("r".to_owned()),
    }
}

#[test]
fn an_interrupted_family_commit_heals_without_loss() {
    // First split wrote part 2 but crashed before the main page shrank: every moved claim is on
    // both pages. The merged page holds each claim once and a re-split drops nothing.
    let main = page_with_claims(40);
    let fam = PageFamily::from_files(
        "projects/goat2.md",
        vec![file("projects/goat2.md", None, &main)],
    );
    let consolidated = main.clone()
        + &format!(
            "<!-- fact:relay{}-port observed:2026-12-05 src:user -->\n- {}\n",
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
    let mut files = vec![];
    for f in &crashed.files {
        let content = healed
            .iter()
            .find(|o| o.path == f.path)
            .map_or(f.content.clone(), |o| o.new_content.clone());
        files.push(file(&f.path, f.member, &content));
    }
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
    let (_dir, svc) = open().await;
    let original = page_with_claims(40);
    write(&svc, "projects/goat2.md", &original).await;
    episodic(
        &svc,
        "2026-12-05",
        &format!(
            "## 10:00 UTC · project:goat2\n{}",
            user_entry(
                "01JE9A0000000000000000000A",
                "2026-12-05",
                &relay_claim(40, 9100)
            )
        ),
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
    // Reverting only the part page must not leave the shrunken main page behind.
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
    let (_dir, svc) = open().await;
    write(&svc, "projects/goat2.md", "## Current\n- a\n- b\n").await;
    let main_base = read(&svc, "projects/goat2.md").await.unwrap();
    // Someone edits the main page after the plan was made but before the family commits.
    write(
        &svc,
        "projects/goat2.md",
        "## Current\n- a\n- b\n- edited\n",
    )
    .await;
    let w = |path: &str, base: &str, new: &str| FamilyWrite {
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
    };
    let res = svc
        .write_family_v2(
            vec![
                w("projects/goat2/part-2.md", "", "## Current\n- b\n"),
                w("projects/goat2.md", &main_base, "## Current\n- a\n"),
            ],
            dream_commit_write_options(),
        )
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
    let (_dir, svc) = open().await;
    // A page that cannot take one more claim (64 KiB cap) and whose family is single-page (a
    // foreign section on its part), so the commit fails and the entry stays unconsumed.
    let mut big = String::from("---\nkind: project\ntitle: big\n---\n\nNotes.\n");
    while big.len() < 65_430 {
        big.push_str("Prose line that keeps the page near its byte cap for this test.\n");
    }
    big.push_str("\n## Current\n- seed\n");
    write(&svc, "projects/big.md", &big).await;
    write(
        &svc,
        "projects/big/part-2.md",
        "## Current\n- x\n\n## Notes\n- foreign\n",
    )
    .await;
    let bullet = "relayqq port: 4242 is reserved for the big project relay";
    episodic(
        &svc,
        "2026-01-02",
        &format!(
            "## 10:00 UTC · project:big\n{}",
            user_entry("01JE9A0000000000000000000B", "2026-01-02", bullet)
        ),
    );
    let res = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            dry_run: false,
            force: true,
            require_l1_approval: false,
            episodic_retention: MemoryEpisodicRetention::Days30,
            model_policy: Some(DreamModelPolicy::DeterministicOnly),
            ..TransactionalDreamOptions::default()
        })
        .await
        .unwrap();
    assert!(
        res.report
            .conflicts
            .iter()
            .any(|c| c.path == "projects/big.md"),
        "{:?}",
        res.report.conflicts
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
        1,
        "{merged}"
    );
    assert_eq!(
        merged
            .matches("fact:a observed:2026-01-01 src:user")
            .count(),
        1,
        "{merged}"
    );
    assert_eq!(merged.matches("- Same words.").count(), 2, "{merged}");
}

#[test]
fn an_external_edit_to_a_written_receiver_stops_the_family() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = goat2_memory::MemoryStore::open(dir.path(), "home-mac").unwrap();
    let main_base = "## Current\n- a\n- b\n";
    store
        .write_file(EditRequest {
            path: "projects/goat2.md".to_owned(),
            content: main_base.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "test".to_owned(),
            source: None,
        })
        .unwrap();
    let main_base = store.read_file("projects/goat2.md", false).unwrap().content;
    let w = |path: &str, base: &str, new: &str| FamilyWrite {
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
    };
    let root = dir.path().to_path_buf();
    // An editor rewrites the receiver on disk (outside the store lock) right after it was written
    // and before the main page would drop the moved claim.
    let results = crate::memory::service::apply_family_writes(
        &mut store,
        vec![
            w("projects/goat2/part-2.md", "", "## Current\n- b\n"),
            w("projects/goat2.md", &main_base, "## Current\n- a\n"),
        ],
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
    let (_dir, svc) = open().await;
    let id = "38ad751d-d84f-a82d-eabc-111111111111";
    svc.set_label_resolver(std::sync::Arc::new(crate::memory::labels::tests::Fixed));
    let main = format!("projects/{id}.md");
    let family = PageFamily::load(&svc, &main).await.unwrap();
    let outputs = family
        .split(
            &page_with_claims(40).replace("title: goat2", &format!("title: {id}")),
            "2026-12-05",
        )
        .unwrap();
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
    let (dir, svc) = open().await;
    let id = "38ad751d-d84f-a82d-eabc-111111111111";
    let path = format!("projects/{id}.md");
    write(&svc, &path, &format!("---\nkind: project\ntitle: {id}\ncustom: keep\n---\n\n## Current\n- Preserve this note.\n")).await;
    svc.set_label_resolver(std::sync::Arc::new(crate::memory::labels::tests::Fixed));
    episodic(
        &svc,
        "2026-12-05",
        &format!(
            "## 10:00 UTC · thread:t1 · project:{id}\n{}",
            user_entry(
                "01JE9A00000000000000000001",
                "2026-12-05",
                &relay_claim(40, 9100)
            )
        ),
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
