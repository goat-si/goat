//! Render bounded skill blocks for a turn.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{
    GOAT_SKILL_NAME_PREFIX, GOAT_SKILL_SCOPE, SkillSource, is_valid_skill_folder_name,
};
use goat2_engine_api::SkillScope;

use super::budget::{BUILTIN_SKILL_TURN_BUDGET_CHARS, MAX_BUILTIN_SKILLS_PER_TURN};
use super::code_scanner::scan_skill_dir_with_approvals;
use super::disk::{
    FoundDiskSkill, is_disk_skill_disabled, read_skill_file_nofollow, sanitize_skill_body,
    skill_file,
};
use super::prompt_paths::read_in_full_paths_notice;
use super::safe_fs::is_external_skill_name;
use super::scan::{NameMatch, RootKey, ScannedSkill, read_skill};
use super::{
    DiscoveredSkillRoot, GlobalSkills, MAX_FILE, MAX_HEAD_SCAN, MAX_SKILL, MAX_SKILLS_PER_TURN,
    MAX_TOTAL, TurnSkillContext, builtin, directory_name, escape_xml_attr, joined_utf16_len,
    mentioned_skill_names, plugins, read_in_full_notice, slice_utf16,
};

impl GlobalSkills {
    /// Load enabled global skills within the per-skill and total prompt budgets.
    pub fn read_for_turn(&self, names: &[String], disabled: &[String]) -> String {
        let disabled_set: HashSet<&str> = disabled.iter().map(String::as_str).collect();
        let mut seen = HashSet::new();
        let mut selected: Vec<&str> = Vec::new();
        for name in names {
            if selected.len() >= MAX_SKILLS_PER_TURN {
                break;
            }
            if directory_name(name).is_some()
                && !disabled_set.contains(name.as_str())
                && seen.insert(name.as_str())
            {
                selected.push(name.as_str());
            }
        }
        if selected.is_empty() {
            return String::new();
        }

        let root_str = self.root.to_string_lossy();
        let mut blocks: Vec<String> = Vec::new();
        let mut omitted: Vec<&str> = Vec::new();
        let mut truncated: Vec<&str> = Vec::new();
        let approved = self.approved_hashes_snapshot();

        for &name in &selected {
            let Some(folder) = directory_name(name) else {
                omitted.push(name);
                continue;
            };
            let dir = self.root.join(folder);
            let Ok(text) = read_skill_file_nofollow(&dir, None, MAX_FILE) else {
                omitted.push(name);
                continue;
            };
            let report = scan_skill_dir_with_approvals(&dir, None, &approved);
            if report.quarantined {
                tracing::warn!(
                    scanner_version = report.scanner_version,
                    skill = %name,
                    findings = report.findings.len(),
                    report = %report.format_report(),
                    "blocked quarantined skill during turn resolution"
                );
                let block = quarantined_skill_block(name, &report).block;
                let worst_notice = read_in_full_notice(&root_str, &selected);
                if joined_utf16_len(&blocks, Some(&block), Some(&worst_notice)) <= MAX_TOTAL {
                    blocks.push(block);
                }
                continue;
            }
            let attr_path = escape_xml_attr(&dir.to_string_lossy());
            let (slice, was_truncated) = slice_utf16(&text, MAX_SKILL);
            let safe_slice = sanitize_skill_body(slice);
            let block = format!(
                "<goat_skill name=\"{name}\" path=\"{attr_path}\">\n{safe_slice}\n</goat_skill>"
            );
            let worst_notice = read_in_full_notice(&root_str, &selected);
            let candidate_len = joined_utf16_len(&blocks, Some(&block), Some(&worst_notice));
            if candidate_len > MAX_TOTAL {
                omitted.push(name);
            } else {
                blocks.push(block);
                if was_truncated {
                    truncated.push(name);
                }
            }
        }

        let unread: Vec<&str> = selected
            .iter()
            .copied()
            .filter(|name| omitted.contains(name) || truncated.contains(name))
            .collect();
        if !unread.is_empty() {
            blocks.push(read_in_full_notice(&root_str, &unread));
        }
        blocks.join("\n\n")
    }

    /// Resolve GOAT and plugin qualifiers directly. For bare names prefer listed names, then
    /// folders, then built-ins.
    /// Enforce file, count and prompt limits. Report truncated or omitted skills for full reading.
    pub fn read_for_turn_with_roots(
        &self,
        names: &[String],
        ctx: &TurnSkillContext<'_>,
        listed: impl Fn(&str) -> bool,
    ) -> String {
        self.read_for_turn_with_policy(names, ctx, listed, true)
    }

    pub(crate) fn read_for_turn_with_policy(
        &self,
        names: &[String],
        ctx: &TurnSkillContext<'_>,
        listed: impl Fn(&str) -> bool,
        personal_skills: bool,
    ) -> String {
        if names.is_empty() {
            return String::new();
        }
        let disabled_global: HashSet<&str> = ctx
            .disabled_global_skills
            .iter()
            .map(String::as_str)
            .collect();
        let disabled_builtin: HashSet<&str> = ctx
            .disabled_built_in_skills
            .iter()
            .map(String::as_str)
            .collect();

        let synthesized_roots: Vec<DiscoveredSkillRoot> = if ctx.discovered_roots.is_empty() {
            ctx.search_roots
                .iter()
                .map(|root| {
                    let is_ws = ctx
                        .workspace_boundary
                        .is_some_and(|cwd| root.starts_with(cwd));
                    let source = if is_ws {
                        SkillSource::Workspace
                    } else if root == &self.root {
                        SkillSource::Goat
                    } else {
                        SkillSource::Agents
                    };
                    let mut root = DiscoveredSkillRoot::new(root.clone(), source);
                    let boundary = ctx.workspace_boundary.filter(|_| is_ws);
                    root.confinement_root = boundary.map(Path::to_path_buf);
                    root
                })
                .collect()
        } else {
            Vec::new()
        };
        let ordered_roots: &[DiscoveredSkillRoot] = if !ctx.discovered_roots.is_empty() {
            ctx.discovered_roots
        } else {
            &synthesized_roots
        };

        enum ResolvedSource {
            BuiltIn {
                name: String,
                body: String,
            },
            File {
                name: String,
                dir: PathBuf,
                confinement_boundary: Option<PathBuf>,
                source: SkillSource,
            },
        }

        // Apply scope to the resolved name under both spellings of a GOAT skill.
        let in_scope = |names: &[&str]| ctx.skill_scope.is_none_or(|s| s.allows_any(names));
        let goat_ok =
            |folder: &str| in_scope(&[folder, &format!("{GOAT_SKILL_NAME_PREFIX}{folder}")]);
        // Names of external skills differ by case only on some systems, so no spelling gets around it.
        let external_ok = |name: &str| {
            let has = |names: &BTreeSet<String>| names.iter().any(|n| n.eq_ignore_ascii_case(name));
            match ctx.skill_scope {
                None | Some(SkillScope::All) => true,
                Some(SkillScope::Only(names)) => has(names),
                Some(SkillScope::Except(names)) => !has(names),
            }
        };
        // A disk hit that is a GOAT skill (by its slug, or a link to one) is checked as that skill.
        let disk_ok = |slug: Option<&str>, folder: &str, dir: &Path| {
            let linked = goat2_engine_api::goat_skill_folder(&self.root, &skill_file(dir));
            match linked.or_else(|| Some(slug?.strip_prefix(GOAT_SKILL_NAME_PREFIX)?.to_owned())) {
                Some(goat) => goat_ok(&goat),
                None => external_ok(slug.unwrap_or(folder)),
            }
        };
        let mut seen: HashSet<String> = HashSet::new();
        let mut resolved: Vec<ResolvedSource> = Vec::new();
        let mut builtin_slots = 0usize;
        // Lazily read the shared mtime-validated catalog once per turn only when a disk lookup is
        // actually needed, avoiding repeated full filesystem walks on every turn.
        let mut scanned_roots: Option<Vec<Arc<Vec<ScannedSkill>>>> = None;

        for raw in names {
            if resolved.len() >= MAX_SKILLS_PER_TURN {
                break;
            }
            if !seen.insert(raw.clone()) {
                continue;
            }

            if !personal_skills {
                let allowed_named = builtin::parse_built_in_skill(raw)
                    .filter(|s| builtin::is_named_built_in_skill(*s))
                    .map(builtin::built_in_skill_str)
                    .or_else(|| {
                        builtin::is_extra_named_built_in_skill(raw).then_some(raw.as_str())
                    });
                if builtin_slots < MAX_BUILTIN_SKILLS_PER_TURN
                    && let Some(slug) = allowed_named
                    && !disabled_builtin.contains(slug)
                    && in_scope(&[slug])
                    && let Some(body) = builtin::named_built_in_skill_body_by_name(slug, &listed)
                {
                    builtin_slots += 1;
                    resolved.push(ResolvedSource::BuiltIn {
                        name: raw.clone(),
                        body,
                    });
                }
                continue;
            }

            if let Some(folder) = directory_name(raw) {
                let md = self.root.join(folder).join("SKILL.md");
                let target = goat2_engine_api::goat_skill_folder(&self.root, &md);
                if !disabled_global.contains(raw.as_str())
                    && !disabled_global.contains(folder)
                    && goat_ok(target.as_deref().unwrap_or(folder))
                {
                    resolved.push(ResolvedSource::File {
                        name: raw.clone(),
                        dir: self.root.join(folder),
                        confinement_boundary: None,
                        source: SkillSource::Goat,
                    });
                }
                continue;
            }

            if let Some((prefix, token)) = raw.split_once(':') {
                if prefix != GOAT_SKILL_SCOPE
                    && plugins::is_valid_plugin_component(prefix)
                    && is_external_skill_name(token)
                    && let Some(found) = find_plugin_skill_cached(
                        prefix,
                        token,
                        ordered_roots,
                        scanned_roots.get_or_insert_with(|| self.catalog.skills_of(ordered_roots)),
                    )
                {
                    let is_disabled =
                        is_disk_skill_disabled(
                            &disabled_global,
                            Some(raw.as_str()),
                            token,
                            &found.folder,
                            found.slug.as_deref(),
                            Some(prefix),
                        ) || !disk_ok(found.slug.as_deref(), &found.folder, &found.dir);
                    if !is_disabled {
                        resolved.push(ResolvedSource::File {
                            name: raw.clone(),
                            dir: found.dir,
                            confinement_boundary: found.confinement_boundary,
                            source: found.source,
                        });
                    }
                }
                continue;
            }

            if is_external_skill_name(raw)
                && let Some(found) = find_skill_cached(
                    raw,
                    ordered_roots,
                    scanned_roots.get_or_insert_with(|| self.catalog.skills_of(ordered_roots)),
                    &self.root,
                )
            {
                let is_disabled = is_disk_skill_disabled(
                    &disabled_global,
                    Some(raw.as_str()),
                    raw,
                    &found.folder,
                    found.slug.as_deref(),
                    found.plugin_name.as_deref(),
                ) || !disk_ok(found.slug.as_deref(), &found.folder, &found.dir);
                if !is_disabled {
                    resolved.push(ResolvedSource::File {
                        name: raw.clone(),
                        dir: found.dir,
                        confinement_boundary: found.confinement_boundary,
                        source: found.source,
                    });
                }
                continue;
            }

            // Reserve at least five slots for custom skills.
            if builtin_slots < MAX_BUILTIN_SKILLS_PER_TURN
                && !disabled_builtin.contains(raw.as_str())
                && in_scope(&[raw])
                && let Some(body) = builtin::named_built_in_skill_body_by_name(raw, &listed)
            {
                builtin_slots += 1;
                resolved.push(ResolvedSource::BuiltIn {
                    name: raw.clone(),
                    body,
                });
                continue;
            }
        }

        if resolved.is_empty() {
            return String::new();
        }

        let all_candidates: Vec<(String, Option<PathBuf>)> = resolved
            .iter()
            .map(|r| match r {
                ResolvedSource::BuiltIn { name, .. } => (name.clone(), None),
                ResolvedSource::File { name, dir, .. } => (name.clone(), Some(dir.clone())),
            })
            .collect();
        let worst_notice = read_in_full_paths_notice(&all_candidates);

        struct Prepared {
            name: String,
            dir: Option<PathBuf>,
            source: SkillSource,
            block: Option<BoundedSkillBlock>,
            quarantined: bool,
        }
        let approved = self.approved_hashes_snapshot();
        let prepared: Vec<Prepared> = resolved
            .into_iter()
            .map(|item| match item {
                ResolvedSource::BuiltIn { name, body } => {
                    let open_tag = format!("<goat_skill name=\"{}\">", escape_xml_attr(&name));
                    let block = bounded_skill_block(&open_tag, &body);
                    Prepared {
                        name,
                        dir: None,
                        source: SkillSource::Builtin,
                        block: Some(block),
                        quarantined: false,
                    }
                }
                ResolvedSource::File {
                    name,
                    dir,
                    confinement_boundary,
                    source,
                } => {
                    let mut quarantined = false;
                    let block =
                        read_skill_file_nofollow(&dir, confinement_boundary.as_deref(), MAX_FILE)
                            .ok()
                            .map(|text| {
                                let report = scan_skill_dir_with_approvals(
                                    &dir,
                                    confinement_boundary.as_deref(),
                                    &approved,
                                );
                                if report.quarantined {
                                    tracing::warn!(
                                        scanner_version = report.scanner_version,
                                        skill = %name,
                                        findings = report.findings.len(),
                                        report = %report.format_report(),
                                        "blocked quarantined skill during turn resolution"
                                    );
                                    quarantined = true;
                                    return quarantined_skill_block(&name, &report);
                                }
                                let open_tag = format!(
                                    "<goat_skill name=\"{}\" path=\"{}\">",
                                    escape_xml_attr(&name),
                                    escape_xml_attr(&dir.to_string_lossy())
                                );
                                bounded_skill_block(&open_tag, &text)
                            });
                    Prepared {
                        name,
                        source,
                        dir: Some(dir),
                        block,
                        quarantined,
                    }
                }
            })
            .collect();

        // First reserve space for custom skills. Then let built-ins borrow space that admitted
        // custom blocks left unused.
        let notice_units = worst_notice.encode_utf16().count();
        let place = |builtin_cap: usize| {
            let mut blocks: Vec<String> = Vec::new();
            let mut unread: Vec<(String, Option<PathBuf>)> = Vec::new();
            let mut builtin_used = 0usize;
            let mut custom_used = 0usize;
            let selected = super::budget::select_skills(
                &prepared,
                |item| item.source,
                |item| {
                    let Some(bounded) = &item.block else {
                        return false;
                    };
                    // Each block costs its length plus the separator before the next block or notice.
                    let cost = bounded.units + 2;
                    if (item.source == SkillSource::Builtin && builtin_used + cost > builtin_cap)
                        || builtin_used + custom_used + cost + notice_units > MAX_TOTAL
                    {
                        return false;
                    }
                    if item.source == SkillSource::Builtin {
                        builtin_used += cost;
                    } else {
                        custom_used += cost;
                    }
                    true
                },
            );
            for (item, keep) in prepared.iter().zip(selected) {
                let Some(bounded) = item.block.as_ref().filter(|_| keep) else {
                    if !item.quarantined {
                        unread.push((item.name.clone(), item.dir.clone()));
                    }
                    continue;
                };
                blocks.push(bounded.block.clone());
                if bounded.truncated && !item.quarantined {
                    unread.push((item.name.clone(), item.dir.clone()));
                }
            }
            (blocks, unread, custom_used)
        };

        let (pass1_blocks, pass1_unread, placed_custom) = place(BUILTIN_SKILL_TURN_BUDGET_CHARS);
        let expanded_cap = BUILTIN_SKILL_TURN_BUDGET_CHARS
            .max(MAX_TOTAL.saturating_sub(placed_custom + notice_units));
        let (mut blocks, unread) = if expanded_cap > BUILTIN_SKILL_TURN_BUDGET_CHARS {
            let (b, u, _) = place(expanded_cap);
            (b, u)
        } else {
            (pass1_blocks, pass1_unread)
        };

        if !unread.is_empty() {
            let notice = read_in_full_paths_notice(&unread);
            if !notice.is_empty() {
                blocks.push(notice);
            }
        }
        blocks.join("\n\n")
    }

    /// Prepend mentioned skills to turn text, leaving native slash commands unchanged.
    pub fn prepare_turn_text(
        &self,
        text: &str,
        ctx: &TurnSkillContext<'_>,
        listed: impl Fn(&str) -> bool,
    ) -> String {
        self.prepare_turn_text_excluding(text, ctx, listed, &[])
    }

    pub fn prepare_turn_text_excluding(
        &self,
        text: &str,
        ctx: &TurnSkillContext<'_>,
        listed: impl Fn(&str) -> bool,
        excluded: &[String],
    ) -> String {
        let skills = self.turn_skill_prefix_excluding(text, ctx, listed, excluded);
        if skills.is_empty() {
            text.to_owned()
        } else if text.is_empty() {
            skills
        } else {
            format!("{skills}\n\n{text}")
        }
    }

    pub fn turn_skill_prefix_excluding(
        &self,
        text: &str,
        ctx: &TurnSkillContext<'_>,
        listed: impl Fn(&str) -> bool,
        excluded: &[String],
    ) -> String {
        let names: Vec<_> = mentioned_skill_names(text)
            .into_iter()
            .filter(|name| !excluded.contains(name))
            .collect();
        if names.is_empty() {
            return String::new();
        }

        self.read_for_turn_with_roots(&names, ctx, listed)
    }

    /// Resolve only named built-in skills, without reading any personal skill directories.
    pub fn turn_builtin_skill_prefix(
        &self,
        text: &str,
        ctx: &TurnSkillContext<'_>,
        listed: impl Fn(&str) -> bool,
    ) -> String {
        let names = mentioned_skill_names(text);
        self.read_for_turn_with_policy(&names, ctx, listed, false)
    }
}

struct BoundedSkillBlock {
    block: String,
    units: usize,
    truncated: bool,
}

fn quarantined_skill_block(
    name: &str,
    report: &super::code_scanner::SkillScanReport,
) -> BoundedSkillBlock {
    let open_tag = format!(
        "<goat_skill_quarantined name=\"{}\" scanner_version=\"{}\" tree_hash=\"{}\">",
        escape_xml_attr(name),
        report.scanner_version,
        escape_xml_attr(&report.tree_hash),
    );
    let raw = report.format_report();
    let (slice, truncated) = slice_utf16(&raw, MAX_SKILL.min(4_096));
    let safe = sanitize_skill_body(slice);
    let block = format!("{open_tag}\n{safe}\n</goat_skill_quarantined>");
    let units = block.encode_utf16().count();
    BoundedSkillBlock {
        block,
        units,
        truncated,
    }
}

/// Escaping can expand the body. Trim at least the overflow on every retry to meet `MAX_SKILL`.
fn bounded_skill_block(open_tag: &str, raw_body: &str) -> BoundedSkillBlock {
    let mut body_budget = MAX_SKILL;
    loop {
        let (slice, truncated) = slice_utf16(raw_body, body_budget);
        let safe = sanitize_skill_body(slice);
        let safe_units = safe.encode_utf16().count();
        if safe_units <= MAX_SKILL || body_budget == 0 {
            let block = format!("{open_tag}\n{safe}\n</goat_skill>");
            let units = block.encode_utf16().count();
            return BoundedSkillBlock {
                block,
                units,
                truncated,
            };
        }
        body_budget = body_budget.saturating_sub(safe_units - MAX_SKILL);
    }
}

fn to_found_disk_skill(root: &DiscoveredSkillRoot, skill: &ScannedSkill) -> FoundDiskSkill {
    let slug = if root.source == SkillSource::Goat {
        format!("{GOAT_SKILL_NAME_PREFIX}{}", skill.folder)
    } else {
        skill.declared_name().unwrap_or(&skill.folder).to_owned()
    };
    FoundDiskSkill {
        slug: Some(slug),
        dir: skill.dir.clone(),
        folder: skill.folder.clone(),
        plugin_name: root.plugin_name.clone(),
        confinement_boundary: root.confinement_root.clone(),
        source: root.source,
    }
}

fn direct_skill_in_root(
    root: &DiscoveredSkillRoot,
    token: &str,
) -> Option<(NameMatch, FoundDiskSkill)> {
    let key = RootKey::of(root);
    let named = !key.layout.single && is_valid_skill_folder_name(token);
    if !named {
        return None;
    }
    key.real()?;
    let mut skill = read_skill(&key, token.to_owned(), key.path.join(token), MAX_HEAD_SCAN)?;
    if root.source == SkillSource::Goat {
        return Some((NameMatch::Listed, to_found_disk_skill(root, &skill)));
    }
    if let Some(name) = Path::new(&skill.realpath)
        .parent()
        .and_then(Path::file_name)
        .and_then(std::ffi::OsStr::to_str)
        && name.eq_ignore_ascii_case(token)
    {
        name.clone_into(&mut skill.folder);
    }
    let matched = skill.matches(token)?;
    Some((matched, to_found_disk_skill(root, &skill)))
}

fn find_in_cached_roots<'a>(
    token: &str,
    entries: impl IntoIterator<Item = (&'a DiscoveredSkillRoot, Option<&'a [ScannedSkill]>)>,
) -> Option<FoundDiskSkill> {
    let mut by_folder = None;
    for (root, scanned) in entries {
        if root.source == SkillSource::Goat {
            if let Some((_, found)) = direct_skill_in_root(root, token) {
                return by_folder.or(Some(found));
            }
            continue;
        }
        let mut root_folder_hit = None;
        if let Some(skills) = scanned {
            for skill in skills {
                match skill.matches(token) {
                    Some(NameMatch::Listed) => return Some(to_found_disk_skill(root, skill)),
                    Some(NameMatch::Folder) => {
                        root_folder_hit =
                            root_folder_hit.or_else(|| Some(to_found_disk_skill(root, skill)));
                    }
                    None => {}
                }
            }
        }
        if let Some(hit) = root_folder_hit {
            by_folder = by_folder.or(Some(hit));
        } else if let Some((matched, hit)) = direct_skill_in_root(root, token) {
            if matched == NameMatch::Listed {
                return Some(hit);
            }
            by_folder = by_folder.or(Some(hit));
        }
    }
    by_folder
}

fn find_plugin_skill_cached(
    plugin: &str,
    token: &str,
    roots: &[DiscoveredSkillRoot],
    scanned: &[Arc<Vec<ScannedSkill>>],
) -> Option<FoundDiskSkill> {
    let iter = roots
        .iter()
        .zip(scanned.iter())
        .filter(|(root, _)| root.plugin_name.as_deref() == Some(plugin))
        .map(|(root, skills)| (root, Some(skills.as_slice())));
    find_in_cached_roots(token, iter)
}

fn find_skill_cached(
    token: &str,
    roots: &[DiscoveredSkillRoot],
    scanned: &[Arc<Vec<ScannedSkill>>],
    host_root: &Path,
) -> Option<FoundDiskSkill> {
    let goat = DiscoveredSkillRoot::new(host_root.to_path_buf(), SkillSource::Goat);
    let iter = roots
        .iter()
        .zip(scanned.iter())
        .map(|(root, skills)| (root, Some(skills.as_slice())))
        .chain(std::iter::once((&goat, None)));
    find_in_cached_roots(token, iter)
}

#[cfg(all(test, unix))]
mod turn_cache_tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::Ordering;

    #[test]
    fn turn_skill_resolution_reuses_catalog_without_rescanning_unchanged_roots() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let ws = dir.path().join("ws");
        fs::create_dir_all(ws.join(".claude/skills/alpha")).unwrap();
        fs::create_dir_all(ws.join(".claude/skills/beta")).unwrap();
        fs::write(
            ws.join(".claude/skills/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: first\n---\nalpha-body-v1",
        )
        .unwrap();
        fs::write(
            ws.join(".claude/skills/beta/SKILL.md"),
            "---\nname: beta\ndescription: second\n---\nbeta-body",
        )
        .unwrap();

        // Wait for kernel ctimes to settle so catalog Print may cache the root.
        // discipline-allow: test-fixed-sleep kernel ctime cannot be backdated in userspace
        std::thread::sleep(std::time::Duration::from_millis(2100));

        let skills = GlobalSkills::for_data_dir(&data);
        let roots =
            super::super::discover_skill_roots_for_driver(&data, Some(&ws), None, None, true);
        let ctx = TurnSkillContext {
            discovered_roots: &roots,
            workspace_boundary: Some(&ws),
            ..TurnSkillContext::default()
        };

        // First turn populates catalog.
        let first = skills.turn_skill_prefix_excluding("run $alpha now", &ctx, |_| true, &[]);
        assert!(first.contains("alpha-body-v1"), "{first}");
        let scans_after_first = skills.catalog.kept.scans.load(Ordering::SeqCst);
        assert!(
            scans_after_first >= 1,
            "turn resolution must populate the shared catalog (got {scans_after_first} scans)"
        );

        // Repeated turns against settled roots must reuse cached catalog metadata (0 rescans).
        for _ in 0..5 {
            let again = skills.turn_skill_prefix_excluding("run $alpha now", &ctx, |_| true, &[]);
            assert!(again.contains("alpha-body-v1"), "{again}");
        }
        assert_eq!(
            skills.catalog.kept.scans.load(Ordering::SeqCst),
            scans_after_first,
            "unchanged roots must not be re-walked on every turn"
        );

        // Editing SKILL.md must be picked up immediately on the next turn.
        fs::write(
            ws.join(".claude/skills/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: first\n---\nalpha-body-v2",
        )
        .unwrap();
        let updated = skills.turn_skill_prefix_excluding("run $alpha now", &ctx, |_| true, &[]);
        assert!(updated.contains("alpha-body-v2"), "{updated}");
    }
}
