//! Retry only startup. Preserve the original PATH spelling (a shim can depend on argv[0]),
//! but compare canonical identities so aliases never cause a second attempt.
use crate::process::Launch;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
mod cache;
pub(crate) use cache::preferred;

fn bare(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && if cfg!(windows) {
            crate::windows_program::classify(&path.to_string_lossy())
                == crate::windows_program::ProgramKind::Bare
        } else {
            !path.as_os_str().as_encoded_bytes().contains(&b'/')
        }
}

fn identity(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn alternatives(launch: &Launch) -> Vec<PathBuf> {
    let path = launch.child_path();
    if cfg!(windows) {
        crate::windows_program::fallback_candidates_on_host(&launch.program, path.as_deref())
    } else {
        goat2_engine_api::path_env::executable_candidates(&launch.program, path.as_deref())
    }
}

/// The wrapper can print arbitrary input above the Node footer. Promote only the
/// known platform-package message, with no arbitrary trailing text.
pub(crate) fn dependency_error(line: &str) -> Option<&str> {
    let platform = line.strip_prefix("Error: Missing optional dependency @openai/codex-")?;
    let (platform, _) = platform.split_once('.').unwrap_or((platform, ""));
    if !matches!(
        platform,
        "darwin-arm64" | "darwin-x64" | "linux-arm64" | "linux-x64" | "win32-arm64" | "win32-x64"
    ) {
        return None;
    }
    let (message, suffix) = line.split_once('.').unwrap_or((line, ""));
    if suffix == " Reinstall Codex: npm install -g @openai/codex@latest" {
        Some(line)
    } else {
        Some(message)
    }
}

pub(crate) struct ProgramAttempts<'a> {
    original: &'a Launch,
    current: Option<PathBuf>,
    remaining: Option<VecDeque<PathBuf>>,
    attempted: usize,
    tried: Vec<String>,
    is_check: bool,
}

impl<'a> ProgramAttempts<'a> {
    pub(crate) fn new(launch: &'a Launch) -> Self {
        Self {
            original: launch,
            current: None,
            remaining: None,
            attempted: 0,
            tried: Vec::new(),
            is_check: false,
        }
    }

    /// For a check or a background text, which passes over later copies that macOS would ask about.
    pub(crate) fn for_a_check(launch: &'a Launch) -> Self {
        Self {
            is_check: true,
            ..Self::new(launch)
        }
    }

    // Defer scanning the remaining PATH (which can include network volumes) until failure.
    fn remaining(&mut self) -> &mut VecDeque<PathBuf> {
        self.remaining.get_or_insert_with(|| {
            if !bare(&self.original.program) {
                return VecDeque::new();
            }
            let mut seen = HashSet::new();
            if let Some(first) = &self.current {
                seen.insert(identity(first));
            }
            alternatives(self.original)
                .into_iter()
                .filter(|p| seen.insert(identity(p)))
                .filter(|p| !self.is_check || !goat2_engine_api::macos_asks::would_ask(p))
                .collect()
        })
    }

    pub(crate) fn next(&mut self) -> Option<Launch> {
        let mut launch = self.original.clone();
        if self.current.is_none() {
            if bare(&launch.program)
                && let Ok(first) = launch.resolved_program()
            {
                launch.program = first;
            }
        } else {
            launch.program = self.remaining().pop_front()?;
        }
        self.attempted += 1;
        self.current = Some(launch.program.clone());
        Some(launch)
    }

    pub(crate) fn skipped(&self) -> bool {
        !self.tried.is_empty()
    }

    pub(crate) fn has_more(&mut self) -> bool {
        !self.remaining().is_empty()
    }

    pub(crate) fn failed(&mut self, reason: &'static str) {
        if let Some(path) = &self.current
            && bare(&self.original.program)
        {
            cache::forget(self.original, path);
            self.tried.push(reason.to_owned());
        }
    }

    // Keep recognized launcher failures even if the final candidate failed differently.
    // Never copy arbitrary stderr, paths or arguments into a fallback warning.
    pub(crate) fn closed(&mut self, brief: Option<&str>) {
        self.failed("exited during startup");
        if let Some(cause) = brief.and_then(dependency_error)
            && let Some(reason) = self.tried.last_mut()
        {
            *reason = cause.to_owned();
        }
    }

    pub(crate) fn started(&self) -> Option<PathBuf> {
        let path = self.current.as_ref()?;
        if !bare(&self.original.program) {
            return None;
        }
        if !self.tried.is_empty() {
            cache::remember(self.original, path);
            eprintln!(
                "goat2: warning: skipped {} broken Codex PATH candidate(s), using candidate #{}",
                self.tried.len(),
                self.tried.len() + 1
            );
        }
        Some(path.clone())
    }

    pub(crate) fn tried_suffix(&self) -> String {
        if self.attempted < 2 {
            return String::new();
        }
        let tried = (0..self.attempted)
            .map(|i| {
                let reason = self
                    .tried
                    .get(i)
                    .map(String::as_str)
                    .unwrap_or("see error above");
                format!("candidate #{}: {reason}", i + 1)
            })
            .collect::<Vec<_>>()
            .join("; ");
        format!(
            " (tried {} Codex programs on PATH: {tried})",
            self.attempted
        )
    }
}

#[cfg(test)]
#[path = "program_fallback_tests.rs"]
mod tests;
