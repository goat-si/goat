//! `goat2 doctor prompt-audit [--cwd <path>] [--dry-run | --apply]`:
//! reports startup prompt footprint, scans workspace instruction files (`AGENTS.md`, `CLAUDE.md`,
//! `GEMINI.md`, and overrides) for stale lines, and optionally previews or atomically applies safe
//! cleanup via `durable_fs`.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use goat2_contracts::{GlobalSkillEntry, SkillSource};
use goat2_host_diagnostics::doctor::prompt_audit::{
    AuditTarget, CleanupReport, GoatPrompt, InstructionFile, PromptFootprint, Provider, Skill,
    apply_cleanup, audit_workspace_with_hashes, is_confined_regular_file, plan_cleanup,
};
use goat2_host_diagnostics::doctor::{Report, Status};
use goat2_host_skills::{GlobalSkills, SkillListOptions};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cli::args::PromptAuditMode;
use crate::cli::{CliOutcome, EXIT_ERROR};

/// GOAT's own prompt per kind of session. The tests of goat2-host-core hold it to the composed text.
const GOAT_PROMPT: &str = include_str!("../../../../goat2-host-core/src/core/prompt_budget.json");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptAuditRunMode {
    Audit,
    DryRun,
    Apply { plan_hash: Option<String> },
}

impl From<PromptAuditMode> for PromptAuditRunMode {
    fn from(mode: PromptAuditMode) -> Self {
        match mode {
            PromptAuditMode::DryRun => Self::DryRun,
            PromptAuditMode::Apply { plan_hash } => Self::Apply { plan_hash },
        }
    }
}

#[derive(Serialize, Deserialize)]
struct PromptAuditPayload {
    #[serde(flatten)]
    report: Report,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt: Option<PromptFootprint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cleanup: Option<CleanupReport>,
}

struct PromptPlaces {
    data_dir: PathBuf,
    cwd: PathBuf,
    home: PathBuf,
    codex: PathBuf,
    claude: PathBuf,
}

impl PromptPlaces {
    fn new(
        data_dir: &Path,
        cwd: Option<&Path>,
        home: PathBuf,
        var: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, String> {
        let cwd = cwd.map_or_else(std::env::current_dir, |path| Ok(path.to_path_buf()));
        let cwd = cwd.and_then(|path| path.canonicalize());
        let cwd = cwd.ok().filter(|path| path.is_dir());
        let moved = |name, usual: &str| {
            let set = var(name).filter(|value| !value.is_empty());
            set.map_or_else(|| home.join(usual), PathBuf::from)
        };
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            cwd: cwd.ok_or("--cwd is not a folder that can be read")?,
            codex: moved("CODEX_HOME", ".codex"),
            claude: moved("CLAUDE_CONFIG_DIR", ".claude"),
            home,
        })
    }

    fn project(&self) -> Vec<&Path> {
        let up: Vec<&Path> = self.cwd.ancestors().collect();
        let root = up.iter().position(|dir| dir.join(".git").exists());
        up[..=root.unwrap_or(0)].iter().rev().copied().collect()
    }
}

/// Runs `goat2 doctor prompt-audit` in read-only audit, dry-run preview, or `--apply` mode.
pub async fn execute(data_dir: &Path, cwd: Option<&Path>, mode: PromptAuditRunMode) -> CliOutcome {
    let Some(home) = goat2_engine_api::home::home_dir() else {
        return CliOutcome::error("doctor_failed", "this account has no home folder");
    };
    let places = match PromptPlaces::new(data_dir, cwd, home, &|name| std::env::var_os(name)) {
        Ok(places) => places,
        Err(problem) => return CliOutcome::error("invalid_arguments", problem),
    };
    let ran = tokio::task::spawn_blocking(move || run_prompt_audit(&places, mode));
    match ran.await {
        Ok(Ok(payload)) => outcome_of(payload.report.health, &payload),
        Ok(Err(e)) => CliOutcome::error("doctor_failed", e),
        Err(e) => CliOutcome::error("doctor_failed", format!("the audit stopped: {e}")),
    }
}

/// Human output for `goat2 doctor prompt-audit` (including legacy payloads without cleanup fields).
pub(crate) fn render_human(value: &Value) -> Option<String> {
    let payload: PromptAuditPayload = serde_json::from_value(value.clone()).ok()?;
    let prompt = payload.prompt.as_ref()?;
    let mut sections = vec![payload.report.render(), prompt.details()];
    if let Some(cleanup) = &payload.cleanup {
        sections.push(cleanup.render_details());
    }
    Some(sections.join("\n\n"))
}

fn run_prompt_audit(
    places: &PromptPlaces,
    mode: PromptAuditRunMode,
) -> Result<PromptAuditPayload, String> {
    let goat: GoatPrompt = serde_json::from_str(GOAT_PROMPT).map_err(|e| e.to_string())?;
    let settings = goat2_host_kit::settings::SettingsStore::open(&places.data_dir).get();
    let listed = GlobalSkills::for_data_dir(&places.data_dir).list_unified(&SkillListOptions {
        disabled_global_skills: &settings.disabled_global_skills,
        disabled_built_in_skills: &settings.disabled_built_in_skills,
        cwd: Some(&places.cwd),
        home_dir: Some(&places.home),
        include_built_in: false,
    });
    let (on, off): (Vec<_>, Vec<_>) = listed
        .skills
        .iter()
        .partition(|skill| skill.enabled && skill.user_invocation_only != Some(true));
    let skills: Vec<Skill> = on.into_iter().map(skill).collect();
    let skills_off = off.len();

    let project_dirs = places.project();
    let project_root = project_dirs.first().copied();
    let (mut files, mut targets) = discover_files(places, &project_dirs, project_root);
    let mut audited = audit_workspace_with_hashes(&places.cwd, project_root, &targets);

    let cleanup = match mode {
        PromptAuditRunMode::Audit => None,
        PromptAuditRunMode::DryRun => Some(plan_cleanup(&targets, &audited)?.report),
        PromptAuditRunMode::Apply { plan_hash } => {
            let applied = apply_cleanup(&targets, &audited, plan_hash.as_deref())?;
            if applied.files_modified > 0 {
                let refreshed = discover_files(places, &project_dirs, project_root);
                files = refreshed.0;
                targets = refreshed.1;
                audited = audit_workspace_with_hashes(&places.cwd, project_root, &targets);
            }
            Some(applied)
        }
    };

    let prompt = PromptFootprint::new(shown(&places.cwd), &goat, files, skills, skills_off)
        .with_stale_findings(audited.findings);
    let version = goat2_host_kit::build_info::version();
    let report = Report::new(version, shown(&places.data_dir), prompt.checks());
    Ok(PromptAuditPayload {
        report,
        prompt: Some(prompt),
        cleanup,
    })
}

fn skill(entry: &GlobalSkillEntry) -> Skill {
    let name = entry.slug.as_ref().unwrap_or(&entry.name);
    let description = entry.description.as_deref().unwrap_or_default();
    let sources = entry.source.iter().chain(entry.also_in.iter().flatten());
    Skill {
        name: name.clone(),
        sources: sources
            .map(|s| SkillSource::as_str(*s).to_owned())
            .collect(),
        bytes: (name.len() + description.len()) as u64,
    }
}

fn discover_files(
    places: &PromptPlaces,
    project_dirs: &[&Path],
    project_root: Option<&Path>,
) -> (Vec<InstructionFile>, Vec<AuditTarget>) {
    const CODEX: &[&[&str]] = &[&["AGENTS.override.md", "AGENTS.md"]];
    const CLAUDE: &[&[&str]] = &[&["CLAUDE.md"], &[".claude/CLAUDE.md"], &["CLAUDE.local.md"]];
    const ANTIGRAVITY: &[&[&str]] = &[&["GEMINI.md"], &["AGENTS.md"]];
    let gemini = places.home.join(".gemini");
    let mut above: Vec<&Path> = places.cwd.ancestors().collect();
    above.retain(|dir| dir.parent().is_some());
    above.reverse();

    let project_dir_set: HashSet<PathBuf> = project_dirs
        .iter()
        .filter_map(|dir| dir.canonicalize().ok())
        .collect();

    let mut files = Vec::new();
    let mut targets = Vec::new();
    let mut seen_targets: HashSet<PathBuf> = HashSet::new();

    for (provider, user, in_user, folders, in_folder) in [
        (
            Provider::Codex,
            &places.codex,
            CODEX,
            project_dirs.to_vec(),
            CODEX,
        ),
        (
            Provider::Claude,
            &places.claude,
            &CLAUDE[..1],
            above,
            CLAUDE,
        ),
        (
            Provider::Antigravity,
            &gemini,
            ANTIGRAVITY,
            project_dirs.to_vec(),
            ANTIGRAVITY,
        ),
    ] {
        let mut seen = HashSet::new();
        let mut add = |dir: &Path, forms: &[&[&str]], workspace: bool| {
            let in_project = workspace
                && dir
                    .canonicalize()
                    .ok()
                    .is_some_and(|canon| project_dir_set.contains(&canon));
            for names in forms {
                let found = names.iter().find_map(|name| {
                    let path = dir.join(name);
                    let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
                    Some((path, meta.len()))
                });
                let Some((path, bytes)) = found else {
                    continue;
                };
                let canonical = path.canonicalize().ok();
                if !seen.insert(canonical.clone()) {
                    continue;
                }
                files.push(InstructionFile {
                    provider,
                    workspace,
                    path: shown(&path),
                    bytes,
                });
                let confining_root = project_root.unwrap_or(&places.cwd);
                if in_project
                    && is_confined_regular_file(confining_root, &path)
                    && seen_targets.insert(canonical.unwrap_or_else(|| path.clone()))
                {
                    let display_path = relative_display(&path, project_root, &places.cwd);
                    targets.push(AuditTarget {
                        root: confining_root.to_path_buf(),
                        path,
                        display_path,
                    });
                }
            }
        };
        add(user, in_user, false);
        for dir in folders {
            add(dir, in_folder, true);
        }
    }
    targets.sort_by(|a, b| a.display_path.cmp(&b.display_path));
    (files, targets)
}

fn relative_display(path: &Path, project_root: Option<&Path>, cwd: &Path) -> String {
    let base = project_root.unwrap_or(cwd);
    if let Ok(rel) = path.strip_prefix(base) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    shown(path)
}

fn outcome_of(health: Status, payload: &impl Serialize) -> CliOutcome {
    let failed = health == Status::Fail;
    match serde_json::to_value(payload) {
        Ok(value) if failed => CliOutcome::Exited {
            exit_code: EXIT_ERROR,
            payload: value,
        },
        Ok(value) => CliOutcome::Applied(value),
        Err(e) => CliOutcome::error("doctor_failed", e.to_string()),
    }
}

fn shown(path: &Path) -> String {
    let homes: Vec<String> = goat2_engine_api::home::home_dir()
        .map(|home| home.display().to_string())
        .into_iter()
        .collect();
    crate::providers::cli_scan::redact_home(&path.display().to_string(), &homes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::args::{CliCommand, DoctorAudit, DoctorCommand, parse};
    use crate::cli::output::format_outcome;

    fn make_places(dir: &Path) -> PromptPlaces {
        for sub in ["home", "data", "work"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let canon = dir.canonicalize().unwrap();
        PromptPlaces::new(
            &canon.join("data"),
            Some(&canon.join("work")),
            canon.join("home"),
            &|_| None,
        )
        .unwrap()
    }

    #[test]
    fn issue_7395_audit_dry_run_and_apply_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let places = make_places(dir.path());
        let agents_path = places.cwd.join("AGENTS.md");
        let original = "# Rules\n\
            - Run `scripts/check-old.sh` before every commit.\n\
            - Always squash merge.\n\
            - Read docs/setup-2024.md first.\n\
            - Never squash merge; use merge commits.\n\
            - Run `scripts/check-old.sh` before every commit.\n";
        std::fs::write(&agents_path, original).unwrap();

        let audit = run_prompt_audit(&places, PromptAuditRunMode::Audit).unwrap();
        assert_eq!(audit.report.health, Status::Warn);
        let findings = &audit.prompt.as_ref().unwrap().stale_findings;
        assert_eq!(findings.len(), 4, "{findings:?}");
        assert!(audit.cleanup.is_none());

        let cmd = CliCommand::Doctor(DoctorCommand::Audit {
            audit: DoctorAudit::Prompt,
            cwd: None,
        });
        let outcome = outcome_of(audit.report.health, &audit);
        let json_out = format_outcome(&outcome, Some(&cmd), true).stdout;
        let human_out = format_outcome(&outcome, Some(&cmd), false).stdout;
        assert!(!json_out.contains("[REDACTED]"), "{json_out}");
        assert!(human_out.contains("scripts/check-old.sh"), "{human_out}");
        assert!(human_out.contains("docs/setup-2024.md"), "{human_out}");
        assert!(human_out.contains("Contradicts line 3"), "{human_out}");
        assert!(human_out.contains("Duplicate rule line"), "{human_out}");
        assert!(!human_out.contains("No problems found."), "{human_out}");

        // Ordinary audit never prints arbitrary instruction content in contradiction/duplicate notes.
        let secret_dir = tempfile::tempdir().unwrap();
        let secret_places = make_places(secret_dir.path());
        std::fs::write(
            secret_places.cwd.join("AGENTS.md"),
            "- Always pass hunter2.\n- Never pass hunter2.\n- Always pass hunter2.\n",
        )
        .unwrap();
        let secret_audit = run_prompt_audit(&secret_places, PromptAuditRunMode::Audit).unwrap();
        let secret_outcome = outcome_of(secret_audit.report.health, &secret_audit);
        let secret_json = format_outcome(&secret_outcome, Some(&cmd), true).stdout;
        let secret_human = format_outcome(&secret_outcome, Some(&cmd), false).stdout;
        assert!(
            !secret_json.contains("hunter2") && !secret_human.contains("hunter2"),
            "ordinary audit leaked instruction content: {secret_json}\n{secret_human}"
        );

        // Dry-run previews diff without modifying file.
        let dry = run_prompt_audit(&places, PromptAuditRunMode::DryRun).unwrap();
        let dry_cleanup = dry.cleanup.as_ref().unwrap();
        assert!(dry_cleanup.dry_run && !dry_cleanup.applied);
        assert_eq!(dry_cleanup.lines_removed, 3);
        assert_eq!(dry_cleanup.skipped.len(), 1);
        assert_eq!(std::fs::read_to_string(&agents_path).unwrap(), original);

        // Apply bound to preview plan hash removes only unambiguous stale/duplicate lines.
        let applied = run_prompt_audit(
            &places,
            PromptAuditRunMode::Apply {
                plan_hash: Some(dry_cleanup.plan_hash.clone()),
            },
        )
        .unwrap();
        let applied_cleanup = applied.cleanup.as_ref().unwrap();
        assert!(applied_cleanup.applied && !applied_cleanup.dry_run);
        assert_eq!(applied_cleanup.files_modified, 1);
        assert_eq!(applied_cleanup.lines_removed, 3);
        assert_eq!(applied_cleanup.skipped.len(), 1);
        assert_eq!(
            applied.prompt.as_ref().unwrap().stale_findings.len(),
            1,
            "only contradiction remains after cleanup"
        );
        assert_eq!(
            std::fs::read_to_string(&agents_path).unwrap(),
            "# Rules\n- Always squash merge.\n- Never squash merge; use merge commits.\n"
        );
    }

    #[test]
    fn parses_prompt_audit_cleanup_flags() {
        let ok = |args: &[&str]| parse(args.iter().copied()).unwrap().command;
        assert_eq!(
            ok(&["doctor", "prompt-audit", "--cwd", "/work", "--dry-run"]),
            CliCommand::Doctor(DoctorCommand::PromptAudit {
                cwd: Some(PathBuf::from("/work")),
                mode: PromptAuditMode::DryRun,
            })
        );
        assert_eq!(
            ok(&["doctor", "prompt-audit", "--apply", "--cwd=/work"]),
            CliCommand::Doctor(DoctorCommand::PromptAudit {
                cwd: Some(PathBuf::from("/work")),
                mode: PromptAuditMode::Apply { plan_hash: None },
            })
        );
        assert_eq!(
            ok(&[
                "doctor",
                "prompt-audit",
                "--apply",
                "--plan-hash",
                "0123456789abcdef"
            ]),
            CliCommand::Doctor(DoctorCommand::PromptAudit {
                cwd: None,
                mode: PromptAuditMode::Apply {
                    plan_hash: Some("0123456789abcdef".to_owned()),
                },
            })
        );
        assert_eq!(
            ok(&["doctor", "prompt-audit", "--prune-stale"]),
            CliCommand::Doctor(DoctorCommand::PromptAudit {
                cwd: None,
                mode: PromptAuditMode::DryRun,
            })
        );
        assert_eq!(
            ok(&["doctor", "prompt-audit", "--prune-stale", "--yes"]),
            CliCommand::Doctor(DoctorCommand::PromptAudit {
                cwd: None,
                mode: PromptAuditMode::Apply { plan_hash: None },
            })
        );
        for bad in [
            &["doctor", "prompt-audit", "--dry-run", "--apply"][..],
            &["doctor", "prompt-audit", "--dry-run", "--plan-hash", "abc"],
            &["doctor", "prompt-audit", "--plan-hash", "abc"],
            &["doctor", "prompt-audit", "--yes"],
            &["doctor", "prompt-audit", "--apply", "--apply"],
            &["doctor", "prompt-audit", "--unknown"],
        ] {
            assert_eq!(
                parse(bad.iter().copied()).unwrap_err().code,
                "invalid_arguments",
                "{bad:?}"
            );
        }
    }
}
