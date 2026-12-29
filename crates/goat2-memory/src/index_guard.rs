//! Which pages may enter the text and vector indexes.
//!
//! A page edited outside GOAT can hold a secret or text the person asked to forget. The person's
//! file stays as it is and exact search still reads it; the derived indexes never copy it.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::episodic::{parse_shard_records, shard_paths};
use crate::forget::{ForgetTombstone, check_anti_resurrection};
use crate::io::{normalize_lf, safe_read_bytes, sha256_hex};
use crate::paths::{episodic_date_from_path, is_shared_episodic_path};
use crate::search::SearchableDoc;
use crate::secrets::scan_for_secrets;

/// Whether `content` of the page at `path` may be indexed, by the same rules as a write through GOAT.
pub(crate) fn may_index(
    root: &Path,
    tombstones: &[ForgetTombstone],
    path: &str,
    content: &str,
) -> bool {
    scan_for_secrets(&normalize_lf(content)).is_ok()
        && !is_forgotten(root, tombstones, path, content)
}

fn is_forgotten(root: &Path, tombstones: &[ForgetTombstone], path: &str, content: &str) -> bool {
    if tombstones.is_empty() {
        return false;
    }
    let forgotten = |path: &str, text: &str| {
        check_anti_resurrection(tombstones, Some(path), None, None, text).is_some()
    };
    // A forgotten page is known by the hash of its bytes, which may have had Windows line endings.
    if forgotten(path, content) || content.contains('\r') && forgotten(path, &normalize_lf(content))
    {
        return true;
    }
    let Some(date) = episodic_date_from_path(path) else {
        return false;
    };
    // A daily log: each note is forgotten by its own path, id and source, as in the purge, and a
    // whole log by the hash of its file. The indexed text does not show all of these.
    let shards = if is_shared_episodic_path(path) {
        shard_paths(root, date)
    } else {
        Ok(vec![path.to_owned()])
    };
    let Ok(shards) = shards else { return true };
    shards.iter().any(|shard| {
        let raw = match safe_read_bytes(root, Path::new(shard)) {
            Ok(Some(raw)) => raw,
            Ok(None) => return false,
            Err(_) => return true,
        };
        let raw = String::from_utf8_lossy(&raw);
        forgotten(shard, &raw)
            || parse_shard_records(&raw, shard).iter().any(|note| {
                check_anti_resurrection(
                    tombstones,
                    note.path.as_deref().or(Some(shard)),
                    Some(&note.id),
                    note.source_id.as_deref(),
                    &note.text,
                )
                .is_some()
            })
    })
}

struct Verdict {
    revision: String,
    allowed: bool,
}

/// Remembers the verdict per page, so a refresh checks only pages that changed, and only newly
/// forgotten items on the others. Holds one entry per page of the last pass.
#[derive(Default)]
pub(crate) struct IndexGuard {
    selectors: HashSet<String>,
    pages: HashMap<String, Verdict>,
    #[cfg(test)]
    full_checks: usize,
}

impl IndexGuard {
    /// Drops the documents that may not be indexed and returns their paths.
    pub(crate) fn retain_indexable(
        &mut self,
        root: &Path,
        tombstones: &[ForgetTombstone],
        docs: &mut Vec<SearchableDoc>,
    ) -> Vec<String> {
        let selectors: Vec<String> = tombstones.iter().map(selector_key).collect();
        let current: HashSet<String> = selectors.iter().cloned().collect();
        if !self.selectors.is_subset(&current) {
            // Something is no longer forgotten, so a refused page may be allowed again.
            self.pages.clear();
        }
        let added: Vec<ForgetTombstone> = tombstones
            .iter()
            .zip(&selectors)
            .filter(|(_, key)| !self.selectors.contains(*key))
            .map(|(tombstone, _)| tombstone.clone())
            .collect();
        let mut pages = HashMap::with_capacity(docs.len());
        let mut refused = Vec::new();
        docs.retain(|doc| {
            let known = self
                .pages
                .remove(&doc.path)
                .filter(|v| v.revision == doc.revision);
            let allowed = match known {
                Some(v) if !v.allowed || added.is_empty() => v.allowed,
                Some(_) => !is_forgotten(root, &added, &doc.path, &doc.content),
                None => {
                    #[cfg(test)]
                    {
                        self.full_checks += 1;
                    }
                    may_index(root, tombstones, &doc.path, &doc.content)
                }
            };
            pages.insert(
                doc.path.clone(),
                Verdict {
                    revision: doc.revision.clone(),
                    allowed,
                },
            );
            if !allowed {
                refused.push(doc.path.clone());
            }
            allowed
        });
        self.pages = pages;
        self.selectors = current;
        refused
    }
}

/// Identifies what a tombstone matches. Leaves out the devices that confirmed it, which change often.
fn selector_key(ts: &ForgetTombstone) -> String {
    sha256_hex(
        format!(
            "{:?}",
            (
                &ts.memory_id,
                &ts.sentence,
                &ts.source_id,
                &ts.path,
                &ts.page_id,
                &ts.salt,
                &ts.shingle_hashes,
                &ts.content_sha256,
            )
        )
        .as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{MemoryFileKind, MemoryForgetTarget};

    use super::*;

    fn docs(texts: &[&str]) -> Vec<SearchableDoc> {
        texts
            .iter()
            .enumerate()
            .map(|(i, text)| SearchableDoc {
                path: format!("projects/p{i}.md"),
                kind: MemoryFileKind::Project,
                revision: crate::io::revision_for(text.as_bytes()),
                updated_at: String::new(),
                content: (*text).to_owned(),
            })
            .collect()
    }

    fn forgotten(id: &str, sentence: &str) -> ForgetTombstone {
        ForgetTombstone::from_target(
            &MemoryForgetTarget {
                tombstone_id: id.to_owned(),
                memory_id: None,
                sentence: Some(sentence.to_owned()),
                source_id: None,
                path: None,
            },
            "2026-12-20T10:00:00Z".to_owned(),
            "tester".to_owned(),
        )
    }

    fn pass(guard: &mut IndexGuard, list: &[ForgetTombstone], texts: &[&str]) -> usize {
        let mut docs = docs(texts);
        guard.retain_indexable(Path::new("unused"), list, &mut docs);
        docs.len()
    }

    #[test]
    fn an_unchanged_page_is_checked_once_until_something_is_no_longer_forgotten() {
        let mut guard = IndexGuard::default();
        let mut list = vec![forgotten("a", "red kites over the old harbour")];
        let texts = ["one plain page", "blue boats under the new bridge", "three"];
        assert_eq!(pass(&mut guard, &list, &texts), 3);
        assert_eq!(pass(&mut guard, &list, &texts), 3);
        assert_eq!(guard.full_checks, 3);

        // A peer confirming the forget changes nothing about what is forgotten.
        list[0].purged_devices.insert("dev-b".to_owned());
        assert_eq!(pass(&mut guard, &list, &texts), 3);
        assert_eq!(guard.full_checks, 3);

        // One changed page is checked again; a new forgotten sentence still reaches the others.
        assert_eq!(pass(&mut guard, &list, &["edited", texts[1], texts[2]]), 3);
        assert_eq!(guard.full_checks, 4);
        list.push(forgotten("b", "blue boats under the new bridge"));
        assert_eq!(pass(&mut guard, &list, &["edited", texts[1], texts[2]]), 2);
        assert_eq!(guard.full_checks, 4);

        list.pop();
        assert_eq!(pass(&mut guard, &list, &["edited", texts[1], texts[2]]), 3);
        assert_eq!(guard.full_checks, 7);

        // Pages that are gone are not remembered.
        assert_eq!(pass(&mut guard, &list, &["edited"]), 1);
        assert_eq!(guard.pages.len(), 1);
    }
}
