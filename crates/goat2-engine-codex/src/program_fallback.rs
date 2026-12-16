//! Retry only startup. Preserve the original PATH spelling (a shim can depend on argv[0]),
//! but compare canonical identities so aliases never cause a second attempt.
use crate::process::Launch;
use std::collections::{HashSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

type Key = (OsString, Option<OsString>);
const CACHE_LIMIT: usize = 64;
static PREFERRED: Mutex<VecDeque<(Key, PathBuf)>> = Mutex::new(VecDeque::new());

fn bare(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && if cfg!(windows) {
            crate::windows_program::classify(&path.to_string_lossy())
                == crate::windows_program::ProgramKind::Bare
        } else {
            !path.as_os_str().as_encoded_bytes().contains(&b'/')
        }
}

fn key(launch: &Launch) -> Key {
    (launch.program.as_os_str().to_owned(), launch.child_path())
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

fn forget(launch: &Launch, path: &Path) {
    let key = key(launch);
    PREFERRED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(k, p)| *k != key || p != path);
}

pub(crate) fn preferred(launch: &Launch) -> Option<PathBuf> {
    if !bare(&launch.program) {
        return None;
    }
    let key = key(launch);
    let path = PREFERRED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(k, _)| k == &key)?
        .1
        .clone();
    // Never trust a remembered file outside today's lookup, particularly after an npm
    // shim was replaced. Keep filesystem work outside the process-wide lock.
    if alternatives(launch).contains(&path) {
        Some(path)
    } else {
        forget(launch, &path);
        None
    }
}

pub(crate) struct ProgramAttempts<'a> {
    original: &'a Launch,
    current: Option<PathBuf>,
    remaining: Option<VecDeque<PathBuf>>,
    tried: Vec<String>,
}

impl<'a> ProgramAttempts<'a> {
    pub(crate) fn new(launch: &'a Launch) -> Self {
        Self {
            original: launch,
            current: None,
            remaining: None,
            tried: Vec::new(),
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
            forget(self.original, path);
            self.tried.push(reason.to_owned());
        }
    }

    // Keep recognized launcher failures even if the final candidate failed differently.
    // Never copy arbitrary stderr, paths or arguments into a fallback warning.
    pub(crate) fn closed(&mut self, brief: Option<&str>) {
        self.failed("exited during startup");
        if let Some(cause) =
            brief.filter(|s| s.starts_with("Error: Missing optional dependency @openai/codex-"))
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
            let key = key(self.original);
            let mut cache = PREFERRED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            cache.retain(|(k, _)| *k != key);
            if cache.len() >= CACHE_LIMIT {
                cache.pop_front();
            }
            cache.push_back((key, path.clone()));
            drop(cache);
            eprintln!(
                "goat2: warning: skipped {} broken Codex PATH candidate(s), using candidate #{}",
                self.tried.len(),
                self.tried.len() + 1
            );
        }
        Some(path.clone())
    }

    pub(crate) fn tried_suffix(&self) -> String {
        if self.tried.len() < 2 {
            return String::new();
        }
        let tried = self
            .tried
            .iter()
            .enumerate()
            .map(|(i, r)| format!("candidate #{}: {r}", i + 1))
            .collect::<Vec<_>>()
            .join("; ");
        format!(
            " (tried {} Codex programs on PATH: {tried})",
            self.tried.len()
        )
    }
}

#[cfg(test)]
#[path = "program_fallback_tests.rs"]
mod tests;
