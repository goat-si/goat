//! Finding the skills of one root: which folders and files count, by how its harness reads it.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use goat2_contracts::{SkillSource, is_valid_skill_folder_name};

use super::aside::is_hidden;
use super::disk::{is_safe_skill_file, read_skill_meta_nofollow};
use super::frontmatter::{SkillFrontmatter, parse_skill_frontmatter};
use super::safe_fs::is_external_skill_name;
use super::{DiscoveredSkillRoot, read_entries_lenient};

/// Folders between a root and a nested SKILL.md, the skill's own folder included.
const MAX_DEPTH: usize = 4;
/// Folders and files looked at in one root.
const MAX_WALK: usize = 2000;

/// How a harness reads a skill folder, beyond <root>/<skill>/SKILL.md.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SkillLayout {
    /// Skills may lie in folders of folders.
    pub nested: bool,
    /// <root>/<skill>.md with a description is a skill too.
    pub files: bool,
    /// The folder is one skill itself.
    pub single: bool,
}

impl SkillLayout {
    pub(super) const FLAT: Self = Self {
        nested: false,
        files: false,
        single: false,
    };
    pub(super) const SINGLE: Self = Self {
        single: true,
        ..Self::FLAT
    };
    pub(super) const NESTED: Self = Self {
        nested: true,
        ..Self::FLAT
    };
    pub(super) const FILES: Self = Self {
        nested: true,
        files: true,
        ..Self::FLAT
    };
}

/// Which skills of a root count. Names are lowercase.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SkillRules {
    pub(super) only: Option<BTreeSet<String>>,
    pub(super) except: BTreeSet<String>,
    /// Leave out what Aside hides.
    pub(super) aside: bool,
    /// Nothing whose real path goes through a folder of this name.
    pub(super) never_under: Option<&'static str>,
}

impl SkillRules {
    fn allow_path(&self, real: &Path) -> bool {
        self.never_under
            .is_none_or(|name| !real.components().any(|c| c.as_os_str() == name))
    }

    fn allow(&self, names: &[String], head: &str) -> bool {
        self.only
            .as_ref()
            .is_none_or(|only| names.iter().any(|n| only.contains(n)))
            && !names.iter().any(|n| self.except.contains(n))
            && !(self.aside && is_hidden(head))
    }
}

/// A root as a listing or a turn reads it: its path, the folder it must stay in, and what counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(super) struct RootKey {
    pub(super) path: PathBuf,
    pub(super) confinement: Option<PathBuf>,
    pub(super) layout: SkillLayout,
    pub(super) rules: SkillRules,
    /// GOAT's own folder, where names are strict.
    pub(super) goat: bool,
}

impl RootKey {
    pub(super) fn of(root: &DiscoveredSkillRoot) -> Self {
        Self {
            path: root.path.clone(),
            confinement: root.confinement_root.clone(),
            layout: root.layout,
            rules: root.rules.clone(),
            goat: root.source == SkillSource::Goat,
        }
    }

    /// The real path of the root, when it exists and lies inside its confinement folder.
    pub(super) fn real(&self) -> Option<PathBuf> {
        let real = fs::canonicalize(&self.path).ok()?;
        if !self.rules.allow_path(&real) {
            return None;
        }
        match &self.confinement {
            Some(boundary) => real
                .starts_with(fs::canonicalize(boundary).ok()?)
                .then_some(real),
            None => Some(real),
        }
    }

    fn is_skill_name(&self, name: &str) -> bool {
        if self.goat {
            is_valid_skill_folder_name(name)
        } else {
            is_external_skill_name(name)
        }
    }
}

/// One skill of a root, as read from disk.
#[derive(Debug)]
pub(super) struct ScannedSkill {
    /// Its folder's name, or its file's without .md.
    pub(super) folder: String,
    /// Its folder, or its file when it is one (see [super::disk::skill_file]).
    pub(super) dir: PathBuf,
    pub(super) realpath: String,
    pub(super) content_hash: String,
    pub(super) frontmatter: SkillFrontmatter,
}

impl ScannedSkill {
    /// The frontmatter name, when it can be typed after a $.
    pub(super) fn declared_name(&self) -> Option<&str> {
        match &self.frontmatter {
            SkillFrontmatter::Parsed {
                name: Some(name), ..
            } if is_valid_skill_folder_name(name) => Some(name),
            _ => None,
        }
    }
}

/// What a root holds, before any skill is read.
#[derive(Default)]
pub(super) struct Walk {
    /// Where skills may be: name and folder or file. The shallow ones come first.
    pub(super) skills: Vec<(String, PathBuf)>,
    /// The folders below the root that hold skills or more folders.
    pub(super) containers: Vec<PathBuf>,
    /// Everything whose change can change the skills.
    pub(super) seen: Vec<PathBuf>,
}

pub(super) fn walk(key: &RootKey) -> Walk {
    let mut out = Walk::default();
    let Some(real) = key.real() else {
        return out;
    };
    if key.layout.single {
        let name = key.path.file_name().and_then(|name| name.to_str());
        if let Some(name) = name.filter(|name| key.is_skill_name(name)) {
            out.skills.push((name.to_owned(), key.path.clone()));
        }
        out.seen.push(key.path.clone());
        return out;
    }
    // A link back to a parent is entered once.
    let mut entered = HashSet::from([real]);
    let mut waiting = VecDeque::from([(key.path.clone(), 1)]);
    while let Some((folder, depth)) = waiting.pop_front() {
        let mut names = read_entries_lenient(&folder);
        names.sort();
        for name in names {
            if out.seen.len() >= MAX_WALK {
                return out;
            }
            let path = folder.join(&name);
            if key.layout.files && depth == 1 && path.extension().is_some_and(|e| e == "md") {
                let stem = name.trim_end_matches(".md");
                if key.is_skill_name(stem) {
                    out.seen.push(path.clone());
                    out.skills.push((stem.to_owned(), path));
                }
                continue;
            }
            if !key.is_skill_name(&name) || name == "node_modules" {
                continue;
            }
            out.seen.push(path.clone());
            if path.join("SKILL.md").symlink_metadata().is_ok() {
                out.skills.push((name, path));
            } else if key.layout.nested
                && depth < MAX_DEPTH
                && let Ok(real) = fs::canonicalize(&path)
                && real.is_dir()
                && key.confinement.as_deref().is_none_or(|boundary| {
                    fs::canonicalize(boundary).is_ok_and(|b| real.starts_with(b))
                })
                && entered.insert(real)
            {
                out.containers.push(path.clone());
                waiting.push_back((path, depth + 1));
            }
        }
    }
    out
}

/// Reads one skill found by [walk], up to max_bytes. None when it is unsafe to read or does not
/// count.
pub(super) fn read_skill(
    key: &RootKey,
    folder: String,
    dir: PathBuf,
    max_bytes: usize,
) -> Option<ScannedSkill> {
    let confinement = key.confinement.as_deref();
    if !is_safe_skill_file(&dir, confinement) {
        return None;
    }
    let meta = read_skill_meta_nofollow(&dir, confinement, max_bytes).ok()?;
    if !key.rules.allow_path(Path::new(&meta.realpath)) {
        return None;
    }
    let skill = ScannedSkill {
        realpath: meta.realpath,
        content_hash: meta.content_hash,
        frontmatter: parse_skill_frontmatter(&meta.head_text),
        folder,
        dir,
    };
    // A README or a note beside skills has no description.
    let is_file = skill.dir.extension().is_some_and(|e| e == "md") && !skill.dir.is_dir();
    let described = matches!(
        &skill.frontmatter,
        SkillFrontmatter::Parsed {
            description: Some(_),
            ..
        }
    );
    if is_file && !described {
        return None;
    }
    let mut names = vec![skill.folder.to_lowercase()];
    names.extend(skill.declared_name().map(str::to_owned));
    if let Ok(below) = skill.dir.strip_prefix(&key.path) {
        names.push(below.to_string_lossy().replace('\\', "/").to_lowercase());
    }
    key.rules.allow(&names, &meta.head_text).then_some(skill)
}

/// What a typed name is to a skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NameMatch {
    /// The name the skill is listed by.
    Listed,
    /// Its folder's name, when it declares another.
    Folder,
}

impl ScannedSkill {
    fn matches(&self, token: &str) -> Option<NameMatch> {
        let listed = self.declared_name().unwrap_or(&self.folder);
        if listed.eq_ignore_ascii_case(token) {
            Some(NameMatch::Listed)
        } else {
            let folder = self.folder.eq_ignore_ascii_case(token);
            folder.then_some(NameMatch::Folder)
        }
    }
}

/// The skill of this root that $token names, in the order a listing has them: the first listed by the
/// name, else the first in a folder of the name.
pub(super) fn find_skill(
    key: &RootKey,
    token: &str,
    max_bytes: usize,
) -> Option<(NameMatch, ScannedSkill)> {
    if !key.is_skill_name(token) {
        return None;
    }
    key.real()?;
    let direct = || {
        let named = !key.layout.single && is_valid_skill_folder_name(token);
        named.then(|| read_skill(key, token.to_owned(), key.path.join(token), max_bytes))?
    };
    if key.goat {
        return direct().map(|skill| (NameMatch::Listed, skill));
    }
    let mut by_folder = None;
    for (folder, dir) in walk(key).skills {
        let skill = read_skill(key, folder, dir, max_bytes);
        match skill.and_then(|skill| Some((skill.matches(token)?, skill))) {
            Some(found) if found.0 == NameMatch::Listed => return Some(found),
            found => by_folder = by_folder.or(found),
        }
    }
    // A folder with more entries than a walk reads.
    by_folder.or_else(|| {
        let mut skill = direct()?;
        // Where the file system ignores case, the folder keeps the name it has.
        let name = Path::new(&skill.realpath).parent()?.file_name()?.to_str()?;
        if name.eq_ignore_ascii_case(token) {
            name.clone_into(&mut skill.folder);
        }
        Some((skill.matches(token)?, skill))
    })
}
