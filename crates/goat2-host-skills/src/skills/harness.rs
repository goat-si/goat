//! The harnesses whose skills GOAT reads: how a driver names one, and where its folders are on this
//! machine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use goat2_contracts::SkillSource;

use super::roots::DiscoveredSkillRoot;
use super::scan::SkillLayout;
use super::{aside, default_home_dir, workspace};

/// The harness a thread runs on: the source its skills travel as, and its own identifier when it has
/// one. Several harnesses share [SkillSource::Agents].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveHarness {
    pub source: SkillSource,
    pub harness_id: Option<&'static str>,
}

/// Every harness with folders of its own, in the order their skills are searched after the thread's
/// own harness and the shared ~/.agents/skills. The first three come before the shared folder when no
/// harness is active.
pub(super) const HARNESS_ORDER: &[&str] = &[
    "antigravity",
    "codex",
    "claude",
    "aside",
    "grok",
    "opencode",
    "pi",
    "omo",
    "fx",
    "devin",
    "copilot",
    "omp",
    "kimi",
    "cursor",
];

/// The source a harness' skills travel as. One without its own [SkillSource] is sent as agents with
/// its identifier beside it, which older clients still read.
pub(crate) fn source_of(harness_id: &str) -> SkillSource {
    match harness_id {
        "antigravity" => SkillSource::Antigravity,
        "codex" => SkillSource::Codex,
        "claude" => SkillSource::Claude,
        _ => SkillSource::Agents,
    }
}

/// The harness identifier of a driver, or of one ACP registry agent as acpRegistry:<agentId>. None
/// when the driver names no single harness.
pub fn harness_id_for_driver(driver: &str) -> Option<&'static str> {
    if let Some((registry, agent)) = driver.split_once(':') {
        if !matches!(registry, "acpRegistry" | "acp-registry" | "acp_registry") {
            return None;
        }
        return match agent {
            "devin" => Some("devin"),
            "copilot" | "github-copilot" | "github-copilot-cli" => Some("copilot"),
            "omp" => Some("omp"),
            "kimi" | "kimi-cli" | "kimi-code" => Some("kimi"),
            _ => None,
        };
    }
    Some(match driver {
        "antigravity" | "gemini" => "antigravity",
        "codex" => "codex",
        "claude" | "claudeAgent" | "claude-code" | "claude_code" => "claude",
        "aside" => "aside",
        "grok" => "grok",
        "opencode" | "opencode2" => "opencode",
        "pi" => "pi",
        "omo" => "omo",
        "mhc" => "mhc",
        "muse" => "muse",
        "fx" => "fx",
        _ => return None,
    })
}

/// The harness of a driver, for [super::discover_skill_roots_for_driver]. None for an unknown one.
pub fn skill_source_for_driver(driver: &str) -> Option<ActiveHarness> {
    let harness_id = harness_id_for_driver(driver);
    let registry = driver.split(':').next().unwrap_or(driver);
    let source = match (harness_id, registry) {
        (Some(id), _) => source_of(id),
        (None, "acpRegistry" | "acp-registry" | "acp_registry" | "acp") => SkillSource::Agents,
        _ => return None,
    };
    Some(ActiveHarness { source, harness_id })
}

/// The variables that move a harness' folder. No other variable is read.
const MOVES: &[&str] = &[
    "ASIDE_HOME",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "COPILOT_HOME",
    "GEMINI_HOME",
    "GROK_HOME",
    "KIMI_CODE_HOME",
    "OMO_CODING_AGENT_DIR",
    "OMO_HOME",
    "OPENCODE_CONFIG_DIR",
    "PI_CODING_AGENT_DIR",
    "ProgramData",
    "ProgramFiles",
    "SENPI_CODING_AGENT_DIR",
    "XDG_CONFIG_HOME",
];

/// Whether a variable of this name moves a harness' folder.
pub fn moves_home(name: &str) -> bool {
    let mut names = MOVES.iter();
    names.any(|moves| goat2_engine_api::process::env_name_matches(name, moves))
}

/// Where harnesses keep their files for one home folder.
pub(crate) struct Places {
    pub(crate) home: PathBuf,
    moved: BTreeMap<&'static str, PathBuf>,
    /// Configured Aside account selector (e.g. `ASIDE_ACCOUNT` or `asideAccount` setting).
    aside_account: aside::ConfiguredAccount,
    /// The operating system whose machine-wide folders count, None to leave them out.
    system: Option<&'static str>,
}

impl Places {
    /// This process' variables and the machine-wide folders belong to its own home only, so another
    /// home (a test's) sees its own files and nothing else.
    pub(crate) fn of(home: &Path) -> Self {
        if default_home_dir().as_deref() != Some(home) {
            return Self::with(home, |_| None, None);
        }
        let read = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let mut places = Self::with(home, read, Some(std::env::consts::OS));
        if let Some(account) = std::env::var("ASIDE_ACCOUNT")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        {
            places.aside_account = aside::ConfiguredAccount::Selected(account);
        }
        places
    }

    pub(super) fn with(
        home: &Path,
        read: impl Fn(&str) -> Option<PathBuf>,
        system: Option<&'static str>,
    ) -> Self {
        let moved = MOVES.iter().filter_map(|name| {
            let path = read(name)?;
            let path = match path.strip_prefix("~") {
                Ok(rest) => home.join(rest),
                Err(_) => path,
            };
            // A relative one would follow whatever folder the host runs in.
            path.is_absolute().then_some((*name, path))
        });
        Self {
            home: home.to_path_buf(),
            moved: moved.collect(),
            aside_account: aside::ConfiguredAccount::Unset,
            system,
        }
    }

    pub(super) fn set_aside_account(&mut self, account: aside::ConfiguredAccount) {
        self.aside_account = account;
    }

    pub(super) fn aside_account(&self) -> &aside::ConfiguredAccount {
        &self.aside_account
    }

    fn moved(&self, name: &str) -> Option<PathBuf> {
        self.moved.get(name).cloned()
    }

    fn dir(&self, name: &str, default: &str) -> PathBuf {
        self.moved(name).unwrap_or_else(|| self.home.join(default))
    }

    pub(crate) fn gemini(&self) -> PathBuf {
        self.dir("GEMINI_HOME", ".gemini")
    }

    pub(crate) fn codex(&self) -> PathBuf {
        self.dir("CODEX_HOME", ".codex")
    }

    pub(crate) fn claude(&self) -> PathBuf {
        self.dir("CLAUDE_CONFIG_DIR", ".claude")
    }

    pub(super) fn aside(&self) -> PathBuf {
        self.dir("ASIDE_HOME", ".aside")
    }

    pub(crate) fn grok(&self) -> PathBuf {
        self.dir("GROK_HOME", ".grok")
    }

    pub(crate) fn pi(&self) -> PathBuf {
        self.dir("PI_CODING_AGENT_DIR", ".pi/agent")
    }

    pub(crate) fn copilot(&self) -> PathBuf {
        self.dir("COPILOT_HOME", ".copilot")
    }

    pub(crate) fn kimi(&self) -> PathBuf {
        self.dir("KIMI_CODE_HOME", ".kimi-code")
    }

    pub(crate) fn omo(&self) -> PathBuf {
        self.moved("OMO_CODING_AGENT_DIR")
            .or_else(|| self.moved("SENPI_CODING_AGENT_DIR"))
            .unwrap_or_else(|| self.dir("OMO_HOME", ".omo").join("agent"))
    }

    /// OpenCode reads all of them.
    pub(crate) fn opencode(&self) -> Vec<PathBuf> {
        let mut dirs = vec![
            self.dir("XDG_CONFIG_HOME", ".config").join("opencode"),
            self.home.join(".opencode"),
        ];
        dirs.extend(self.moved("OPENCODE_CONFIG_DIR"));
        dirs
    }

    /// The folder an administrator puts Codex skills in.
    fn codex_admin(&self) -> Option<PathBuf> {
        Some(match self.system? {
            "windows" => self
                .moved("ProgramData")?
                .join("OpenAI")
                .join("Codex")
                .join("skills"),
            _ => PathBuf::from("/etc/codex/skills"),
        })
    }

    /// The folder an administrator puts Claude Code skills in.
    fn claude_managed(&self) -> Option<PathBuf> {
        let base = match self.system? {
            "windows" => self.moved("ProgramFiles")?.join("ClaudeCode"),
            "macos" => PathBuf::from("/Library/Application Support/ClaudeCode"),
            _ => PathBuf::from("/etc/claude-code"),
        };
        Some(base.join(".claude").join("skills"))
    }
}

/// The folders of one harness for all projects, without its plugins.
pub(super) fn home_roots(harness_id: &'static str, places: &Places) -> Vec<DiscoveredSkillRoot> {
    let (flat, nested, files) = (SkillLayout::FLAT, SkillLayout::NESTED, SkillLayout::FILES);
    let home = &places.home;
    let mut folders: Vec<(PathBuf, SkillLayout)> = Vec::new();
    match harness_id {
        "antigravity" => {
            let gemini = places.gemini();
            folders.push((gemini.join("config/skills"), flat));
            folders.push((gemini.join("antigravity-cli/skills"), flat));
        }
        "codex" => {
            let skills = places.codex().join("skills");
            folders.push((skills.clone(), nested));
            folders.push((skills.join(".system"), flat));
            folders.extend(places.codex_admin().map(|dir| (dir, nested)));
        }
        "claude" => {
            folders.extend(places.claude_managed().map(|dir| (dir, flat)));
            folders.push((places.claude().join("skills"), flat));
        }
        "aside" => return aside::roots(&places.aside(), places.aside_account()),
        "grok" => folders.push((places.grok().join("skills"), flat)),
        "opencode" => {
            for dir in places.opencode() {
                folders.push((dir.join("skill"), nested));
                folders.push((dir.join("skills"), nested));
            }
        }
        "pi" => folders.push((places.pi().join("skills"), files)),
        "omo" => folders.push((places.omo().join("skills"), files)),
        "fx" => folders.push((home.join(".fx/skills"), flat)),
        "devin" => {
            folders.push((home.join(".config/devin/skills"), flat));
            folders.push((home.join(".config/cognition/skills"), flat));
        }
        "copilot" => folders.push((places.copilot().join("skills"), flat)),
        "omp" => folders.push((home.join(".omp/agent/skills"), flat)),
        "kimi" => folders.push((places.kimi().join("skills"), flat)),
        "cursor" => folders.push((home.join(".cursor/skills"), flat)),
        _ => {}
    }
    let mut roots: Vec<_> = folders
        .into_iter()
        .map(|(path, layout)| {
            let mut root = DiscoveredSkillRoot::new(path, source_of(harness_id));
            root.harness_id = Some(harness_id);
            root.layout = layout;
            // A link in ~/.cursor/skills may not bring in the ones Cursor ships.
            root.rules.never_under = (harness_id == "cursor").then_some("skills-cursor");
            root
        })
        .collect();
    if harness_id == "antigravity" {
        roots.extend(workspace::registered_by_person(&places.gemini(), home));
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders(harness: &'static str, places: &Places) -> Vec<PathBuf> {
        home_roots(harness, places)
            .into_iter()
            .map(|r| r.path)
            .collect()
    }

    #[test]
    fn a_variable_moves_a_harness_and_a_relative_one_does_not() {
        let home = std::env::temp_dir().join("person");
        let other = std::env::temp_dir().join("moved");
        for (name, harness, below) in [
            ("GEMINI_HOME", "antigravity", "config/skills"),
            ("CODEX_HOME", "codex", "skills"),
            ("CLAUDE_CONFIG_DIR", "claude", "skills"),
            ("GROK_HOME", "grok", "skills"),
            ("XDG_CONFIG_HOME", "opencode", "opencode/skills"),
            ("OPENCODE_CONFIG_DIR", "opencode", "skills"),
            ("PI_CODING_AGENT_DIR", "pi", "skills"),
            ("OMO_CODING_AGENT_DIR", "omo", "skills"),
            ("SENPI_CODING_AGENT_DIR", "omo", "skills"),
            ("OMO_HOME", "omo", "agent/skills"),
            ("COPILOT_HOME", "copilot", "skills"),
            ("KIMI_CODE_HOME", "kimi", "skills"),
        ] {
            let with = |value: PathBuf| {
                let read = |asked: &str| (asked == name).then(|| value.clone());
                folders(harness, &Places::with(&home, read, None))
            };
            assert!(with(other.clone()).contains(&other.join(below)), "{name}");
            assert!(
                with("~/x".into()).contains(&home.join("x").join(below)),
                "{name}"
            );
            let unmoved = folders(harness, &Places::with(&home, |_| None, None));
            assert_eq!(with("relative".into()), unmoved, "{name}");
        }
    }

    #[test]
    fn administrators_have_a_folder_on_each_system() {
        let home = Path::new("/home/person");
        let read = |name: &str| match name {
            "ProgramData" => Some(PathBuf::from("/pd")),
            "ProgramFiles" => Some(PathBuf::from("/pf")),
            _ => None,
        };
        for (system, codex, claude) in [
            (
                "linux",
                "/etc/codex/skills",
                "/etc/claude-code/.claude/skills",
            ),
            (
                "macos",
                "/etc/codex/skills",
                "/Library/Application Support/ClaudeCode/.claude/skills",
            ),
            (
                "windows",
                "/pd/OpenAI/Codex/skills",
                "/pf/ClaudeCode/.claude/skills",
            ),
        ] {
            let places = Places::with(home, read, Some(system));
            assert!(
                folders("codex", &places).contains(&PathBuf::from(codex)),
                "{system}"
            );
            assert!(
                folders("claude", &places).contains(&PathBuf::from(claude)),
                "{system}"
            );
        }
        let elsewhere = Places::of(home);
        assert!(!folders("codex", &elsewhere).contains(&PathBuf::from("/etc/codex/skills")));
    }

    #[test]
    fn registry_agents_are_told_apart_and_unknown_ones_stay_shared() {
        assert_eq!(harness_id_for_driver("acpRegistry:omp"), Some("omp"));
        let some = skill_source_for_driver("acpRegistry:some-agent").unwrap();
        assert_eq!((some.source, some.harness_id), (SkillSource::Agents, None));
        assert_eq!(skill_source_for_driver("other:omp"), None);
    }
}
