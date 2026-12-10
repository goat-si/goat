//! Turn-time skill loading for [GlobalSkills]: the bounded `<goat_skill>` blocks and the
//! skill prefix a turn's text gets (split out of `skills/mod.rs`, no behavior change).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use goat2_contracts::{GOAT_SKILL_SCOPE, SkillSource, is_valid_skill_folder_name};

use super::disk::{
    find_plugin_skill_in_roots, find_skill_in_ordered_roots, is_disk_skill_disabled,
    read_skill_file_nofollow, sanitize_skill_body,
};
use super::prompt_paths::read_in_full_paths_notice;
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
    ///    matching direct folder name first and then frontmatter `name:` within each root.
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

    fn read_for_turn_with_policy(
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
                    DiscoveredSkillRoot {
                        path: root.clone(),
                        source,
                        plugin_name: None,
                        confinement_root: is_ws
                            .then_some(ctx.workspace_boundary)
                            .flatten()
                            .map(Path::to_path_buf),
                    }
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
            },
        }

        let mut seen: HashSet<String> = HashSet::new();
        let mut resolved: Vec<ResolvedSource> = Vec::new();

        for raw in names {
            if resolved.len() >= MAX_SKILLS_PER_TURN {
                break;
            }
            if !seen.insert(raw.clone()) {
                continue;
            }

            if !personal_skills {
                if let Some(skill) = builtin::parse_built_in_skill(raw)
                    && builtin::is_named_built_in_skill(skill)
                    && !disabled_builtin.contains(builtin::built_in_skill_str(skill))
                    && let Some(body) = builtin::named_built_in_skill_body(skill, &listed)
                {
                    resolved.push(ResolvedSource::BuiltIn {
                        name: raw.clone(),
                        body,
                    });
                }
                continue;
            }

            // 1. Host-managed global skill ($goat:<folder>).
            if let Some(folder) = directory_name(raw) {
                if !disabled_global.contains(raw.as_str()) && !disabled_global.contains(folder) {
                    resolved.push(ResolvedSource::File {
                        name: raw.clone(),
                        dir: self.root.join(folder),
                        confinement_boundary: None,
                    });
                }
                continue;
            }

            // 2. Qualified plugin skill ($<plugin>:<token>, e.g. $codexclaw:cxc-loop).
            if let Some((prefix, token)) = raw.split_once(':') {
                if prefix != GOAT_SKILL_SCOPE
                    && plugins::is_valid_plugin_component(prefix)
                    && is_valid_skill_folder_name(token)
                    && let Some(found) = find_plugin_skill_in_roots(prefix, token, ordered_roots)
                {
                    let is_disabled = is_disk_skill_disabled(
                        &disabled_global,
                        Some(raw.as_str()),
                        token,
                        &found.folder,
                        found.slug.as_deref(),
                        Some(prefix),
                    );
                    if !is_disabled {
                        resolved.push(ResolvedSource::File {
                            name: raw.clone(),
                            dir: found.dir,
                            confinement_boundary: found.confinement_boundary,
                        });
                    }
                }
                continue;
            }

            // 3. Plain user/workspace/plugin skill ($<token>, e.g. $cxc-loop, $aside-jun),
            //    searched in exact ordered roots (workspace > goat > active harness (+ plugins)
            //    > agents > other harnesses (+ plugins)).
            if is_valid_skill_folder_name(raw)
                && let Some(found) = find_skill_in_ordered_roots(raw, ordered_roots, &self.root)
            {
                let is_disabled = is_disk_skill_disabled(
                    &disabled_global,
                    Some(raw.as_str()),
                    raw,
                    &found.folder,
                    found.slug.as_deref(),
                    found.plugin_name.as_deref(),
                );
                if !is_disabled {
                    resolved.push(ResolvedSource::File {
                        name: raw.clone(),
                        dir: found.dir,
                        confinement_boundary: found.confinement_boundary,
                    });
                }
                continue;
            }

            // 4. Named built-in skills ($goat-discipline, $goat-docs, $phone-use) at lowest precedence.
            if !disabled_builtin.contains(raw.as_str())
                && let Some(body) = builtin::named_built_in_skill_body_by_name(raw, &listed)
            {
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

        let mut blocks: Vec<String> = Vec::new();
        let mut unread: Vec<(String, Option<PathBuf>)> = Vec::new();
        let all_candidates: Vec<(String, Option<PathBuf>)> = resolved
            .iter()
            .map(|r| match r {
                ResolvedSource::BuiltIn { name, .. } => (name.clone(), None),
                ResolvedSource::File { name, dir, .. } => (name.clone(), Some(dir.clone())),
            })
            .collect();
        let worst_notice = read_in_full_paths_notice(&all_candidates);

        for item in resolved {
            match item {
                ResolvedSource::BuiltIn { name, body } => {
                    let attr_name = escape_xml_attr(&name);
                    let (slice, was_truncated) = slice_utf16(&body, MAX_SKILL);
                    let safe_slice = sanitize_skill_body(slice);
                    let block =
                        format!("<goat_skill name=\"{attr_name}\">\n{safe_slice}\n</goat_skill>");
                    let candidate_len =
                        joined_utf16_len(&blocks, Some(&block), Some(&worst_notice));
                    if candidate_len > MAX_TOTAL {
                        unread.push((name, None));
                    } else {
                        blocks.push(block);
                        if was_truncated {
                            unread.push((name, None));
                        }
                    }
                }
                ResolvedSource::File {
                    name,
                    dir,
                    confinement_boundary,
                } => {
                    let Ok(text) =
                        read_skill_file_nofollow(&dir, confinement_boundary.as_deref(), MAX_FILE)
                    else {
                        unread.push((name, Some(dir)));
                        continue;
                    };
                    let attr_name = escape_xml_attr(&name);
                    let attr_path = escape_xml_attr(&dir.to_string_lossy());
                    let (slice, was_truncated) = slice_utf16(&text, MAX_SKILL);
                    let safe_slice = sanitize_skill_body(slice);
                    let block = format!(
                        "<goat_skill name=\"{attr_name}\" path=\"{attr_path}\">\n{safe_slice}\n</goat_skill>"
                    );
                    let candidate_len =
                        joined_utf16_len(&blocks, Some(&block), Some(&worst_notice));
                    if candidate_len > MAX_TOTAL {
                        unread.push((name, Some(dir)));
                    } else {
                        blocks.push(block);
                        if was_truncated {
                            unread.push((name, Some(dir)));
                        }
                    }
                }
            }
        }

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
