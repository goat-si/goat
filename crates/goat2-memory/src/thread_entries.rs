//! Which memory entries came out of given threads: for removing what a disconnected connector led to
//! (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md). Finds only. The caller removes
//! each one with [MemoryStore::forget], which also covers sync, history and the search indexes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::episodic::parse_shard_records;
use crate::io::{normalize_lf, safe_read_to_string};
use crate::paths::{resolve_no_symlinks, sanitize_slug};
use crate::{MemoryError, MemoryStore, sanitize_comment_token};

/// The affected threads, and since when (RFC 3339) each one is.
pub type ThreadsSince = BTreeMap<String, String>;

impl MemoryStore {
    /// The ids of entries that threads of `since` wrote at or after their time: notes taken from an
    /// assistant's answers, and facts an agent saved. Notes of what the person said stay. A fact page
    /// keeps no time, so `saved_at` (thread, entry id) answers it, and a fact without one counts.
    pub fn entries_of_threads(
        &self,
        since: &ThreadsSince,
        saved_at: &dyn Fn(&str, &str) -> Option<String>,
    ) -> Result<BTreeSet<String>, MemoryError> {
        let mut found = BTreeSet::new();
        if since.is_empty() {
            return Ok(found);
        }
        let mut files = Vec::new();
        collect(&self.root, "", &mut files)?;
        for path in files {
            let Some(raw) = safe_read_to_string(&self.root, Path::new(&path))? else {
                continue;
            };
            let raw = normalize_lf(&raw);
            if path.contains("episodic/") {
                notes(&raw, &path, since, &mut found);
            }
            facts(&raw, since, saved_at, &mut found);
        }
        Ok(found)
    }
}

/// Every note and page below `dir`, but not GOAT's own dot folders.
fn collect(root: &Path, dir: &str, out: &mut Vec<String>) -> Result<(), MemoryError> {
    let abs = resolve_no_symlinks(root, Path::new(dir))?;
    if !abs.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(abs)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let path = if dir.is_empty() {
            name.clone()
        } else {
            format!("{dir}/{name}")
        };
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect(root, &path, out)?;
        } else if kind.is_file() && (name.ends_with(".md") || name.ends_with(".jsonl")) {
            out.push(path);
        }
    }
    Ok(())
}

/// Notes in a shard. The heading names the thread and the time: `## 10:42 UTC · thread:<id>`.
fn notes(raw: &str, path: &str, since: &ThreadsSince, found: &mut BTreeSet<String>) {
    for record in parse_shard_records(raw, path) {
        let thread = [Some(record.actor.as_str()), record.source_id.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|who| who.strip_prefix("thread:"))
            .and_then(|thread| of(since, thread));
        if thread.is_some_and(|from| !before(&record.at, from)) {
            found.insert(record.id);
        }
    }
    let date = path
        .split('/')
        .find(|part| chrono::NaiveDate::parse_from_str(part, "%Y-%m-%d").is_ok());
    let mut from_thread = false;
    for line in raw.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            let time = heading.get(..5).unwrap_or_default();
            from_thread = heading
                .split_whitespace()
                .find_map(|word| word.strip_prefix("thread:"))
                .and_then(|thread| of(since, thread))
                .is_some_and(|from| {
                    // To the minute: the end of the note's minute decides.
                    date.is_none_or(|date| !before(&format!("{date}T{time}:59.999Z"), from))
                });
        } else if from_thread
            && let Some(marker) = line.strip_prefix("<!-- e:")
            && !marker.split_whitespace().any(|word| word == "src:user")
            && let Some(id) = marker.split_whitespace().next()
        {
            found.insert(id.to_owned());
        }
    }
}

/// Saved facts: `<!-- mem:<id> src:thread:<thread> ... -->`.
fn facts(
    raw: &str,
    since: &ThreadsSince,
    saved_at: &dyn Fn(&str, &str) -> Option<String>,
    found: &mut BTreeSet<String>,
) {
    for marker in raw.split("<!-- mem:").skip(1) {
        let marker = marker.split("-->").next().unwrap_or_default();
        let mut words = marker.split_whitespace();
        let Some(id) = words.next() else { continue };
        let Some(thread) = words.find_map(|word| word.strip_prefix("src:thread:")) else {
            continue;
        };
        if let Some(from) = of(since, thread)
            && saved_at(thread, id).is_none_or(|at| !before(&at, from))
        {
            found.insert(id.to_owned());
        }
    }
}

/// The time of the thread written as `name`, which can be the id as GOAT spells it in a heading or
/// a marker.
fn of<'a>(since: &'a ThreadsSince, name: &str) -> Option<&'a str> {
    since
        .iter()
        .find(|(id, _)| {
            *id == name || sanitize_slug(id) == name || sanitize_comment_token(id) == name
        })
        .map(|(_, from)| from.as_str())
}

/// Whether `a` is before `b`. Times that cannot be read count as not before.
fn before(a: &str, b: &str) -> bool {
    let read = |at: &str| chrono::DateTime::parse_from_rfc3339(at).ok();
    matches!((read(a), read(b)), (Some(a), Some(b)) if a < b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ForgetRequest;

    const SHARD: &str = "episodic/2026-12-23/mac.md";
    const PAGE: &str = "concepts/synthetic.md";

    fn store(dir: &Path) -> MemoryStore {
        MemoryStore::open(dir, "mac").unwrap()
    }

    fn put(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn since() -> ThreadsSince {
        BTreeMap::from([("t1".to_owned(), "2026-12-23T10:30:00Z".to_owned())])
    }

    #[test]
    fn finds_what_the_affected_threads_wrote_since_and_forget_removes_only_that() {
        let dir = tempfile::tempdir().unwrap();
        put(
            dir.path(),
            SHARD,
            "# Episodic Log — 2026-12-23 (device: mac)\n\n\
             ## 10:29 UTC · thread:t1\n<!-- e:early src:assistant observed:2026-12-23 scope:shared -->\n- KEEP early\n\n\
             ## 10:30 UTC · thread:t1\n<!-- e:asst src:assistant observed:2026-12-23 scope:shared -->\n- CANARY answer\n\
             <!-- e:mine src:user observed:2026-12-23 scope:shared -->\n- KEEP my words\n\n\
             ## 11:00 UTC · thread:t10\n<!-- e:other src:assistant observed:2026-12-23 scope:shared -->\n- KEEP other thread\n",
        );
        put(
            dir.path(),
            PAGE,
            "# Synthetic\n\n<!-- mem:m-new src:thread:t1 -->\n- CANARY saved\n\n\
             <!-- mem:m-old src:thread:t1 -->\n- KEEP saved early\n\n\
             <!-- mem:m-other src:thread:t2 -->\n- KEEP saved elsewhere\n",
        );
        let mut store = store(dir.path());
        let saved = |_: &str, id: &str| (id == "m-old").then(|| "2026-12-23T09:00:00Z".to_owned());
        let found = store.entries_of_threads(&since(), &saved).unwrap();
        assert_eq!(found, BTreeSet::from(["asst".into(), "m-new".into()]));

        for id in found {
            store
                .forget(ForgetRequest {
                    memory_id: Some(id),
                    actor: "test".into(),
                    ..ForgetRequest::default()
                })
                .unwrap();
        }
        let kept = fs::read_to_string(dir.path().join(SHARD)).unwrap()
            + &fs::read_to_string(dir.path().join(PAGE)).unwrap();
        assert!(!kept.contains("CANARY"), "{kept}");
        assert_eq!(kept.matches("KEEP").count(), 5, "{kept}");
        assert!(
            store
                .entries_of_threads(&since(), &saved)
                .unwrap()
                .is_empty()
        );
    }

    /// Every file below the memory folder, the databases and their logs included.
    fn files_with(dir: &Path, text: &str) -> Vec<String> {
        let mut found = Vec::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.extend(files_with(&path, text));
            } else if fs::read(&path)
                .unwrap()
                .windows(text.len())
                .any(|w| w == text.as_bytes())
            {
                found.push(path.display().to_string());
            }
        }
        found
    }

    #[test]
    fn a_forgotten_fact_leaves_no_bytes_in_any_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = store(dir.path());
        for (thread, text) in [("t1", "fact SYNTHETIC-CANARY-noon"), ("t2", "KEEP fact")] {
            store
                .remember(crate::RememberRequest {
                    taxonomy: None,
                    scope: goat2_contracts::MemoryScope::User,
                    text: text.into(),
                    memory_id: None,
                    project_key: None,
                    thread_id: None,
                    source_id: Some(format!("thread:{thread}")),
                    actor: format!("thread:{thread}"),
                    provenance: None,
                })
                .unwrap();
        }
        // A note the extractor took is journaled as Markdown.
        let note = "\n## 11:00 UTC · thread:t1\n<!-- e:note src:assistant observed:2026-12-23 scope:shared -->\n- SYNTHETIC-CANARY-noon\n";
        put(
            dir.path(),
            SHARD,
            &format!("# Episodic Log — 2026-12-23 (device: mac)\n{note}"),
        );
        store.record_local_episodic_append(SHARD, note).unwrap();
        for id in store.entries_of_threads(&since(), &|_, _| None).unwrap() {
            store
                .forget(ForgetRequest {
                    memory_id: Some(id),
                    actor: "test".into(),
                    ..ForgetRequest::default()
                })
                .unwrap();
        }
        assert_eq!(
            files_with(dir.path(), "SYNTHETIC-CANARY-noon"),
            Vec::<String>::new()
        );
        assert!(!files_with(dir.path(), "KEEP fact").is_empty());
    }

    #[test]
    fn no_affected_thread_finds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), PAGE, "<!-- mem:m-1 src:thread:t1 -->\n- KEEP\n");
        let store = store(dir.path());
        assert!(
            store
                .entries_of_threads(&BTreeMap::new(), &|_, _| None)
                .unwrap()
                .is_empty()
        );
    }
}
