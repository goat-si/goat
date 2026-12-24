//! Host-known names for memory files (MEM-V25-P1). The store derives labels from file content
//! (`goat2_memory::labels`); the host knows what a file's path only encodes: the project behind
//! `projects/<key>.md`, the thread behind `threads/<id>.md` and the bot behind `bots/<id>/...`.
//! Labels are display-only; no file is renamed or moved.

use std::collections::BTreeMap;

use goat2_contracts::MemoryFileEntry;
use goat2_memory::paths::sanitize_slug;

/// Looks up the human names behind memory file paths. Implemented by the host over its project
/// list, thread store and bot registry; every method is cheap and never blocks on I/O beyond an
/// in-memory read.
pub trait MemoryLabelResolver: Send + Sync {
    /// `(project key, project name)` for every known project (the key memory files use, i.e. the
    /// project id).
    fn project_names(&self) -> Vec<(String, String)>;
    /// Title of the thread with this id, if the host has it.
    fn thread_title(&self, thread_id: &str) -> Option<String>;
    /// Display name of the bot with this id, if the host has it.
    fn bot_name(&self, bot_id: &str) -> Option<String>;
}

/// Overlays host-known names on `entries`:
///
/// - `projects/<slug>.md`: the project whose key sanitizes to `<slug>` (file names hold the
///   sanitized key). When two projects map to one slug the file stays unlabeled.
/// - Project family members keep their topic and use the project as subtitle.
/// - `threads/<id>.md`: the thread's title.
/// - `bots/<id>/MEMORY.md`: the bot's name as title; other files under `bots/<id>/` get it as
///   subtitle and keep their own title.
///
/// A host name replaces a content-derived title (the host's name is the current one). Blank names
/// are ignored.
pub fn apply_host_labels(entries: &mut [MemoryFileEntry], resolver: &dyn MemoryLabelResolver) {
    let mut projects: Option<BTreeMap<String, Option<String>>> = None;
    for entry in entries.iter_mut() {
        if let Some(member) = goat2_memory::parts::parse_member_path(&entry.path)
            && member.dir == "projects"
        {
            let by_slug = projects.get_or_insert_with(|| project_names_by_slug(resolver));
            if let Some(Some(name)) = by_slug.get(member.stem) {
                entry.subtitle = Some(name.clone());
            }
            entry.title.get_or_insert_with(|| match member.member {
                goat2_memory::parts::FamilyMember::Part(n) => format!("Part {n}"),
                goat2_memory::parts::FamilyMember::History => "History".to_owned(),
            });
        } else if let Some(stem) = entry
            .path
            .strip_prefix("projects/")
            .and_then(|rest| rest.strip_suffix(".md"))
            .filter(|s| !s.contains('/'))
        {
            let by_slug = projects.get_or_insert_with(|| project_names_by_slug(resolver));
            if let Some(Some(name)) = by_slug.get(stem) {
                entry.title = Some(name.clone());
            }
        } else if let Some(id) = entry
            .path
            .strip_prefix("threads/")
            .and_then(|rest| rest.strip_suffix(".md"))
            .filter(|s| !s.contains('/'))
        {
            if let Some(title) = non_blank(resolver.thread_title(id)) {
                entry.title = Some(title);
            }
        } else if let Some((bot_id, rest)) = entry
            .path
            .strip_prefix("bots/")
            .and_then(|r| r.split_once('/'))
            && let Some(name) = non_blank(resolver.bot_name(bot_id))
        {
            if rest == "MEMORY.md" {
                entry.title = Some(name);
            } else {
                entry.subtitle = Some(match entry.subtitle.take() {
                    Some(existing) => format!("{name} · {existing}"),
                    None => name,
                });
            }
        }
    }
}

/// Sanitized project key -> name, `None` where two projects share a slug (ambiguous).
pub(super) fn project_names_by_slug(
    resolver: &dyn MemoryLabelResolver,
) -> BTreeMap<String, Option<String>> {
    let mut by_slug: BTreeMap<String, Option<String>> = BTreeMap::new();
    for (key, name) in resolver.project_names() {
        let Some(name) = non_blank(Some(name)) else {
            continue;
        };
        by_slug
            .entry(sanitize_slug(&key))
            .and_modify(|v| *v = None)
            .or_insert(Some(name));
    }
    by_slug
}

fn non_blank(name: Option<String>) -> Option<String> {
    name.map(|n| n.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|n| !n.is_empty())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use goat2_contracts::MemoryFileKind;

    pub(crate) struct Fixed;

    impl MemoryLabelResolver for Fixed {
        fn project_names(&self) -> Vec<(String, String)> {
            vec![
                ("0b6f4c1e-1111".into(), "GOAT 2 데스크톱".into()),
                (
                    "38ad751d-d84f-a82d-eabc-111111111111".into(),
                    "goat2".into(),
                ),
                ("dup/a".into(), "First".into()),
                ("dup a".into(), "Second".into()),
                ("blank".into(), "   ".into()),
            ]
        }
        fn thread_title(&self, thread_id: &str) -> Option<String> {
            (thread_id == "thr_abc").then(|| "메모리 이름 정리".to_owned())
        }
        fn bot_name(&self, bot_id: &str) -> Option<String> {
            (bot_id == "bot_ops").then(|| "Ops bot".to_owned())
        }
    }

    fn entry(path: &str, title: Option<&str>, subtitle: Option<&str>) -> MemoryFileEntry {
        MemoryFileEntry {
            entity_kind: None,
            path: path.to_owned(),
            kind: MemoryFileKind::Concept,
            bytes: 1,
            revision: "r".into(),
            updated_at: "2026-12-07T00:00:00Z".into(),
            synced: true,
            virtual_merged: false,
            has_conflict: false,
            provenance: None,
            title: title.map(Into::into),
            subtitle: subtitle.map(Into::into),
            summary: None,
        }
    }

    #[test]
    fn host_names_label_projects_threads_and_bots_without_touching_paths() {
        let mut entries = vec![
            entry("projects/0b6f4c1e-1111.md", Some("0b6f stale"), None),
            entry("projects/dup-a.md", None, None),
            entry("projects/blank.md", Some("From heading"), None),
            entry("projects/unknown.md", None, None),
            entry("threads/thr_abc.md", None, None),
            entry("threads/thr_gone.md", Some("Heading"), None),
            entry("bots/bot_ops/MEMORY.md", None, None),
            entry("bots/bot_ops/routines/nightly.md", Some("Nightly"), None),
            entry(
                "bots/bot_ops/episodic/2026-12-06/dev.md",
                None,
                Some("2026-12-06"),
            ),
            entry("concepts/general.md", None, None),
        ];
        let paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
        apply_host_labels(&mut entries, &Fixed);
        let titles: Vec<Option<&str>> = entries.iter().map(|e| e.title.as_deref()).collect();
        assert_eq!(
            titles,
            vec![
                Some("GOAT 2 데스크톱"),
                None, // two projects share the slug: ambiguous, left unlabeled
                Some("From heading"),
                None,
                Some("메모리 이름 정리"),
                Some("Heading"),
                Some("Ops bot"),
                Some("Nightly"),
                None,
                None,
            ]
        );
        assert_eq!(entries[7].subtitle.as_deref(), Some("Ops bot"));
        assert_eq!(entries[8].subtitle.as_deref(), Some("Ops bot · 2026-12-06"));
        let after: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
        assert_eq!(paths, after);
    }

    #[tokio::test]
    async fn service_list_files_carries_content_and_host_labels() {
        use super::super::service::MemoryService;
        use goat2_memory::EditRequest;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
        let write = |path: &str, content: &str| EditRequest {
            path: path.to_owned(),
            content: content.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "tester".to_owned(),
            source: None,
        };
        svc.write_file(write(
            "projects/0b6f4c1e-1111.md",
            "## Current\n- 배포는 lidge에서 실행한다.\n",
        ))
        .await
        .unwrap();
        svc.write_file(write("threads/thr_abc.md", "## Current\n- Thread fact.\n"))
            .await
            .unwrap();
        svc.write_file(write(
            "concepts/runbook.md",
            "# Deploy runbook\n- Drain first.\n",
        ))
        .await
        .unwrap();

        let find = |files: &[MemoryFileEntry], path: &str| {
            files.iter().find(|f| f.path == path).cloned().unwrap()
        };
        let before = svc.list_files(None, true).await.unwrap();
        assert_eq!(find(&before, "projects/0b6f4c1e-1111.md").title, None);
        assert_eq!(
            find(&before, "projects/0b6f4c1e-1111.md")
                .summary
                .as_deref(),
            Some("배포는 lidge에서 실행한다.")
        );
        assert_eq!(
            find(&before, "concepts/runbook.md").title.as_deref(),
            Some("Deploy runbook")
        );

        svc.set_label_resolver(Arc::new(Fixed));
        let after = svc.list_files(None, true).await.unwrap();
        assert_eq!(
            find(&after, "projects/0b6f4c1e-1111.md").title.as_deref(),
            Some("GOAT 2 데스크톱")
        );
        assert_eq!(
            find(&after, "threads/thr_abc.md").title.as_deref(),
            Some("메모리 이름 정리")
        );
        assert_eq!(
            before.iter().map(|f| &f.path).collect::<Vec<_>>(),
            after.iter().map(|f| &f.path).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn project_shard_names_survive_legacy_reads_and_new_writes() {
        use super::super::service::MemoryService;
        use goat2_memory::EditRequest;
        let dir = tempfile::tempdir().unwrap();
        let svc = MemoryService::open(dir.path().to_path_buf(), "home", true, false).unwrap();
        let id = "38ad751d-d84f-a82d-eabc-111111111111";
        let path = format!("projects/{id}/part-14.md");
        let legacy = format!(
            "---\ntitle: {id} (part 14)\ncustom: intact\n---\n# Build cache\n- Keep this.\n"
        );
        let write = |path: String, content: String| EditRequest {
            path,
            content,
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "tester".into(),
            source: None,
        };
        svc.write_file(write(path.clone(), legacy.clone()))
            .await
            .unwrap();
        let original = svc.read_file(path.clone(), false).await.unwrap();
        svc.set_label_resolver(std::sync::Arc::new(Fixed));
        let files = svc.list_files(None, true).await.unwrap();
        let shard = files.iter().find(|f| f.path == path).unwrap();
        assert_eq!(shard.subtitle.as_deref(), Some("goat2"));
        assert_eq!(shard.title.as_deref(), Some("Build cache"));
        assert_eq!(
            original.content,
            svc.read_file(path.clone(), false).await.unwrap().content
        );
        let main = format!("projects/{id}.md");
        svc.remember(goat2_memory::RememberRequest {
            scope: goat2_contracts::MemoryScope::Project,
            text: "Check :mark[release notes]{rank=1} before publishing.".into(),
            project_key: Some(id.into()),
            actor: "tester".into(),
            memory_id: None,
            thread_id: None,
            source_id: None,
            provenance: None,
            taxonomy: None,
        })
        .await
        .unwrap();
        let remembered = svc.read_file(main.clone(), false).await.unwrap();
        assert!(
            remembered
                .content
                .contains("Check release notes before publishing.")
        );
        let fields = goat2_memory::io::parse_frontmatter(&remembered.content).fields;
        assert_eq!(fields["projectname"], "goat2");
        assert_eq!(fields["title"], "goat2");
        svc.write_file(write(
            main.clone(),
            "# Release :mark[process]{rank=1}\n".into(),
        ))
        .await
        .unwrap();
        svc.write_file(write(path.clone(), legacy)).await.unwrap();
        for (file, title) in [(main, "Release process"), (path, "Build cache")] {
            let content = svc.read_file(file, false).await.unwrap().content;
            let fields = goat2_memory::io::parse_frontmatter(&content).fields;
            assert_eq!(fields["projectname"], "goat2");
            assert_eq!(fields["title"], title);
            if title == "Build cache" {
                assert_eq!(fields["custom"], "intact");
                assert!(content.ends_with("# Build cache\n- Keep this.\n"));
            }
        }
    }
}
