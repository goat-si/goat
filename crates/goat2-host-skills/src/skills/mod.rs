//! Global skills live in `<dataDir>/skills/<folder>/SKILL.md`.
//! [catalog] caches listings and watches roots. Turns read bounded skill blocks from disk.

mod aside;
pub mod budget;
pub mod builtin;
mod catalog;
// Workspace roots are not watched on Windows, and these tests use one.
#[cfg(all(test, unix))]
mod catalog_tests;
mod catalog_watch;
pub mod cloud_agents;
pub mod code_scanner;
mod disk;
pub mod frontmatter;
pub mod genui;
pub(crate) mod harness;
#[cfg(test)]
mod harness_tests;
pub mod instructions;
mod mentions;
pub mod phone_use;
pub mod plugins;
mod prompt_paths;
pub mod provider;
pub mod read_dedup;
mod roots;
pub(crate) mod safe_fs;
mod scan;
pub mod skill_approval;
mod skill_tree;
mod turn;
pub(crate) mod workspace;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    GOAT_SKILL_NAME_PREFIX, GOAT_SKILL_SCOPE, GlobalSkillEntry, GlobalSkillsInventory, SkillSource,
    is_goat_skill_name, is_valid_skill_folder_name,
};

use self::catalog::Catalog;
use self::disk::{
    dedup_aliases, is_name_disabled, is_safe_skill_file, merge_duplicate_entry,
    read_skill_meta_nofollow,
};
use self::frontmatter::{SkillFrontmatter, parse_skill_frontmatter};
use self::prompt_paths::env_home_dir;
use self::roots::{NAMED_BUILT_IN_SKILL_META, discover_skill_roots_for_driver_with_host_root};

pub use self::budget::{
    BUILTIN_SKILL_INDEX_BUDGET_CHARS, BUILTIN_SKILL_TURN_BUDGET_CHARS,
    CUSTOM_SKILL_INDEX_BUDGET_CHARS, FIRST_TURN_TRIGGER_MAX_CHARS, FirstTurnSkillIndex,
    MAX_BUILTIN_SKILLS_PER_TURN, SkillIndexBudgets, format_first_turn_skill_index,
    format_first_turn_skill_index_with_budgets,
};
pub use self::code_scanner::{
    CodeScanFinding, FindingSeverity, SCANNER_VERSION, SinkKind, SkillScanCache, SkillScanReport,
    scan_skill_dir, scan_skill_dir_with_approvals, scan_text,
};
pub use self::harness::{
    ActiveHarness, harness_id_for_driver, moves_home, skill_source_for_driver,
};
pub use self::instructions::{
    DEFAULT_WORKSPACE_INSTRUCTION_FILES, InstructionHead, InstructionLoadError,
    LoadedInstructionFile, WORKSPACE_INSTRUCTION_CLIP_BYTES, WORKSPACE_INSTRUCTION_MAX_BYTES,
    discover_workspace_instruction_files, read_workspace_instruction_file,
    read_workspace_instruction_head,
};
pub use self::mentions::mentioned_skill_names;
pub use self::prompt_paths::{
    CompressedSkillPaths, compress_path_for_prompt, compress_path_with_home,
    compress_skill_file_paths, compress_skill_paths,
};
pub use self::read_dedup::{
    ALREADY_READ_FILE_TAG, DEFAULT_MAX_TRACKED_FILES, DEFAULT_MAX_TRACKED_THREADS,
    FileMentionDedupDecision, ThreadFileReadRegistry, ThreadFileReadTracker, content_sha256_hex,
    format_already_read_file_marker,
};
pub use self::roots::{
    DiscoveredSkillRoot, SkillListOptions, discover_skill_roots, discover_skill_roots_for_driver,
    discover_skill_roots_tagged, effective_workspace_cwd,
};
pub use self::scan::{SkillLayout, SkillRules};

/// Maximum directory entries scanned in `<dataDir>/skills` (v1 `MAX_SCAN`).
pub const MAX_SCAN: usize = 200;
/// Maximum bytes read from `SKILL.md` during inventory listing (v1 `16 * 1024`).
pub const MAX_HEAD_SCAN: usize = 16 * 1024;
/// Maximum bytes read from `SKILL.md` when loading a skill for a turn (v1 `MAX_FILE`).
pub const MAX_FILE: usize = 128 * 1024;
/// Maximum UTF-16 code units per skill body in a turn prompt (v1 `MAX_SKILL`).
pub const MAX_SKILL: usize = 24_000;
/// Maximum total UTF-16 code units across all skill blocks + notice in a turn (v1 `MAX_TOTAL`).
pub const MAX_TOTAL: usize = 48_000;
/// Maximum distinct global skills attached to one turn (v1 `.slice(0, 8)`).
pub const MAX_SKILLS_PER_TURN: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum GlobalSkillError {
    #[error("Invalid global skill name")]
    InvalidName,
    #[error("Invalid global skill path")]
    InvalidPath,
    #[error("Skill not found")]
    NotFound,
    #[error("Skill is not a directory")]
    NotADirectory,
    #[error("Failed to read global skills directory: {0}")]
    Io(#[from] io::Error),
}

/// Manages `<dataDir>/skills` on the local host.
#[derive(Debug, Clone)]
pub struct GlobalSkills {
    root: PathBuf,
    catalog: Arc<Catalog>,
    scan_cache: Arc<SkillScanCache>,
    approved_skill_hashes: Arc<Mutex<HashSet<String>>>,
}

impl GlobalSkills {
    pub fn new(global_skills_dir: impl Into<PathBuf>) -> Self {
        Self {
            root: global_skills_dir.into(),
            catalog: Arc::default(),
            scan_cache: Arc::new(SkillScanCache::new()),
            approved_skill_hashes: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Explicitly approves a skill's whole-tree scan hash so scanned findings do not quarantine it.
    pub fn approve_skill_tree_hash(&self, tree_hash: impl Into<String>) {
        self.approved_skill_hashes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(tree_hash.into());
        self.scan_cache.invalidate_all();
    }

    pub(super) fn approved_hashes_snapshot(&self) -> HashSet<String> {
        let mut hashes = self
            .approved_skill_hashes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(data_dir) = self.root.parent() {
            let file = data_dir.join("approved-skill-hashes.json");
            if let Ok(raw) = goat2_host_kit::regular_file::read_regular_to_string(
                &file,
                256 * 1024,
                goat2_host_kit::regular_file::SymlinkPolicy::Refuse,
            ) && let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw)
            {
                hashes.extend(parsed);
            }
        }
        hashes
    }

    /// Runs the versioned static scanner on a skill directory or file and returns the structured report.
    pub fn inspect_skill_security(
        &self,
        dir: &Path,
        confinement: Option<&Path>,
    ) -> SkillScanReport {
        let approved = self.approved_hashes_snapshot();
        scan_skill_dir_with_approvals(dir, confinement, &approved)
    }

    /// Returns structured quarantine reports for all unapproved skills flagged in the unified roots.
    pub fn quarantined_skills(&self, opts: &SkillListOptions<'_>) -> Vec<SkillScanReport> {
        let approved = self.approved_hashes_snapshot();
        let roots = discover_skill_roots_for_driver_with_host_root(
            &self.root,
            opts.cwd,
            opts.home_dir,
            None,
            false,
        );
        let scanned = self.catalog.skills_of(&roots);
        scanned
            .into_iter()
            .flat_map(|skills| {
                skills
                    .iter()
                    .filter(|s| {
                        s.scan_report.quarantined && !approved.contains(&s.scan_report.tree_hash)
                    })
                    .map(|s| s.scan_report.clone())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Listeners run once per burst on the watcher thread. Hand off blocking work.
    pub fn on_change(&self, listener: impl Fn() + Send + Sync + 'static) {
        self.catalog.kept.listen(Arc::new(listener));
    }

    pub fn for_data_dir(data_dir: &Path) -> Self {
        Self::new(data_dir.join("skills"))
    }

    pub fn dir(&self) -> &Path {
        &self.root
    }

    /// List global folders with regular, unlinked guides and apply the disabled list.
    pub fn list(&self, disabled: &[String]) -> Result<GlobalSkillsInventory, GlobalSkillError> {
        let disabled_set: HashSet<&str> = disabled.iter().map(String::as_str).collect();
        let mut entries = read_entries(&self.root)?;
        entries.sort();

        let mut skills = Vec::new();
        for folder in entries {
            if !is_valid_skill_folder_name(&folder) {
                continue;
            }
            let dir = self.root.join(&folder);
            if dir.parent() != Some(self.root.as_path()) || !is_safe_skill_file(&dir, None) {
                continue;
            }
            let Ok(meta) = read_skill_meta_nofollow(&dir, None, MAX_FILE) else {
                continue;
            };
            let fm = parse_skill_frontmatter(&meta.head_text);
            let name = format!("{GOAT_SKILL_NAME_PREFIX}{folder}");
            let approved = self.approved_hashes_snapshot();
            let report = self.scan_cache.get_or_scan(&dir, &meta.content_hash, || {
                scan_skill_dir_with_approvals(&dir, None, &approved)
            });
            let quarantined = report.quarantined && !approved.contains(&report.tree_hash);
            if quarantined {
                tracing::warn!(
                    scanner_version = report.scanner_version,
                    skill = %name,
                    findings = report.findings.len(),
                    report = %report.format_report(),
                    "quarantined skill disabled in inventory"
                );
            }
            let enabled = !quarantined
                && !disabled_set.contains(name.as_str())
                && !disabled_set.contains(folder.as_str());
            let (display_name, description, user_invocation_only, user_invocable) = match fm {
                SkillFrontmatter::Parsed {
                    name,
                    description,
                    user_invocation_only,
                    user_invocable,
                } => (name, description, user_invocation_only, user_invocable),
                SkillFrontmatter::Missing | SkillFrontmatter::Malformed => (None, None, None, None),
            };
            skills.push(GlobalSkillEntry {
                slug: Some(name.clone()),
                name,
                path: dir.to_string_lossy().into_owned(),
                scope: GOAT_SKILL_SCOPE.to_owned(),
                enabled,
                display_name,
                description,
                user_invocation_only,
                user_invocable,
                source: Some(SkillSource::Goat),
                realpath: Some(meta.realpath),
                content_hash: Some(meta.content_hash),
                aliases: None,
                plugin_name: None,
                also_in: None,
                ..Default::default()
            });
        }

        Ok(GlobalSkillsInventory {
            global_skills_dir: self.root.to_string_lossy().into_owned(),
            skills,
        })
    }

    /// Skip unreadable roots. Merge canonical duplicates and aliases, then keep the first
    /// case-insensitive name per harness and plugin.
    /// Merge equal names and hashes across harnesses in `also_in`. Keep distinct content.
    pub fn list_unified(&self, opts: &SkillListOptions<'_>) -> GlobalSkillsInventory {
        self.list_unified_for(opts, None)
    }

    /// Prefer the active harness so duplicate names resolve as they do on send.
    pub(crate) fn list_unified_for(
        &self,
        opts: &SkillListOptions<'_>,
        active_source: Option<ActiveHarness>,
    ) -> GlobalSkillsInventory {
        let disabled_global: HashSet<&str> = opts
            .disabled_global_skills
            .iter()
            .map(String::as_str)
            .collect();
        let disabled_builtin: HashSet<&str> = opts
            .disabled_built_in_skills
            .iter()
            .map(String::as_str)
            .collect();

        let roots = discover_skill_roots_for_driver_with_host_root(
            &self.root,
            opts.cwd,
            opts.home_dir,
            active_source,
            false,
        );
        let scanned = self.catalog.skills_of(&roots);

        let mut by_realpath: HashMap<String, usize> = HashMap::new();
        // Harnesses that travel as agents are told apart, so each keeps its own version of a name.
        let mut by_source_slug: HashMap<SkillOwner<'_>, usize> = HashMap::new();
        let mut by_slug_hash: HashMap<(String, String), usize> = HashMap::new();
        let mut seen_disk_slugs: HashSet<String> = HashSet::new();
        let mut skills: Vec<GlobalSkillEntry> = Vec::new();

        for (root, found) in roots.iter().zip(&scanned) {
            let source = root.source;
            let harness = root.harness_id.filter(|_| source == SkillSource::Agents);
            let plugin_name = &root.plugin_name;
            for skill in found.iter() {
                let folder = skill.folder.clone();
                let (display_name, description, user_invocation_only, user_invocable) =
                    match &skill.frontmatter {
                        SkillFrontmatter::Parsed {
                            name,
                            description,
                            user_invocation_only,
                            user_invocable,
                        } => (
                            name.clone(),
                            description.clone(),
                            *user_invocation_only,
                            *user_invocable,
                        ),
                        SkillFrontmatter::Missing | SkillFrontmatter::Malformed => {
                            (None, None, None, None)
                        }
                    };
                let (name, slug) = if source == SkillSource::Goat {
                    let goat_prefixed = format!("{GOAT_SKILL_NAME_PREFIX}{folder}");
                    (goat_prefixed.clone(), goat_prefixed)
                } else if let Some(ref fm_name) = display_name
                    && is_valid_skill_folder_name(fm_name)
                {
                    (fm_name.clone(), fm_name.clone())
                } else {
                    (folder.clone(), folder.clone())
                };

                let mut candidate_aliases: Vec<String> = Vec::new();
                if source != SkillSource::Goat && folder != slug {
                    candidate_aliases.push(folder.clone());
                }
                if let Some(plugin) = plugin_name {
                    candidate_aliases.push(format!("{plugin}:{slug}"));
                    if folder != slug {
                        candidate_aliases.push(format!("{plugin}:{folder}"));
                    }
                }
                dedup_aliases(&mut candidate_aliases, &slug);

                let slug_lower = slug.to_ascii_lowercase();
                seen_disk_slugs.insert(slug_lower.clone());
                seen_disk_slugs.insert(folder.to_ascii_lowercase());

                if let Some(&idx) = by_realpath.get(&skill.realpath) {
                    merge_duplicate_entry(
                        &mut skills[idx],
                        source,
                        root.harness_id,
                        &slug,
                        &candidate_aliases,
                    );
                    by_source_slug
                        .entry((source, harness, plugin_name.clone(), slug_lower))
                        .or_insert(idx);
                    continue;
                }

                if by_source_slug.contains_key(&(
                    source,
                    harness,
                    plugin_name.clone(),
                    slug_lower.clone(),
                )) {
                    continue;
                }

                if let Some(&idx) =
                    by_slug_hash.get(&(slug_lower.clone(), skill.content_hash.clone()))
                {
                    merge_duplicate_entry(
                        &mut skills[idx],
                        source,
                        root.harness_id,
                        &slug,
                        &candidate_aliases,
                    );
                    by_source_slug
                        .entry((source, harness, plugin_name.clone(), slug_lower))
                        .or_insert(idx);
                    continue;
                }

                let approved = self.approved_hashes_snapshot();
                let quarantined = skill.scan_report.quarantined
                    && !approved.contains(&skill.scan_report.tree_hash);
                let enabled = !quarantined
                    && ![slug.as_str(), folder.as_str()].into_iter().any(|name| {
                        is_name_disabled(&disabled_global, name)
                            || is_name_disabled(
                                &disabled_global,
                                &format!("{GOAT_SKILL_NAME_PREFIX}{name}"),
                            )
                            || plugin_name.as_deref().is_some_and(|plugin| {
                                is_name_disabled(&disabled_global, &format!("{plugin}:{name}"))
                            })
                    });

                let idx = skills.len();
                by_realpath.insert(skill.realpath.clone(), idx);
                by_source_slug.insert(
                    (source, harness, plugin_name.clone(), slug_lower.clone()),
                    idx,
                );
                by_slug_hash.insert((slug_lower, skill.content_hash.clone()), idx);

                skills.push(GlobalSkillEntry {
                    name,
                    path: skill.dir.to_string_lossy().into_owned(),
                    scope: source.as_str().to_owned(),
                    enabled,
                    display_name,
                    description,
                    user_invocation_only,
                    user_invocable,
                    source: Some(source),
                    slug: Some(slug),
                    realpath: Some(skill.realpath.clone()),
                    content_hash: Some(skill.content_hash.clone()),
                    aliases: (!candidate_aliases.is_empty()).then_some(candidate_aliases),
                    plugin_name: plugin_name.clone(),
                    harness_id: root.harness_id.map(str::to_owned),
                    also_in: None,
                    ..Default::default()
                });
            }
        }

        if opts.include_built_in {
            for &(skill, display_name, description) in NAMED_BUILT_IN_SKILL_META {
                let slug = builtin::built_in_skill_str(skill);
                if !seen_disk_slugs.insert(slug.to_owned()) {
                    continue;
                }
                skills.push(GlobalSkillEntry {
                    name: slug.to_owned(),
                    path: format!("goat:builtin/{slug}"),
                    scope: SkillSource::Builtin.as_str().to_owned(),
                    enabled: !disabled_builtin.contains(slug),
                    display_name: Some(display_name.to_owned()),
                    description: Some(description.to_owned()),
                    user_invocation_only: None,
                    user_invocable: None,
                    source: Some(SkillSource::Builtin),
                    slug: Some(slug.to_owned()),
                    realpath: None,
                    content_hash: None,
                    aliases: None,
                    plugin_name: None,
                    also_in: None,
                    ..Default::default()
                });
            }
            for &(slug, display_name, description) in builtin::EXTRA_NAMED_BUILT_IN_SKILLS {
                if !seen_disk_slugs.insert(slug.to_owned()) {
                    continue;
                }
                skills.push(GlobalSkillEntry {
                    name: slug.to_owned(),
                    path: format!("goat:builtin/{slug}"),
                    scope: SkillSource::Builtin.as_str().to_owned(),
                    enabled: !disabled_builtin.contains(slug),
                    display_name: Some(display_name.to_owned()),
                    description: Some(description.to_owned()),
                    user_invocation_only: None,
                    user_invocable: None,
                    source: Some(SkillSource::Builtin),
                    slug: Some(slug.to_owned()),
                    realpath: None,
                    content_hash: None,
                    aliases: None,
                    plugin_name: None,
                    also_in: None,
                    ..Default::default()
                });
            }
        }

        GlobalSkillsInventory {
            global_skills_dir: self.root.to_string_lossy().into_owned(),
            skills,
        }
    }

    /// Validate the global name and unlink symlinks without removing their targets.
    pub fn remove(&self, name: &str) -> Result<(), GlobalSkillError> {
        let folder = directory_name(name).ok_or(GlobalSkillError::InvalidName)?;
        let target = self.root.join(folder);
        if target.parent() != Some(self.root.as_path()) {
            return Err(GlobalSkillError::InvalidPath);
        }
        let meta = match fs::symlink_metadata(&target) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(GlobalSkillError::NotFound);
            }
            Err(e) => return Err(GlobalSkillError::Io(e)),
        };
        if meta.file_type().is_symlink() {
            // Directory symlinks require remove_dir on Windows. Unix unlinks both kinds alike.
            #[cfg(windows)]
            {
                if fs::remove_file(&target).is_err() {
                    fs::remove_dir(&target)?;
                }
            }
            #[cfg(not(windows))]
            {
                fs::remove_file(&target)?;
            }
            Ok(())
        } else if meta.is_dir() {
            fs::remove_dir_all(&target)?;
            Ok(())
        } else {
            Err(GlobalSkillError::NotADirectory)
        }
    }
}

/// Source, harness (of those that travel as agents), plugin and lowercase name of a skill.
type SkillOwner<'a> = (SkillSource, Option<&'a str>, Option<String>, String);

/// Inputs for resolving skills on a turn (`read_for_turn_with_roots` / `prepare_turn_text`).
#[derive(Debug, Clone, Copy, Default)]
pub struct TurnSkillContext<'a> {
    /// Disabled global skill names (`HostSettings.disabled_global_skills`).
    pub disabled_global_skills: &'a [String],
    /// Disabled built-in skill names (`HostSettings.disabled_built_in_skills`).
    pub disabled_built_in_skills: &'a [String],
    /// Legacy ordered candidate skill directories (used when `discovered_roots` is empty).
    pub search_roots: &'a [PathBuf],
    /// Ordered roots with plugin and confinement metadata supersede `search_roots` when present.
    pub discovered_roots: &'a [DiscoveredSkillRoot],
    /// Confine workspace roots to canonical `cwd` even through symlinks.
    pub workspace_boundary: Option<&'a Path>,
    /// Check scope against the resolved frontmatter name or folder. `None` allows all.
    pub skill_scope: Option<&'a goat2_engine_api::SkillScope>,
}

/// Read only `HOME` on Unix or `USERPROFILE` on Windows.
pub fn default_home_dir() -> Option<PathBuf> {
    goat2_engine_api::home::home_dir()
}

pub fn directory_name(name: &str) -> Option<&str> {
    if !is_goat_skill_name(name) {
        return None;
    }
    let folder = &name[GOAT_SKILL_NAME_PREFIX.len()..];
    is_valid_skill_folder_name(folder).then_some(folder)
}

fn read_entries(root: &Path) -> Result<Vec<String>, io::Error> {
    let dir = match fs::read_dir(root) {
        Ok(dir) => dir,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut entries = Vec::new();
    for entry in dir {
        if entries.len() >= MAX_SCAN {
            break;
        }
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str() {
            entries.push(name.to_owned());
        }
    }
    Ok(entries)
}

/// Treat unavailable roots as empty and skip unreadable entries.
pub(crate) fn read_entries_lenient(root: &Path) -> Vec<String> {
    let Ok(dir) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for entry in dir {
        if entries.len() >= MAX_SCAN {
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        if let Some(name) = entry.file_name().to_str() {
            entries.push(name.to_owned());
        }
    }
    entries
}

fn escape_xml_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn read_in_full_notice(root: &str, names: &[&str]) -> String {
    let home = env_home_dir();
    let compressed_root = compress_path_with_home(root, home.as_deref());
    format!(
        "Read these skills in full from {compressed_root}/<name-without-goat-prefix>/SKILL.md: {}",
        names.join(", ")
    )
}

fn slice_utf16(text: &str, max_units: usize) -> (&str, bool) {
    let mut units = 0usize;
    for (idx, ch) in text.char_indices() {
        let w = ch.len_utf16();
        if units + w > max_units {
            return (&text[..idx], true);
        }
        units += w;
    }
    (text, false)
}

fn joined_utf16_len(blocks: &[String], extra: Option<&str>, notice: Option<&str>) -> usize {
    let mut count = 0usize;
    let mut total = 0usize;
    for block in blocks {
        if count > 0 {
            total += 2; // "\n\n"
        }
        total += block.encode_utf16().count();
        count += 1;
    }
    for part in [extra, notice].into_iter().flatten() {
        if count > 0 {
            total += 2;
        }
        total += part.encode_utf16().count();
        count += 1;
    }
    total
}

#[cfg(test)]
mod tests;
