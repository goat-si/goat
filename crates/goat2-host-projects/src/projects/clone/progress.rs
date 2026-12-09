//! Git's clone progress and failure text: progress redraws, the trusted failure classification and
//! the SSH rejection check.

use std::sync::LazyLock;

use goat2_contracts::{ProjectCloneFailureReason, ProjectCloneStage};
use regex::Regex;

/// A single redraw from Git's clone progress stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCloneProgressLine {
    pub stage: ProjectCloneStage,
    pub percent: Option<u8>,
    pub detail: Option<String>,
}

/// Port of v1 gitCloneProgress.ts: parse each CR or LF delimited redraw separately.
pub fn parse_git_clone_progress_line(line: &str) -> Option<GitCloneProgressLine> {
    let line = line.trim();
    let stage = if [
        "remote: Enumerating objects",
        "remote: Counting objects",
        "remote: Compressing objects",
    ]
    .iter()
    .any(|p| line.starts_with(p))
    {
        ProjectCloneStage::Counting
    } else if line.starts_with("Receiving objects") {
        ProjectCloneStage::Receiving
    } else if line.starts_with("Resolving deltas") {
        ProjectCloneStage::Resolving
    } else if ["Updating files", "Checking out files", "Filtering content"]
        .iter()
        .any(|p| line.starts_with(p))
    {
        ProjectCloneStage::Checkout
    } else {
        return None;
    };
    static PERCENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r":\s+(\d+)%\s+\((\d+)/(\d+)\)(?s:(.*))$").expect("valid pattern")
    });
    let Some(c) = PERCENT.captures(line) else {
        return Some(GitCloneProgressLine {
            stage,
            percent: None,
            detail: None,
        });
    };
    let tail = c.get(4).map_or("", |m| m.as_str()).trim_end();
    let tail = tail.strip_suffix(", done.").unwrap_or(tail).trim_end();
    if !tail.is_empty() && !tail.starts_with(',') {
        return Some(GitCloneProgressLine {
            stage,
            percent: None,
            detail: None,
        });
    }
    let detail = tail.strip_prefix(',').unwrap_or("").trim();
    Some(GitCloneProgressLine {
        stage,
        percent: Some(c[1].parse::<u128>().unwrap_or(u128::MAX).min(100) as u8),
        detail: (!detail.is_empty() && detail != "done.").then(|| detail.to_owned()),
    })
}

/// Git LFS reports filtering as checkout progress.
pub fn is_git_filter_progress_line(line: &str) -> bool {
    line.trim_start().starts_with("Filtering content")
}

/// Classify trusted Git diagnostics, excluding remote hook output (v1 gitFailureClassification.ts).
pub fn classify_git_clone_failure(stderr: &str) -> ProjectCloneFailureReason {
    static TRUSTED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:(?:fatal|error):|!\s|\s+!\s)").expect("valid pattern"));
    static SSH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)permission denied \((?:publickey|password|keyboard-interactive)|permission denied, please try again|host key verification failed").expect("valid pattern")
    });
    static AUTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)authentication failed|could not read username|could not read password|permission denied \([a-z-]+(?:,[a-z-]+)*\)|permission denied, please try again").expect("valid pattern")
    });
    static HOST_KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)host key verification failed").expect("valid pattern"));
    static UNREACHABLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)could not read from remote repository|does not appear to be a git repository|repository .+ not found").expect("valid pattern")
    });
    static EXISTS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)fatal: '[^']+' already exists|destination path .+ already exists")
            .expect("valid pattern")
    });
    let trusted = stderr
        .lines()
        .filter(|line| {
            TRUSTED.is_match(line) || (!line.starts_with("remote:") && SSH.is_match(line))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if AUTH.is_match(&trusted) {
        ProjectCloneFailureReason::AuthenticationFailed
    } else if HOST_KEY.is_match(&trusted) {
        ProjectCloneFailureReason::HostKeyUnverified
    } else if UNREACHABLE.is_match(&trusted) {
        ProjectCloneFailureReason::RemoteUnreachable
    } else if EXISTS.is_match(&trusted) {
        ProjectCloneFailureReason::PathAlreadyExists
    } else {
        ProjectCloneFailureReason::CloneFailed
    }
}

/// v1 gitFailureClassification.ts:11-15: git refused over SSH (bad key or unknown host key).
pub(super) fn is_ssh_rejection(stderr: &str) -> bool {
    static AUTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)authentication failed|could not read Username|could not read Password|permission denied \([a-z-]+(?:,[a-z-]+)*\)|permission denied, please try again")
            .expect("valid pattern")
    });
    static HOST_KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)host key verification failed").expect("valid pattern"));
    AUTH.is_match(stderr) || HOST_KEY.is_match(stderr)
}

/// Git's progress counters (`Receiving objects:  12% (...)` and the like).
pub(super) fn is_progress(line: &str) -> bool {
    static PROGRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:remote: )?[A-Za-z][A-Za-z ]+:\s+\d+% \(").expect("valid pattern")
    });
    PROGRESS.is_match(line)
}
