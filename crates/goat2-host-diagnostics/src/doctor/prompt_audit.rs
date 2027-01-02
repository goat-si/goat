//! `goat2 doctor prompt-audit`: what an agent session reads before its first message, by provider. This module adds up
//! and judges sizes. The CLI finds the files and skills (goat2-host-cli `cli/domains/doctor_audits.rs`). Sizes and
//! paths only, never content.
//!
//! The CLI's redaction blanks JSON values under a key that contains "token" or "session", so no key here does.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Area, Check, Status};

pub mod cleanup;
pub mod paths;
pub mod stale;

pub use cleanup::{
    CleanupLineChange, CleanupReport, FileCleanupPlan, PlannedCleanup, SkippedFinding,
    apply_cleanup, plan_cleanup,
};
pub use paths::is_confined_regular_file;
pub use stale::{
    AuditTarget, AuditedWorkspace, StaleFinding, StaleKind, audit_workspace_files,
    audit_workspace_with_hashes,
};

/// One file larger than this, or a chain of them, is worth a look. It is also what Codex reads of a project's
/// AGENTS.md files unless its config says otherwise.
pub const LARGE_FILES_BYTES: u64 = 32 * 1024;
/// Skills named in one listing.
const LARGEST_SKILLS: usize = 5;
/// Models read about four bytes of English or code as one token.
const BYTES_PER_TOKEN: u64 = 4;

/// The providers whose instruction files GOAT knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    Codex,
    Claude,
    Antigravity,
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::Codex, Self::Claude, Self::Antigravity];

    pub fn title(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Antigravity => "Antigravity",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
        }
    }

    /// Its profile in goat2-host-core's `prompt_budget.json`.
    fn profile(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude-code-mode",
            Self::Antigravity => "antigravity",
        }
    }
}

/// The part of `prompt_budget.json` this reads: the bytes GOAT's own prompt and tool list have, which that crate's
/// tests hold to the composed text.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GoatPrompt {
    pub profiles: BTreeMap<String, u64>,
    pub tools: BTreeMap<String, u64>,
}

impl GoatPrompt {
    /// The tools a session is given: code mode's `goat_run` goes to Claude Code only.
    fn tool_bytes(&self, provider: Provider) -> u64 {
        let given = |name: &str| name != "goat_run" || provider == Provider::Claude;
        let tools = self.tools.iter().filter(|(name, _)| given(name));
        tools.map(|(_, bytes)| bytes).sum()
    }
}

/// An instruction file sessions of `provider` read here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstructionFile {
    pub provider: Provider,
    /// From the project's folders, not the person's home.
    pub workspace: bool,
    pub path: String,
    pub bytes: u64,
}

/// A skill that is on: the name and description a CLI lists for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    /// Where it comes from: codex, claude, antigravity, agents, workspace, goat.
    pub sources: Vec<String>,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillGroup {
    pub source: String,
    pub count: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeSkill {
    pub name: String,
    pub bytes: u64,
}

/// What a session of one provider starts with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Start {
    pub provider: Provider,
    pub goat_bytes: u64,
    pub tool_bytes: u64,
    pub file_bytes: u64,
    /// The skills in the provider's own folders and plugins.
    pub skill_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptFootprint {
    pub cwd: String,
    pub starts: Vec<Start>,
    pub files: Vec<InstructionFile>,
    pub skills: Vec<SkillGroup>,
    pub largest_skills: Vec<LargeSkill>,
    pub skills_off: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_findings: Vec<StaleFinding>,
}

impl PromptFootprint {
    pub fn new(
        cwd: String,
        goat: &GoatPrompt,
        files: Vec<InstructionFile>,
        mut skills: Vec<Skill>,
        skills_off: usize,
    ) -> Self {
        let starts = Provider::ALL.map(|provider| {
            let goat_bytes = goat.profiles.get(provider.profile()).copied().unwrap_or(0);
            let tool_bytes = goat.tool_bytes(provider);
            let own = files.iter().filter(|file| file.provider == provider);
            let file_bytes = own.map(|file| file.bytes).sum();
            let listed = |skill: &&Skill| skill.sources.iter().any(|s| s == provider.id());
            let skill_bytes = skills.iter().filter(listed).map(|skill| skill.bytes).sum();
            Start {
                provider,
                goat_bytes,
                tool_bytes,
                file_bytes,
                skill_bytes,
                total_bytes: goat_bytes + tool_bytes + file_bytes + skill_bytes,
            }
        });
        let mut groups: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
        for skill in &skills {
            for source in &skill.sources {
                let group = groups.entry(source).or_default();
                group.0 += 1;
                group.1 += skill.bytes;
            }
        }
        let groups = groups
            .into_iter()
            .map(|(source, (count, bytes))| SkillGroup {
                source: source.to_owned(),
                count,
                bytes,
            })
            .collect();
        skills.sort_by(|a, b| (b.bytes, &a.name).cmp(&(a.bytes, &b.name)));
        skills.truncate(LARGEST_SKILLS);
        Self {
            cwd,
            starts: starts.into(),
            files,
            skills: groups,
            largest_skills: skills
                .into_iter()
                .map(|skill| LargeSkill {
                    name: skill.name,
                    bytes: skill.bytes,
                })
                .collect(),
            skills_off,
            stale_findings: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_stale_findings(mut self, stale_findings: Vec<StaleFinding>) -> Self {
        self.stale_findings = stale_findings;
        self
    }

    pub fn checks(&self) -> Vec<Check> {
        let check = |id: String, status, summary| Check::new(Area::Prompt, id, status, summary);
        let mut checks = Vec::new();
        for start in &self.starts {
            checks.push(check(
                format!("prompt.{}", start.provider.id()),
                Status::Ok,
                format!(
                    "{} starts with {}, about {} tokens: GOAT {}, its tools {}, instruction files {}, its own skills {}.",
                    start.provider.title(),
                    size(start.total_bytes),
                    start.total_bytes.div_ceil(BYTES_PER_TOKEN),
                    size(start.goat_bytes),
                    size(start.tool_bytes),
                    size(start.file_bytes),
                    size(start.skill_bytes),
                ),
            ));
        }
        checks.extend(self.large_files());
        checks.extend(self.stale_checks());
        let on: usize = self.skills.iter().map(|group| group.count).sum();
        if on > 0 {
            let groups: Vec<String> = self
                .skills
                .iter()
                .map(|group| format!("{} {} ({})", group.count, group.source, size(group.bytes)))
                .collect();
            checks.push(check(
                "prompt.skills".to_owned(),
                Status::Ok,
                format!(
                    "Names and descriptions of skills that are on: {}.",
                    groups.join(", ")
                ),
            ));
        }
        checks.push(check(
            "prompt.notCounted".to_owned(),
            Status::Skipped,
            "Not counted: each CLI's own system prompt, files an instruction file imports, and the memory, worktree and artifact notes GOAT adds to a thread.".to_owned(),
        ));
        checks
    }

    /// A warning per large file, and one for a provider whose files are only large together.
    fn large_files(&self) -> Vec<Check> {
        let warning = |id: String, summary| {
            Check::new(Area::Prompt, id, Status::Warn, summary).fix(
                "Keep what every task needs in it, and move the rest to files an agent opens when it needs them.",
            )
        };
        let mut readers: BTreeMap<&str, (u64, Vec<&'static str>)> = BTreeMap::new();
        for file in self.files.iter().filter(|f| f.bytes > LARGE_FILES_BYTES) {
            let entry = readers.entry(&file.path).or_default();
            entry.0 = file.bytes;
            entry.1.push(file.provider.title());
        }
        let mut checks: Vec<Check> = readers
            .into_iter()
            .map(|(path, (bytes, readers))| {
                let cut = if readers.contains(&Provider::Codex.title()) {
                    " Codex reads only the first 32 KiB of a project's files unless its config allows more."
                } else {
                    ""
                };
                warning(
                    "prompt.largeFile".to_owned(),
                    format!(
                        "{path} is {}, and every {} session here reads it.{cut}",
                        size(bytes),
                        readers.join(" and "),
                    ),
                )
            })
            .collect();
        for start in &self.starts {
            let mut own = self.files.iter().filter(|f| f.provider == start.provider);
            if start.file_bytes > LARGE_FILES_BYTES && own.all(|f| f.bytes <= LARGE_FILES_BYTES) {
                checks.push(warning(
                    format!("prompt.{}.files", start.provider.id()),
                    format!(
                        "The instruction files of a {} session here are {} together.",
                        start.provider.title(),
                        size(start.file_bytes)
                    ),
                ));
            }
        }
        checks
    }

    fn stale_checks(&self) -> Vec<Check> {
        self.stale_findings
            .iter()
            .map(|finding| {
                Check::new(
                    Area::Prompt,
                    finding.kind.check_id(),
                    Status::Warn,
                    format!("{}:{}: {}", finding.file, finding.line, finding.detail),
                )
                .fix(finding.suggested_fix.clone())
            })
            .collect()
    }

    /// The files and the largest skills for a person, below the report.
    pub fn details(&self) -> String {
        let mut lines = vec![format!("Instruction files in {}", self.cwd)];
        for file in &self.files {
            lines.push(format!(
                "  {:>9}  {} ({})",
                size(file.bytes),
                file.path,
                file.provider.title()
            ));
        }
        if self.files.is_empty() {
            lines.push("  none".to_owned());
        }
        if !self.largest_skills.is_empty() {
            lines.push(String::new());
            lines.push("Longest skill names and descriptions".to_owned());
            for skill in &self.largest_skills {
                lines.push(format!("  {:>9}  {}", size(skill.bytes), skill.name));
            }
        }
        if !self.stale_findings.is_empty() {
            lines.push(String::new());
            lines.push("Stale instruction lines".to_owned());
            for finding in &self.stale_findings {
                lines.push(format!(
                    "  {}:{}  [{}] {}",
                    finding.file,
                    finding.line,
                    finding.kind.label(),
                    finding.detail
                ));
            }
            if self.stale_findings.iter().any(|f| f.auto_removable) {
                lines.push(String::new());
                lines.push(
                    "Preview safe cleanup with `goat2 doctor prompt-audit --dry-run` or apply with `--apply`."
                        .to_owned(),
                );
            }
        }
        lines.join("\n")
    }
}

pub(crate) fn size(bytes: u64) -> String {
    if bytes < 1_000 {
        format!("{bytes} B")
    } else {
        format!("{}.{} KB", bytes / 1_000, bytes % 1_000 / 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goat() -> GoatPrompt {
        serde_json::from_str(
            r#"{"profiles": {"minimal": 1, "codex": 5000, "claude-code-mode": 5500, "antigravity": 5300, "bot": 9},
                "tools": {"goat_call": 400, "goat_screen_run": 1600, "goat_run": 1500}, "computerUseCoreMax": 7}"#,
        )
        .unwrap()
    }

    fn file(provider: Provider, path: &str, bytes: u64) -> InstructionFile {
        InstructionFile {
            provider,
            workspace: true,
            path: path.into(),
            bytes,
        }
    }

    fn skill(name: &str, sources: &[&str], bytes: u64) -> Skill {
        Skill {
            name: name.into(),
            sources: sources.iter().map(|&s| s.to_owned()).collect(),
            bytes,
        }
    }

    #[test]
    fn each_provider_pays_for_its_own_files_skills_and_tools() {
        let footprint = PromptFootprint::new(
            "~/work".into(),
            &goat(),
            vec![
                file(Provider::Codex, "AGENTS.md", 1_000),
                file(Provider::Claude, "CLAUDE.md", 300),
            ],
            vec![
                skill("a", &["codex"], 10),
                skill("b", &["claude", "codex"], 20),
                skill("c", &["agents"], 40),
            ],
            2,
        );
        let totals: Vec<_> = footprint
            .starts
            .iter()
            .map(|s| (s.tool_bytes, s.file_bytes, s.skill_bytes, s.total_bytes))
            .collect();
        assert_eq!(
            totals,
            [
                (2_000, 1_000, 30, 8_030),
                (3_500, 300, 20, 9_320),
                (2_000, 0, 0, 7_300)
            ]
        );
        assert_eq!(footprint.largest_skills[0].name, "c");
        let codex = &footprint.checks()[0];
        assert_eq!(
            codex.summary,
            "Codex starts with 8.0 KB, about 2008 tokens: GOAT 5.0 KB, its tools 2.0 KB, instruction files 1.0 KB, its own skills 30 B."
        );
        assert!(footprint.checks().iter().all(|c| c.status <= Status::Ok));
    }

    #[test]
    fn a_large_file_is_named_once_with_everyone_who_reads_it() {
        let large = LARGE_FILES_BYTES + 1;
        let checks = |files| {
            let footprint = PromptFootprint::new(".".into(), &goat(), files, Vec::new(), 0);
            let warnings = footprint
                .checks()
                .into_iter()
                .filter(|c| c.status == Status::Warn);
            warnings.collect::<Vec<_>>()
        };
        let warned = checks(vec![
            file(Provider::Codex, "AGENTS.md", large),
            file(Provider::Antigravity, "AGENTS.md", large),
        ]);
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(
            warned[0]
                .summary
                .contains("every Codex and Antigravity session")
        );
        assert!(warned[0].summary.contains("only the first 32 KiB"));
        assert!(warned[0].fix.is_some());
        let claude = checks(vec![file(Provider::Claude, "CLAUDE.md", large)]);
        assert!(!claude[0].summary.contains("32 KiB"), "{claude:?}");
        assert_eq!(
            checks(vec![file(Provider::Codex, "AGENTS.md", large - 1)]),
            []
        );
        let together = checks(vec![
            file(Provider::Codex, "AGENTS.md", 20_000),
            file(Provider::Codex, "a/AGENTS.md", 20_000),
        ]);
        assert_eq!(together.len(), 1);
        assert!(together[0].summary.contains("40.0 KB together"));
    }
}
