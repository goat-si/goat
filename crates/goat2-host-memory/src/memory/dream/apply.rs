//! Applying candidates to memory files: target paths, conflict classification, new facts and
//! supersedes.

use super::*;

#[derive(Debug, Clone)]
pub(super) enum FileItem {
    RawLine(String),
    Bullet(ParsedBullet),
}

pub(super) fn item_is_pinned(items: &[FileItem], idx: usize) -> bool {
    let Some(FileItem::Bullet(bullet)) = items.get(idx) else {
        return false;
    };
    bullet.pinned || idx.checked_sub(1).is_some_and(|i| matches!(&items[i], FileItem::RawLine(line) if line.trim().starts_with("<!--") && is_bullet_pinned(Some(line), "")))
}

pub(super) enum ConflictCheck {
    None,
    Duplicate,
    Contradiction { existing_idx: usize },
}

pub(super) fn target_path_for_candidate(candidate: &CandidateFact) -> String {
    match candidate.scope {
        MemoryScope::User => "MEMORY.md".to_owned(),
        MemoryScope::Project => match candidate
            .project_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(pk) => format!("projects/{}.md", sanitize_slug(pk)),
            None => "MEMORY.md".to_owned(),
        },
        MemoryScope::Thread => format!("threads/{}.md", sanitize_slug(&candidate.thread_id)),
    }
}

pub(super) fn effective_scope_for_candidate(candidate: &CandidateFact) -> MemoryScope {
    match candidate.scope {
        MemoryScope::Project
            if candidate
                .project_key
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty) =>
        {
            MemoryScope::User
        }
        other => other,
    }
}

pub(super) async fn load_or_fetch_target_file<'a>(
    service: &MemoryService,
    cache: &'a mut BTreeMap<String, CachedTargetFile>,
    path: &str,
) -> Result<&'a mut CachedTargetFile, MemoryError> {
    let slot = match cache.entry(path.to_owned()) {
        std::collections::btree_map::Entry::Occupied(cached) => return Ok(cached.into_mut()),
        std::collections::btree_map::Entry::Vacant(slot) => slot,
    };
    let fetched = match service.read_file(path.to_owned(), false).await {
        Ok(doc) => CachedTargetFile {
            path: path.to_owned(),
            revision: Some(doc.revision),
            bullets: extract_bullets(&doc.content),
            content: doc.content,
        },
        Err(MemoryError::NotFound { .. }) => CachedTargetFile {
            path: path.to_owned(),
            revision: None,
            content: String::new(),
            bullets: Vec::new(),
        },
        Err(err) => return Err(err),
    };
    Ok(slot.insert(fetched))
}

pub(super) fn classify_against_existing(
    candidate: &CandidateFact,
    existing: &[ParsedBullet],
) -> ConflictCheck {
    let cand_norm = normalize_for_dedup(&candidate.text);
    let cand_tokens: BTreeSet<String> = extract_conflict_tokens(&candidate.text)
        .into_iter()
        .collect();
    let cand_nums = extract_numeric_literals(&candidate.text.to_lowercase());
    let cand_non_num_tokens: BTreeSet<String> = cand_tokens
        .iter()
        .filter(|t| !t.chars().all(|c| c.is_ascii_digit()))
        .cloned()
        .collect();

    // First pass: check exact/normalized duplicates across all bullets.
    for bullet in existing {
        let ex_norm = normalize_for_dedup(&bullet.clean_text);
        if !cand_norm.is_empty() && cand_norm == ex_norm {
            return ConflictCheck::Duplicate;
        }
        let ex_tokens: BTreeSet<String> = extract_conflict_tokens(&bullet.clean_text)
            .into_iter()
            .collect();
        if !cand_tokens.is_empty()
            && cand_tokens == ex_tokens
            && candidate.polarity_negative == bullet.polarity_negative
        {
            return ConflictCheck::Duplicate;
        }
    }

    // Second pass: check contradictions on same subject (requiring a real semantic link:
    // differing numeric value, shared non-subject token, or shared tool/choice selection verb
    // family — never a bare correction marker alone!) and choose the bullet with the highest
    // overlap score rather than the first bullet in file order.
    let subj_tokens: BTreeSet<String> = extract_conflict_tokens(&candidate.subject)
        .into_iter()
        .collect();
    let cand_non_subj: BTreeSet<String> = cand_tokens.difference(&subj_tokens).cloned().collect();
    let mut best_conflict: Option<(usize, usize)> = None;

    for (idx, bullet) in existing.iter().enumerate() {
        let ex_tokens: BTreeSet<String> = extract_conflict_tokens(&bullet.clean_text)
            .into_iter()
            .collect();
        let ex_nums = extract_numeric_literals(&bullet.clean_text.to_lowercase());
        let shared_all = cand_tokens.intersection(&ex_tokens).count();

        let same_subject = !candidate.subject.is_empty()
            && candidate.subject.chars().count() >= 2
            && candidate.subject == bullet.subject;

        let mut conflict_score: Option<usize> = None;

        if same_subject {
            let ex_non_subj: BTreeSet<String> =
                ex_tokens.difference(&subj_tokens).cloned().collect();
            let shared_non_subj = cand_non_subj.intersection(&ex_non_subj).count();
            let numeric_diff = !cand_nums.is_empty() && !ex_nums.is_empty() && cand_nums != ex_nums;
            let both_selection =
                has_selection_verb(&candidate.text) && has_selection_verb(&bullet.clean_text);
            let same_polarity_or_correction =
                candidate.polarity_negative == bullet.polarity_negative || candidate.is_correction;

            if numeric_diff
                || shared_non_subj >= 1
                || (same_polarity_or_correction && both_selection)
            {
                let score = shared_non_subj * 10
                    + usize::from(numeric_diff) * 8
                    + usize::from(both_selection) * 5
                    + shared_all;
                conflict_score = Some(score);
            }
        }

        if conflict_score.is_none() && !cand_tokens.is_empty() && !ex_tokens.is_empty() {
            if candidate.polarity_negative != bullet.polarity_negative {
                let union = cand_tokens.union(&ex_tokens).count();
                let non_subj_overlap = if same_subject {
                    let ex_non_subj: BTreeSet<String> =
                        ex_tokens.difference(&subj_tokens).cloned().collect();
                    cand_non_subj.intersection(&ex_non_subj).count()
                } else {
                    shared_all
                };
                if non_subj_overlap >= 1 && union > 0 && (shared_all as f64 / union as f64) >= 0.50
                {
                    conflict_score = Some(non_subj_overlap * 10 + shared_all);
                }
            }

            if conflict_score.is_none()
                && !cand_nums.is_empty()
                && !ex_nums.is_empty()
                && cand_nums != ex_nums
            {
                let ex_non_num: BTreeSet<String> = ex_tokens
                    .iter()
                    .filter(|t| !t.chars().all(|c| c.is_ascii_digit()))
                    .cloned()
                    .collect();
                let shared = cand_non_num_tokens.intersection(&ex_non_num).count();
                let denom = cand_non_num_tokens.len().min(ex_non_num.len());
                if shared >= 2 && denom > 0 && (shared as f64 / denom as f64) >= 0.75 {
                    conflict_score = Some(shared * 10 + 8);
                }
            }
        }

        if let Some(score) = conflict_score {
            let replace = match best_conflict {
                None => true,
                Some((best_score, _)) => score > best_score,
            };
            if replace {
                best_conflict = Some((score, idx));
            }
        }
    }

    match best_conflict {
        Some((_, existing_idx)) => ConflictCheck::Contradiction { existing_idx },
        None => ConflictCheck::None,
    }
}

pub(super) fn has_selection_verb(text: &str) -> bool {
    const SELECTION_VERBS: &[&str] = &[
        "use", "uses", "using", "prefer", "prefers", "switched", "switch", "choose", "chose",
        "default", "defaults", "사용", "선호", "使用",
    ];
    let lower = text.to_lowercase();
    SELECTION_VERBS
        .iter()
        .any(|verb| contains_word(&lower, verb))
}

pub(super) fn contains_word(haystack_lower: &str, needle: &str) -> bool {
    if !needle.is_ascii() {
        return haystack_lower.contains(needle);
    }
    haystack_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w == needle)
}

pub(super) async fn apply_new_fact(
    service: &MemoryService,
    cached: &mut CachedTargetFile,
    candidate: &CandidateFact,
    today_date: &str,
) -> Result<bool, MemoryError> {
    let provenance = format_provenance(candidate.pinned, today_date);
    let source_id = format!("{}:{}", candidate.thread_id, candidate.source_turn_id);
    let req = RememberRequest {
        taxonomy: None,
        scope: effective_scope_for_candidate(candidate),
        text: candidate.text.clone(),
        memory_id: Some(candidate.fact_id.clone()),
        project_key: candidate.project_key.clone(),
        thread_id: Some(candidate.thread_id.clone()),
        source_id: Some(source_id),
        actor: DREAM_ACTOR.to_owned(),
        provenance: Some(provenance),
    };

    match service.remember(req).await {
        Ok(res) => {
            refresh_cached_file(service, cached, &res.path).await?;
            Ok(true)
        }
        Err(MemoryError::Forgotten { tombstone_id }) => {
            tracing::debug!(
                target: "goat2_host_memory::memory::dream",
                %tombstone_id,
                fact_id = %candidate.fact_id,
                "skipping candidate fact blocked by forget tombstone"
            );
            Ok(false)
        }
        Err(MemoryError::SecretRefused { .. }) => Ok(false),
        Err(err) => Err(err),
    }
}

pub(super) async fn apply_supersede(
    service: &MemoryService,
    cached: &mut CachedTargetFile,
    existing_idx: usize,
    candidate: &CandidateFact,
    today_date: &str,
) -> Result<bool, MemoryError> {
    let provenance = format_provenance(candidate.pinned, today_date);
    let source_id = format!("{}:{}", candidate.thread_id, candidate.source_turn_id);
    let existing_mem_id = cached.bullets[existing_idx].memory_id.clone();
    let remainder =
        supersede_remainder(&cached.bullets[existing_idx].clean_text, &candidate.subject);

    if let Some(mem_id) = existing_mem_id
        && remainder.is_none()
    {
        let req = RememberRequest {
            taxonomy: None,
            scope: effective_scope_for_candidate(candidate),
            text: candidate.text.clone(),
            memory_id: Some(mem_id),
            project_key: candidate.project_key.clone(),
            thread_id: Some(candidate.thread_id.clone()),
            source_id: Some(source_id),
            actor: DREAM_ACTOR.to_owned(),
            provenance: Some(provenance),
        };
        return match service.remember(req).await {
            Ok(res) => {
                refresh_cached_file(service, cached, &res.path).await?;
                Ok(true)
            }
            Err(MemoryError::Forgotten { tombstone_id }) => {
                tracing::debug!(target: "goat2_host_memory::memory::dream", %tombstone_id, "skipping superseded fact blocked by tombstone");
                Ok(false)
            }
            Err(MemoryError::SecretRefused { .. }) => Ok(false),
            Err(err) => Err(err),
        };
    }

    // Existing bullet had no `<!-- mem:... -->` marker: replace it cleanly via `write_file`.
    let mut items = parse_file_items(&cached.content);
    let mut bullet_pos = 0usize;
    let mut replaced = false;
    for item in &mut items {
        if let FileItem::Bullet(b) = item {
            if bullet_pos == existing_idx {
                let comment = format!(
                    "<!-- mem:{} src:{} provenance:{} -->",
                    sanitize_slug(&candidate.fact_id),
                    sanitize_comment_token(&source_id),
                    sanitize_comment_token(&provenance),
                );
                b.comment_line = Some(comment);
                b.memory_id = Some(sanitize_slug(&candidate.fact_id));
                b.owned_by_dream = true;
                b.pinned = candidate.pinned;
                b.dream_date = NaiveDate::parse_from_str(today_date, "%Y-%m-%d").ok();
                b.raw_lines = vec![format!("- {}", candidate.text)];
                b.clean_text = candidate.text.clone();
                b.subject = candidate.subject.clone();
                b.polarity_negative = candidate.polarity_negative;
                replaced = true;
                break;
            }
            bullet_pos += 1;
        }
    }
    if !replaced {
        return apply_new_fact(service, cached, candidate, today_date).await;
    }

    if let Some(text) = remainder {
        let current = items.iter().position(
            |item| matches!(item, FileItem::RawLine(line) if line.trim() == "## Current"),
        );
        let position = if let Some(current) = current {
            items
                .iter()
                .enumerate()
                .skip(current + 1)
                .find_map(|(idx, item)| {
                    matches!(item, FileItem::RawLine(line) if line.trim().starts_with("## "))
                        .then_some(idx)
                })
                .unwrap_or(items.len())
        } else {
            items.push(FileItem::RawLine("## Current".to_owned()));
            items.len()
        };
        items.insert(
            position,
            FileItem::Bullet(build_parsed_bullet(None, vec![format!("- {text}")])),
        );
    }

    let new_content = render_file_items(&items);
    let edit_req = EditRequest {
        path: cached.path.clone(),
        content: new_content,
        base_revision: cached.revision.clone(),
        require_base_if_exists: cached.revision.is_some(),
        allow_shrink: false,
        actor: DREAM_ACTOR.to_owned(),
        source: Some(source_id),
    };
    match service.write_file(edit_req).await {
        Ok(res) => {
            refresh_cached_file(service, cached, &res.path).await?;
            Ok(true)
        }
        Err(MemoryError::Forgotten { tombstone_id }) => {
            tracing::debug!(target: "goat2_host_memory::memory::dream", %tombstone_id, "skipping superseded edit blocked by tombstone");
            Ok(false)
        }
        Err(MemoryError::SecretRefused { .. }) => Ok(false),
        Err(err) => Err(err),
    }
}

pub(super) async fn refresh_cached_file(
    service: &MemoryService,
    cached: &mut CachedTargetFile,
    path: &str,
) -> Result<(), MemoryError> {
    match service.read_file(path.to_owned(), false).await {
        Ok(doc) => {
            cached.revision = Some(doc.revision);
            cached.bullets = extract_bullets(&doc.content);
            cached.content = doc.content;
            Ok(())
        }
        Err(MemoryError::NotFound { .. }) => {
            cached.revision = None;
            cached.content.clear();
            cached.bullets.clear();
            Ok(())
        }
        Err(err) => Err(err),
    }
}

pub(super) fn format_provenance(pinned: bool, date: &str) -> String {
    if pinned {
        format!("dream_verified_pinned@{date}")
    } else {
        format!("dream_verified@{date}")
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn lane_d_unbound_project_facts_never_become_global() {
        let mut fact = CandidateFact {
            fact_id: "one".into(), text: "Use metric units".into(), subject: "units".into(),
            polarity_negative: false, scope: MemoryScope::Project, project_key: None,
            thread_id: "local".into(), source_turn_id: "turn".into(), source_seq: 1,
            is_correction: false, pinned: false, evidence_quotes: Vec::new(),
            supporting_thread_ids: Vec::new(), kind: CandidateKind::Fact, confidence_milli: 900,
        };
        assert_ne!(target_path_for_candidate(&fact), "MEMORY.md");
        assert_ne!(effective_scope_for_candidate(&fact), MemoryScope::User);
        fact.project_key = Some("web".into());
        assert_eq!(target_path_for_candidate(&fact), "projects/web.md");
        fact.scope = MemoryScope::User;
        assert_eq!(target_path_for_candidate(&fact), "MEMORY.md");
    }
}
