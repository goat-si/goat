//! Memory v3 personal-assistant layout (docs/design/memory-v3-personal-assistant.md):
//! entities/ work/ playbooks/ tasks/ folders, the taxonomy classifier, remember routing,
//! dedup, task archiving, and backward compatibility of every v2 path.

use std::fs;

use goat2_contracts::{MemoryCategory, MemoryFileKind, MemoryScope, MemoryTaskStatus};
use goat2_memory::paths::{SCOPED_PAGE_DIRS, classify_path};
use goat2_memory::taxonomy::{self, TaxonomyCategory, TaxonomyIndex};
use goat2_memory::{
    EditRequest, ForgetRequest, MemoryError, MemoryStore, RememberRequest, RememberTaxonomy,
};
use tempfile::TempDir;

fn edit(path: &str, content: &str) -> EditRequest {
    EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "tester".to_owned(),
        source: None,
    }
}

fn remember(text: &str, taxonomy: Option<RememberTaxonomy>) -> RememberRequest {
    RememberRequest {
        scope: MemoryScope::User,
        text: text.to_owned(),
        memory_id: None,
        project_key: None,
        thread_id: None,
        source_id: Some("thread:t-1".to_owned()),
        actor: "thread:t-1".to_owned(),
        provenance: None,
        taxonomy,
    }
}

fn auto() -> Option<RememberTaxonomy> {
    Some(RememberTaxonomy::default())
}

fn explicit(category: MemoryCategory, subject: Option<&str>) -> Option<RememberTaxonomy> {
    Some(RememberTaxonomy {
        category,
        subject: subject.map(str::to_owned),
        ..RememberTaxonomy::default()
    })
}

fn route(text: &str, index: &TaxonomyIndex) -> Option<(TaxonomyCategory, String)> {
    taxonomy::classify(text, index).map(|r| (r.category, r.path))
}

#[test]
fn new_folders_classify_and_v2_paths_are_unchanged() {
    for (path, kind) in [
        ("entities/dana-kim.md", MemoryFileKind::Entity),
        ("work/kitchen-renovation.md", MemoryFileKind::Work),
        ("playbooks/renew-passport.md", MemoryFileKind::Playbook),
        ("tasks/open.md", MemoryFileKind::Task),
        ("entities/dana-kim/part-2.md", MemoryFileKind::Entity),
        ("tasks/open/history.md", MemoryFileKind::Task),
        ("bots/ops-bot/entities/dana-kim.md", MemoryFileKind::Entity),
        ("bots/ops-bot/tasks/open.md", MemoryFileKind::Task),
        ("bots/ops-bot/work/thesis.md", MemoryFileKind::Work),
        ("bots/ops-bot/playbooks/deploy.md", MemoryFileKind::Playbook),
    ] {
        let info = classify_path(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(info.kind, kind, "{path}");
        assert!(info.synced, "{path} syncs");
        assert!(info.writable_by_edit, "{path} is editable");
    }
    // Bot-private taxonomy pages are single pages (no family members) and stay one level deep.
    for bad in [
        "bots/ops-bot/entities/dana-kim/part-2.md",
        "bots/ops-bot/entities/sub/dana.md",
        "entities/sub/dir/dana.md",
        "external/src-1/notes.md",
        "tasks/../MEMORY.md",
    ] {
        assert!(classify_path(bad).is_err(), "{bad} must be refused");
    }
    for (path, kind) in [
        ("USER.md", MemoryFileKind::L1),
        ("MEMORY.md", MemoryFileKind::L1),
        ("TAXONOMY.md", MemoryFileKind::L1),
        ("projects/repo-key.md", MemoryFileKind::Project),
        ("people/jun.md", MemoryFileKind::People),
        ("companies/acme.md", MemoryFileKind::Company),
        ("concepts/general.md", MemoryFileKind::Concept),
        ("sites/example.com.md", MemoryFileKind::Site),
        ("bots/ops-bot/MEMORY.md", MemoryFileKind::Bot),
        ("bots/ops-bot/routines/daily.md", MemoryFileKind::Routine),
        ("concepts/general/part-2.md", MemoryFileKind::Concept),
    ] {
        assert_eq!(classify_path(path).unwrap().kind, kind, "{path}");
    }
    for dir in [
        "entities",
        "work",
        "playbooks",
        "tasks",
        "projects",
        "concepts",
        "people",
    ] {
        assert!(SCOPED_PAGE_DIRS.contains(&dir), "{dir}");
    }
}

#[test]
fn list_files_includes_new_folders_with_entity_kind() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    store
        .write_file(edit(
            "entities/dana-kim.md",
            "---\nkind: person\nname: Dana Kim\n---\n# Dana Kim\n\n## Current\n- Thesis advisor.\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "tasks/open.md",
            "# Tasks\n\n## Current\n- [ ] Call the landlord\n",
        ))
        .unwrap();
    store
        .write_file(edit(
            "bots/ops-bot/playbooks/deploy.md",
            "# Deploy\n\n## Current\n- Step one.\n",
        ))
        .unwrap();
    store
        .write_file(edit("concepts/general.md", "# General\n- Legacy fact.\n"))
        .unwrap();
    let listed = store.list_files(None, false).unwrap();
    let find = |p: &str| {
        listed
            .iter()
            .find(|e| e.path == p)
            .unwrap_or_else(|| panic!("{p} listed"))
    };
    assert_eq!(find("entities/dana-kim.md").kind, MemoryFileKind::Entity);
    assert_eq!(
        find("entities/dana-kim.md").entity_kind.as_deref(),
        Some("person")
    );
    assert_eq!(find("tasks/open.md").kind, MemoryFileKind::Task);
    assert_eq!(find("tasks/open.md").entity_kind, None);
    assert_eq!(
        find("bots/ops-bot/playbooks/deploy.md").kind,
        MemoryFileKind::Playbook
    );
    assert_eq!(find("concepts/general.md").kind, MemoryFileKind::Concept);
}

#[test]
fn classifier_routes_tasks_entities_playbooks_and_work() {
    let index = TaxonomyIndex::default();
    let task = taxonomy::classify("Need to submit the grant report by 2026-12-20", &index).unwrap();
    assert_eq!(task.category, TaxonomyCategory::Task);
    assert_eq!(task.path, "tasks/open.md");
    assert_eq!(task.due.as_deref(), Some("2026-12-20"));
    assert_eq!(
        route("TODO: call the landlord about the lease", &index),
        Some((TaxonomyCategory::Task, "tasks/open.md".to_owned()))
    );
    assert_eq!(
        route("졸업 논문 마감은 2026-12-30까지", &index).map(|r| r.0),
        Some(TaxonomyCategory::Task)
    );

    let person = taxonomy::classify("Dana Kim is my thesis advisor.", &index).unwrap();
    assert_eq!(person.category, TaxonomyCategory::Entity);
    assert_eq!(person.path, "entities/dana-kim.md");
    assert_eq!(person.entity_kind.as_deref(), Some("person"));
    let school = taxonomy::classify("Hanbit University is where I study design.", &index).unwrap();
    assert_eq!(school.path, "entities/hanbit-university.md");
    assert_eq!(school.entity_kind.as_deref(), Some("school"));
    let ko = taxonomy::classify("김민수 교수님은 월요일 오후에 면담 가능", &index).unwrap();
    assert_eq!(ko.path, "entities/김민수.md");
    assert_eq!(ko.entity_kind.as_deref(), Some("person"));

    assert_eq!(
        route(
            "How to renew the passport: book online and bring two photos.",
            &index
        ),
        Some((
            TaxonomyCategory::Playbook,
            "playbooks/renew-the-passport.md".to_owned()
        ))
    );
    assert_eq!(
        route("여권 갱신 방법: 온라인 예약 후 사진 두 장", &index),
        Some((
            TaxonomyCategory::Playbook,
            "playbooks/여권-갱신.md".to_owned()
        ))
    );
    assert_eq!(
        route("The Kitchen Renovation project starts in March.", &index),
        Some((
            TaxonomyCategory::Work,
            "work/kitchen-renovation.md".to_owned()
        ))
    );
}

#[test]
fn classifier_leaves_rules_and_coding_facts_alone() {
    let index = TaxonomyIndex::default();
    for text in [
        "Prefer concise status summaries with exact command proofs.",
        "Must run cargo fmt before pushing.",
        "Never force-push a PR branch; merge goat2 once.",
        "Lunch is at noon on Fridays.",
        "I prefer dark mode.",
        "The build uses kache for caching.",
        "Always answer in Korean.",
    ] {
        assert_eq!(route(text, &index), None, "{text}");
    }
}

#[test]
fn classifier_uses_known_pages_and_taxonomy_hints() {
    let pages = [
        (
            "entities/dana-kim.md",
            "---\nkind: person\nname: Dana Kim\naliases: Dana, Professor Kim\n---\n# Dana Kim\n",
        ),
        ("work/kitchen-renovation.md", "# Kitchen Renovation\n"),
    ];
    let hints = "# Filing guide\n\n## Routing hints\n- work/kitchen-renovation: contractor, cabinets\n- tasks/thesis: thesis\n";
    let index = TaxonomyIndex::from_pages(pages.iter().map(|(p, c)| (*p, *c)), Some(hints));
    assert_eq!(
        route("Professor Kim moved office hours to Wednesday.", &index),
        Some((TaxonomyCategory::Entity, "entities/dana-kim.md".to_owned()))
    );
    assert_eq!(
        route("The contractor quoted 12k for the cabinets.", &index),
        Some((
            TaxonomyCategory::Work,
            "work/kitchen-renovation.md".to_owned()
        ))
    );
    // A dated commitment is a task even when it names a known person.
    assert_eq!(
        route("Need to email Dana the draft by 2026-12-15", &index),
        Some((TaxonomyCategory::Task, "tasks/open.md".to_owned()))
    );
    assert_eq!(
        route("Need to send the thesis draft by 2026-12-15", &index),
        Some((TaxonomyCategory::Task, "tasks/thesis.md".to_owned()))
    );
}

#[test]
fn remember_auto_routes_entity_and_seeds_taxonomy() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let res = store
        .remember(remember(
            "Dana Kim is my thesis advisor at Hanbit University.",
            auto(),
        ))
        .unwrap();
    assert_eq!(res.path, "entities/dana-kim.md");
    assert_eq!(res.category, Some(MemoryCategory::Entity));
    let page = store
        .read_file("entities/dana-kim.md", false)
        .unwrap()
        .content;
    assert!(page.contains("kind: person"), "{page}");
    assert!(page.contains("name: Dana Kim"), "{page}");
    assert!(page.contains("## Current"), "{page}");
    assert!(
        page.contains("- Dana Kim is my thesis advisor at Hanbit University."),
        "{page}"
    );
    let taxonomy_md = store.read_file("TAXONOMY.md", false).unwrap().content;
    assert!(taxonomy_md.contains("entities/"), "{taxonomy_md}");
    assert!(taxonomy_md.contains("## Routing hints"), "{taxonomy_md}");

    // An unclassified fact keeps the old target.
    let rule = store
        .remember(remember("Prefer concise status summaries.", auto()))
        .unwrap();
    assert_eq!(rule.path, "MEMORY.md");
    assert_eq!(rule.category, Some(MemoryCategory::Rules));
}

#[test]
fn remember_without_taxonomy_keeps_legacy_memory_md_target() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let res = store
        .remember(remember("Dana Kim is my thesis advisor.", None))
        .unwrap();
    assert_eq!(res.path, "MEMORY.md");
    assert_eq!(res.category, None);
    assert!(!dir.path().join("entities").exists());
    assert!(!dir.path().join("TAXONOMY.md").exists());
    let rules = store
        .remember(remember(
            "Dana Kim is my thesis advisor.",
            explicit(MemoryCategory::Rules, None),
        ))
        .unwrap();
    assert_eq!(rules.path, "MEMORY.md");
}

#[test]
fn remember_explicit_category_and_subject() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let res = store
        .remember(remember(
            "Support line answers within two business days.",
            Some(RememberTaxonomy {
                category: MemoryCategory::Entity,
                subject: Some("Acme Labs".to_owned()),
                entity_kind: Some("org".to_owned()),
                ..RememberTaxonomy::default()
            }),
        ))
        .unwrap();
    assert_eq!(res.path, "entities/acme-labs.md");
    let page = store
        .read_file("entities/acme-labs.md", false)
        .unwrap()
        .content;
    assert!(page.contains("kind: org"), "{page}");
    assert!(page.contains("name: Acme Labs"), "{page}");

    let err = store
        .remember(remember(
            "book it early",
            explicit(MemoryCategory::Playbook, None),
        ))
        .unwrap_err();
    assert!(
        matches!(&err, MemoryError::InvalidRequest(m) if m.contains("subject")),
        "{err:?}"
    );

    let wk = store
        .remember(remember(
            "Final review is in week 12.",
            explicit(MemoryCategory::Work, Some("Design Studio class")),
        ))
        .unwrap();
    assert_eq!(wk.path, "work/design-studio-class.md");
}

#[test]
fn remember_dedups_normalized_duplicates_in_place() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let first = store
        .remember(remember("Dana Kim is my thesis advisor.", auto()))
        .unwrap();
    let second = store
        .remember(remember("dana kim is my   thesis advisor", auto()))
        .unwrap();
    assert_eq!(first.memory_id, second.memory_id);
    assert!(second.replaced);
    let page = store
        .read_file("entities/dana-kim.md", false)
        .unwrap()
        .content;
    assert_eq!(page.matches("thesis advisor").count(), 1, "{page}");
}

#[test]
fn remember_task_then_done_archives_it() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let open = store
        .remember(remember(
            "Submit the grant report",
            Some(RememberTaxonomy {
                category: MemoryCategory::Task,
                due: Some("2026-12-20".to_owned()),
                ..RememberTaxonomy::default()
            }),
        ))
        .unwrap();
    assert_eq!(open.path, "tasks/open.md");
    let page = store.read_file("tasks/open.md", false).unwrap().content;
    assert!(
        page.contains("- [ ] Submit the grant report (due 2026-12-20)"),
        "{page}"
    );

    let done = store
        .remember(remember(
            "Submit the grant report",
            Some(RememberTaxonomy {
                category: MemoryCategory::Task,
                status: Some(MemoryTaskStatus::Done),
                ..RememberTaxonomy::default()
            }),
        ))
        .unwrap();
    assert_eq!(done.memory_id, open.memory_id);
    let page = store.read_file("tasks/open.md", false).unwrap().content;
    let history_at = page.find("## History").expect("history section");
    let done_at = page
        .find("- [x] Submit the grant report")
        .expect("done item");
    assert!(
        done_at > history_at,
        "resolved task moved to History:\n{page}"
    );
    assert_eq!(page.matches("Submit the grant report").count(), 1, "{page}");
}

#[test]
fn archive_moves_only_resolved_tasks() {
    let page = "# Tasks\n\n## Current\n<!-- mem:a -->\n- [ ] Open item (due 2026-01-01)\n<!-- mem:b -->\n- [x] Done item\n<!-- mem:c -->\n- [-] Cancelled item\n\n## History\n- [x] Older item\n";
    let (out, moved) = taxonomy::archive_resolved_tasks(page);
    assert_eq!(moved, 2);
    let current = &out[..out.find("## History").unwrap()];
    assert!(current.contains("Open item"));
    assert!(!current.contains("Done item"));
    assert!(!current.contains("Cancelled item"));
    assert!(out.contains("<!-- mem:b -->\n- [x] Done item"));
    assert!(out.contains("Older item"));
    let (again, moved_again) = taxonomy::archive_resolved_tasks(&out);
    assert_eq!(moved_again, 0);
    assert_eq!(again, out);
}

#[test]
fn taxonomy_routes_refuse_secrets_and_forgotten_facts() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let secret = [
        "Dana Kim's token is ",
        "ghp",
        "_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890",
    ]
    .concat();
    assert!(matches!(
        store.remember(remember(&secret, auto())),
        Err(MemoryError::SecretRefused { .. })
    ));
    assert!(!dir.path().join("entities/dana-kim.md").exists());

    let fact = "Dana Kim is my thesis advisor.";
    store.remember(remember(fact, auto())).unwrap();
    store
        .forget(ForgetRequest {
            sentence: Some(fact.to_owned()),
            actor: "tester".to_owned(),
            ..ForgetRequest::default()
        })
        .unwrap();
    let page = store
        .read_file("entities/dana-kim.md", false)
        .map(|d| d.content)
        .unwrap_or_default();
    assert!(
        !page.contains("thesis advisor"),
        "forget scrubbed entities/: {page}"
    );
    assert!(matches!(
        store.remember(remember(fact, auto())),
        Err(MemoryError::Forgotten { .. })
    ));
}

#[test]
fn forget_covers_bot_private_taxonomy_pages() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let sentence = "The deploy key rotates every Monday.";
    store
        .write_file(edit(
            "bots/ops-bot/playbooks/deploy.md",
            &format!("# Deploy\n\n## Current\n- {sentence}\n"),
        ))
        .unwrap();
    store
        .write_file(edit(
            "playbooks/deploy.md",
            &format!("# Deploy\n\n## Current\n- {sentence}\n"),
        ))
        .unwrap();
    let res = store
        .forget(ForgetRequest {
            sentence: Some(sentence.to_owned()),
            actor: "tester".to_owned(),
            ..ForgetRequest::default()
        })
        .unwrap();
    let touched: Vec<&String> = res
        .updated_files
        .iter()
        .chain(res.removed_files.iter())
        .collect();
    assert!(
        touched
            .iter()
            .any(|p| *p == "bots/ops-bot/playbooks/deploy.md"),
        "{res:?}"
    );
    assert!(
        touched.iter().any(|p| *p == "playbooks/deploy.md"),
        "{res:?}"
    );
}

#[test]
fn bot_private_route_stays_in_bot_dir_and_skips_shared_writes() {
    let dir = TempDir::new().unwrap();
    let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
    let res = store
        .remember(remember(
            "Dana Kim is my thesis advisor.",
            Some(RememberTaxonomy {
                bot_id: Some("ops-bot".to_owned()),
                ..RememberTaxonomy::default()
            }),
        ))
        .unwrap();
    assert_eq!(res.path, "bots/ops-bot/entities/dana-kim.md");
    assert!(!dir.path().join("entities").exists());
    assert!(
        !dir.path().join("TAXONOMY.md").exists(),
        "no shared filing guide from a bot"
    );
    let episodic = dir.path().join("episodic");
    let shards = if episodic.exists() {
        walk(&episodic)
    } else {
        Vec::new()
    };
    for shard in shards {
        let text = fs::read_to_string(&shard).unwrap();
        assert!(
            !text.contains("thesis advisor"),
            "bot fact leaked into shared episodic"
        );
    }
    // A bot-private fact that the classifier cannot place is refused (no shared MEMORY.md).
    let err = store
        .remember(remember(
            "Prefer short answers.",
            Some(RememberTaxonomy {
                bot_id: Some("ops-bot".to_owned()),
                ..RememberTaxonomy::default()
            }),
        ))
        .unwrap_err();
    assert!(matches!(err, MemoryError::InvalidRequest(_)), "{err:?}");
    let reset = store.reset_bot_memory("ops-bot").unwrap();
    assert!(
        reset
            .removed_files
            .iter()
            .any(|p| p == "bots/ops-bot/entities/dana-kim.md")
    );
}

#[test]
fn classifier_blocks_junk_playbooks_incidental_entities_and_operating_rule_tasks() {
    let pages = [(
        "entities/aside.md",
        "---\nkind: service\nname: Aside\n---\n# Aside\n",
    )];
    let index = TaxonomyIndex::from_pages(pages.iter().map(|(p, c)| (*p, *c)), None);

    // Defect B: Korean auxiliary verb phrases ("할 수 있는 방법") and long conversational ASR text
    // must NEVER mint garbage playbook pages like `playbooks/할-수-있.md`.
    for bad_playbook in [
        "할 수 있는 방법",
        "할 수 있는 거 맞지 이거 할 수 있는 방법 좀 알려줘",
        "그냥 되는 순서대로 해보자",
        "How to do it",
    ] {
        let r = route(bad_playbook, &index);
        assert!(
            r.as_ref()
                .is_none_or(|(cat, _)| *cat != TaxonomyCategory::Playbook),
            "garbage playbook must be refused for `{bad_playbook}`, got {r:?}"
        );
    }
    // Legitimate playbooks still route cleanly.
    assert_eq!(
        route("배포 절차: 먼저 태그를 만든다", &index),
        Some((TaxonomyCategory::Playbook, "playbooks/배포.md".to_owned()))
    );

    // Defect C: Incidental CLI invocation (`aside exec`) or late passing mention inside an
    // unrelated note must NOT hijack the note into `entities/aside.md`.
    for non_aside in [
        "CS101 economy midterm: `aside exec`로 자료 받음",
        "한빛대 기말고사 메모: 통계입문 범위가 넓고 경영학개론 수강 정정 검토 중이며 다음부터 aside exec 사용 예정",
    ] {
        let r = route(non_aside, &index);
        assert!(
            r.as_ref().is_none_or(|(_, p)| p != "entities/aside.md"),
            "incidental aside mention must not route to entities/aside.md for `{non_aside}`, got {r:?}"
        );
    }
    // A real fact about Aside still routes to `entities/aside.md`.
    assert_eq!(
        route("Aside is my authenticated browser assistant.", &index),
        Some((TaxonomyCategory::Entity, "entities/aside.md".to_owned()))
    );

    // Defect D: Standing operating rules / multi-item rule dumps with owner date stamps or `마감`
    // must NOT be misclassified as tasks into `tasks/open.md`.
    for non_task in [
        "항상 마감 전에 확인",
        "GOAT 2 landing/review/remote rules (owner 2026-12-07): 1. Squash-merge each PR once fast CI is green; 2. Never rebase or force-push; 3. Must run local review before opening a PR; 4. Remote machines must allow provider actions.",
        "Build failed due to transient timeout on runner.",
    ] {
        let r = route(non_task, &index);
        assert!(
            r.as_ref()
                .is_none_or(|(cat, _)| *cat != TaxonomyCategory::Task),
            "operating rule or causal phrase must not classify as Task for `{non_task}`, got {r:?}"
        );
    }
    // Real commitments with deadlines (including attached Korean suffixes `까지` / `해야`) still
    // classify as Task.
    for real_task in [
        "Need to submit the grant report by 2026-12-20",
        "졸업 논문 마감은 2026-12-30까지",
        "금요일까지 보고서 제출해야 함",
        "내일 보고서 확인해야 한다",
        "월말까지 논문 마감",
        "금요일까지 마감",
    ] {
        assert_eq!(
            route(real_task, &index),
            Some((TaxonomyCategory::Task, "tasks/open.md".to_owned())),
            "real Korean/English task must classify as Task: `{real_task}`"
        );
    }
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}
