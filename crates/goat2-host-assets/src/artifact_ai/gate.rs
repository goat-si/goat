//! Who may use `window.goat.ai`, and how much (GOAT Artifacts P3, `docs/design/artifacts-p2-p4.md`
//! section 3): a person's consent per artifact, one pause for the machine, and per artifact a rate, a
//! 24 h budget and a guard against a script that repeats itself.
//!
//! Consent and usage are kept in one file, so a restart neither asks again nor refills a budget. A
//! file that cannot be read means paused with no consent. A call is written down before the model
//! runs, and a call that cannot be written down does not run.

use std::collections::{BTreeMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_contracts::ArtifactId;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::artifact_snapshot::published::Clock;
use crate::artifact_snapshot::sha256_hex;

/// Calls one artifact may make in a minute.
pub const CALLS_PER_MINUTE: usize = 6;
/// Calls one artifact may make in 24 hours.
pub const CALLS_PER_DAY: usize = 100;
/// Prompt and answer bytes one artifact may use in 24 hours.
pub const BYTES_PER_DAY: u64 = 1024 * 1024;
/// How often the same prompt may be sent within [SAME_PROMPT_WINDOW_MS].
pub const SAME_PROMPT_CALLS: usize = 3;
pub const SAME_PROMPT_WINDOW_MS: u64 = 10 * MINUTE_MS;
/// Calls that run at once on this machine; one artifact runs one.
pub const MACHINE_CALLS: usize = 2;

const MINUTE_MS: u64 = 60 * 1000;
const DAY_MS: u64 = 24 * 60 * MINUTE_MS;
const FORMAT: &str = "goat2.artifact.ai/1";

/// Why a call may not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateRefusal {
    ConsentRequired,
    Paused,
    RateLimited,
    BudgetExhausted,
    LoopDetected,
    Busy,
    /// Consent or usage could not be written down.
    Storage,
}

impl GateRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::ConsentRequired => "ai_consent_required",
            Self::Paused => "ai_paused",
            Self::RateLimited => "rate_limited",
            Self::BudgetExhausted => "budget_exhausted",
            Self::LoopDetected => "loop_detected",
            Self::Busy => "busy",
            Self::Storage => "internal",
        }
    }
}

/// What an artifact may still do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateStatus {
    /// The version the person allowed; none without consent.
    pub allowed_version: Option<u32>,
    pub paused: bool,
    pub calls_left_minute: usize,
    pub calls_left_today: usize,
    pub bytes_left_today: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Consent {
    version: u32,
    at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Call {
    at_ms: u64,
    bytes: u64,
    /// SHA-256 of the prompt: the file never holds a prompt.
    prompt: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    consent: Option<Consent>,
    #[serde(default)]
    calls: Vec<Call>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ledger {
    format: String,
    paused: bool,
    artifacts: BTreeMap<String, Entry>,
}

impl Ledger {
    fn new(paused: bool) -> Self {
        Self {
            format: FORMAT.into(),
            paused,
            artifacts: BTreeMap::new(),
        }
    }
}

struct State {
    ledger: Ledger,
    running: HashSet<String>,
}

/// Consent, limits and the machine's pause.
pub struct ArtifactAiGate {
    path: PathBuf,
    clock: Clock,
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

/// A call that may run. Dropping it frees its place.
pub struct Admission {
    gate: Arc<ArtifactAiGate>,
    artifact: String,
    at_ms: u64,
}

impl std::fmt::Debug for Admission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Admission").finish_non_exhaustive()
    }
}

impl Admission {
    /// Counts the answer against the budget.
    pub fn answered(self, bytes: usize) {
        let mut state = self.gate.state();
        let mut next = state.ledger.clone();
        if let Some(call) = next
            .artifacts
            .get_mut(&self.artifact)
            .and_then(|entry| entry.calls.iter_mut().rfind(|c| c.at_ms == self.at_ms))
        {
            call.bytes = call.bytes.saturating_add(bytes as u64);
            // The answer counts in memory even when the disk refuses it.
            let _ = self.gate.write(&next);
            state.ledger = next;
        }
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        self.gate.state().running.remove(&self.artifact);
    }
}

fn used(entry: Option<&Entry>, now: u64, window: u64) -> (usize, u64) {
    entry
        .into_iter()
        .flat_map(|e| &e.calls)
        .filter(|c| now.saturating_sub(c.at_ms) < window)
        .fold((0, 0), |(n, bytes), c| (n + 1, bytes + c.bytes))
}

impl ArtifactAiGate {
    pub fn open(path: &Path, clock: Clock) -> Self {
        let ledger = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice::<Ledger>(&bytes)
                .ok()
                .filter(|l| l.format == FORMAT)
                .unwrap_or_else(|| Ledger::new(true)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ledger::new(false),
            Err(_) => Ledger::new(true),
        };
        Self {
            path: path.to_path_buf(),
            clock,
            state: Mutex::new(State {
                ledger,
                running: HashSet::new(),
            }),
            changed: watch::channel(0).0,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self, ledger: &Ledger) -> Result<(), GateRefusal> {
        let write = || -> std::io::Result<()> {
            let dir = self.path.parent().unwrap_or(Path::new("."));
            std::fs::create_dir_all(dir)?;
            let tmp = self.path.with_extension("json.tmp");
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            file.write_all(&serde_json::to_vec(ledger)?)?;
            file.sync_all()?;
            std::fs::rename(&tmp, &self.path)
        };
        write().map_err(|_| GateRefusal::Storage)
    }

    /// Applies `change`, writes it down, and wakes running calls. Nothing changes when it cannot be
    /// written, except that a stricter state always holds in memory.
    fn change(&self, stricter: bool, change: impl FnOnce(&mut Ledger)) -> Result<(), GateRefusal> {
        let written = {
            let mut state = self.state();
            let mut next = state.ledger.clone();
            change(&mut next);
            let now = (self.clock)();
            for entry in next.artifacts.values_mut() {
                entry.calls.retain(|c| now.saturating_sub(c.at_ms) < DAY_MS);
            }
            next.artifacts
                .retain(|_, e| e.consent.is_some() || !e.calls.is_empty());
            let written = self.write(&next);
            if written.is_ok() || stricter {
                state.ledger = next;
            }
            written
        };
        self.changed.send_modify(|n| *n += 1);
        written
    }

    /// A person allows `artifact` to use AI, looking at `version`.
    pub fn allow(&self, artifact: &ArtifactId, version: u32) -> Result<(), GateRefusal> {
        let at_ms = (self.clock)();
        self.change(false, |ledger| {
            let entry = ledger.artifacts.entry(artifact.to_string()).or_default();
            entry.consent = Some(Consent { version, at_ms });
        })
    }

    /// A person takes the consent back. What was used today still counts.
    pub fn stop(&self, artifact: &ArtifactId) -> Result<(), GateRefusal> {
        self.change(true, |ledger| {
            if let Some(entry) = ledger.artifacts.get_mut(artifact.as_str()) {
                entry.consent = None;
            }
        })
    }

    /// The artifact is gone: nothing of it is kept, and a running call ends.
    pub fn forget(&self, artifact: &ArtifactId) -> Result<(), GateRefusal> {
        // Most artifacts never asked a model: deleting one of those writes nothing.
        if !self
            .state()
            .ledger
            .artifacts
            .contains_key(artifact.as_str())
        {
            return Ok(());
        }
        self.change(true, |ledger| {
            ledger.artifacts.remove(artifact.as_str());
        })
    }

    /// Pauses or resumes AI for every artifact on this machine.
    pub fn set_paused(&self, paused: bool) -> Result<(), GateRefusal> {
        self.change(paused, |ledger| ledger.paused = paused)
    }

    pub fn status(&self, artifact: &ArtifactId) -> GateStatus {
        let now = (self.clock)();
        let state = self.state();
        let entry = state.ledger.artifacts.get(artifact.as_str());
        let (today, bytes) = used(entry, now, DAY_MS);
        let (minute, _) = used(entry, now, MINUTE_MS);
        GateStatus {
            allowed_version: entry.and_then(|e| e.consent.as_ref()).map(|c| c.version),
            paused: state.ledger.paused,
            calls_left_minute: CALLS_PER_MINUTE.saturating_sub(minute),
            calls_left_today: CALLS_PER_DAY.saturating_sub(today),
            bytes_left_today: BYTES_PER_DAY.saturating_sub(bytes),
        }
    }

    /// Whether a call of `artifact` may go on.
    pub fn may_run(&self, artifact: &ArtifactId) -> Result<(), GateRefusal> {
        let status = self.status(artifact);
        if status.paused {
            Err(GateRefusal::Paused)
        } else if status.allowed_version.is_none() {
            Err(GateRefusal::ConsentRequired)
        } else {
            Ok(())
        }
    }

    /// Wakes whenever consent or the pause changes.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Counts one call and lets it run, or says why not. `more` is what goes to the model besides the
    /// prompt.
    pub fn admit(
        self: &Arc<Self>,
        artifact: &ArtifactId,
        prompt: &str,
        more: usize,
    ) -> Result<Admission, GateRefusal> {
        self.may_run(artifact)?;
        let now = (self.clock)();
        let prompt_sha = sha256_hex(prompt.as_bytes());
        let asked = prompt.len().saturating_add(more) as u64;
        let mut state = self.state();
        if state.ledger.paused {
            return Err(GateRefusal::Paused);
        }
        let key = artifact.as_str();
        if state.running.contains(key) || state.running.len() >= MACHINE_CALLS {
            return Err(GateRefusal::Busy);
        }
        let entry = state
            .ledger
            .artifacts
            .get(key)
            .filter(|e| e.consent.is_some())
            .ok_or(GateRefusal::ConsentRequired)?;
        let (today, bytes) = used(Some(entry), now, DAY_MS);
        if today >= CALLS_PER_DAY || bytes.saturating_add(asked) > BYTES_PER_DAY {
            return Err(GateRefusal::BudgetExhausted);
        }
        if used(Some(entry), now, MINUTE_MS).0 >= CALLS_PER_MINUTE {
            return Err(GateRefusal::RateLimited);
        }
        let same = entry
            .calls
            .iter()
            .filter(|c| {
                c.prompt == prompt_sha && now.saturating_sub(c.at_ms) < SAME_PROMPT_WINDOW_MS
            })
            .count();
        if same >= SAME_PROMPT_CALLS {
            return Err(GateRefusal::LoopDetected);
        }
        let mut next = state.ledger.clone();
        if let Some(entry) = next.artifacts.get_mut(key) {
            entry.calls.retain(|c| now.saturating_sub(c.at_ms) < DAY_MS);
            entry.calls.push(Call {
                at_ms: now,
                bytes: asked,
                prompt: prompt_sha,
            });
        }
        self.write(&next)?;
        state.ledger = next;
        state.running.insert(key.to_owned());
        Ok(Admission {
            gate: self.clone(),
            artifact: key.to_owned(),
            at_ms: now,
        })
    }
}

#[cfg(test)]
#[path = "gate_tests.rs"]
mod tests;
