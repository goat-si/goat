//! Turn-time skill loading for [GlobalSkills]: the bounded `<goat_skill>` blocks and the
//! skill prefix a turn's text gets (split out of `skills/mod.rs`, no behavior change).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use goat2_contracts::{GOAT_SKILL_NAME_PREFIX, GOAT_SKILL_SCOPE, SkillSource};
use goat2_engine_api::SkillScope;

use super::budget::{BUILTIN_SKILL_TURN_BUDGET_CHARS, MAX_BUILTIN_SKILLS_PER_TURN};
use super::disk::{
    find_plugin_skill_in_roots, find_skill_in_ordered_roots, is_disk_skill_disabled,
    read_skill_file_nofollow, sanitize_skill_body, skill_file,
};
use super::prompt_paths::read_in_full_paths_notice;
use super::safe_fs::is_external_skill_name;
use super::{
    DiscoveredSkillRoot, GlobalSkills, MAX_FILE, MAX_SKILL, MAX_SKILLS_PER_TURN, MAX_TOTAL,
    TurnSkillContext, builtin, directory_name, escape_xml_attr, joined_utf16_len,
    mentioned_skill_names, plugins, read_in_full_notice, slice_utf16,
};

impl GlobalSkills {
    /// Reads up to [MAX_SKILLS_PER_TURN] enabled global skills within [MAX_SKILL] / [MAX_TOTAL]
    /// turn prompt budgets (v1 `GlobalSkills.readForTurn`).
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

    /// Reads up to [MAX_SKILLS_PER_TURN] enabled skills referenced in `names` across:
    /// 1. Host-managed global skills (`$goat:<folder>`) in `self.root`, unless disabled.
    /// 2. Qualified plugin skills (`$<plugin>:<token>`, e.g. `$codexclaw:cxc-loop` or
    ///    `$codexclaw:loop`) searched across matching plugin roots in active-harness order.
    /// 3. Plain `$<token>` skills (e.g. `$cxc-loop`, `$aside-jun`, `$loop`) searched in ordered
    ///    roots (`workspace > goat > active harness (+ plugins) > agents > other harnesses`),
    ///    matching the name each skill is listed by first, and folder names after that.
    /// 4. Named built-in skills (`goat-discipline`, `goat-docs`) at lowest precedence.
    ///
    /// Enforces [MAX_SKILLS_PER_TURN], [MAX_FILE], [MAX_SKILL], and [MAX_TOTAL] across all
    /// resolved skills, skips missing/unreadable directories cleanly, and appends a read-in-full
    /// notice for any truncated or budget-omitted skills.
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

        // Build effective ordered DiscoveredSkillRoot slice: prefer `ctx.discovered_roots` when
        // provided, otherwise synthesize from legacy `ctx.search_roots`.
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

        // B-14: a skill's own name decides; a GOAT global skill is one skill under both spellings.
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

            // 1. Host-managed global skill ($goat:<folder>).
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

            // 2. Qualified plugin skill ($<plugin>:<token>, e.g. $codexclaw:cxc-loop).
            if let Some((prefix, token)) = raw.split_once(':') {
                if prefix != GOAT_SKILL_SCOPE
                    && plugins::is_valid_plugin_component(prefix)
                    && is_external_skill_name(token)
                    && let Some(found) = find_plugin_skill_in_roots(prefix, token, ordered_roots)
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

            // 3. Plain user/workspace/plugin skill ($<token>, e.g. $cxc-loop, $aside-jun),
            //    searched in exact ordered roots (workspace > goat > active harness (+ plugins)
            //    > agents > other harnesses (+ plugins)).
            if is_external_skill_name(raw)
                && let Some(found) = find_skill_in_ordered_roots(raw, ordered_roots, &self.root)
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

            // 4. Named built-in skills ($goat-discipline, $goat-docs, $phone-use) at lowest precedence,
            //    bounded to MAX_BUILTIN_SKILLS_PER_TURN so custom skills keep >= 5 of 8 slots.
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

        // Render every block first, so the built-in pool can be sized from what the custom skills
        // in this turn actually need.
        struct Prepared {
            name: String,
            dir: Option<PathBuf>,
            source: SkillSource,
            block: Option<BoundedSkillBlock>,
        }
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
                    }
                }
                ResolvedSource::File {
                    name,
                    dir,
                    confinement_boundary,
                    source,
                } => {
                    let block =
                        read_skill_file_nofollow(&dir, confinement_boundary.as_deref(), MAX_FILE)
                            .ok()
                            .map(|text| {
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
                    }
                }
            })
            .collect();

        // Two-pass placement: pass 1 enforces the 20k built-in floor so custom skills always keep
        // at least MAX_TOTAL - BUILTIN_SKILL_TURN_BUDGET_CHARS. Pass 2 expands the built-in cap
        // using only the custom blocks that actually placed in pass 1, so unplaced custom blocks
        // never starve a built-in that still fits (including built-ins alone loading in full).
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
                    unread.push((item.name.clone(), item.dir.clone()));
                    continue;
                };
                blocks.push(bounded.block.clone());
                if bounded.truncated {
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

    /// Prepends any resolved `<goat_skill>` blocks for `$skill` mentions found in `text`.
    /// Leading `/` native slash commands are returned unchanged (v1 `withBuiltInSkillText`).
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

/// One rendered `<goat_skill>` block with its UTF-16 length.
struct BoundedSkillBlock {
    block: String,
    units: usize,
    truncated: bool,
}

/// Renders one `<goat_skill>` block whose body stays within `MAX_SKILL` UTF-16 units after
/// `sanitize_skill_body` escapes closing tags. Each retry cuts the raw body by at least the overflow,
/// and escaping never shortens text, so the loop ends after a few rounds.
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
