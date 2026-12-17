//! Pure logic of the staged machine decommission (`machine.decommission`, #4437): option checks, the stage
//! state machine of a [MachineDecommissionRecord], the wipe plan with its guardrails, and the power-off hook
//! configuration. goat2-host-core runs the stages; the finalizer on the retired machine runs [execute_wipe].

use std::path::{Component, Path, PathBuf};

use goat2_contracts::{
    MAX_DECOMMISSION_WAIT_SECS, MachineDecommissionOptions, MachineDecommissionRecord,
    MachineDecommissionStage, MachineDecommissionStageReceipt, MachineDecommissionStageStatus,
    MachineDecommissionState, MachineDecommissionWipe,
};
use serde_json::Value;

/// A refusal with a stable reason and a sentence for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub reason: &'static str,
    pub message: String,
}

impl Refusal {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.reason, self.message)
    }
}

/// Options that cannot run safely are refused before anything happens.
pub fn validate_options(o: &MachineDecommissionOptions) -> Result<(), Refusal> {
    if o.wait_timeout_secs > MAX_DECOMMISSION_WAIT_SECS {
        return Err(Refusal::new(
            "invalid_options",
            format!("waitTimeoutSecs is at most {MAX_DECOMMISSION_WAIT_SECS} (24 hours)."),
        ));
    }
    if o.wipe.goat_data && !o.uninstall {
        return Err(Refusal::new(
            "invalid_options",
            "wipe.goatData removes the running host's own data: it needs uninstall (the host stops first).",
        ));
    }
    if o.wipe.goat_data && !o.leave_mesh {
        return Err(Refusal::new(
            "invalid_options",
            "wipe.goatData deletes the machine's Pen node files: it needs leaveMesh, so the mesh is told first.",
        ));
    }
    Ok(())
}

fn receipt(
    stage: MachineDecommissionStage,
    status: MachineDecommissionStageStatus,
) -> MachineDecommissionStageReceipt {
    MachineDecommissionStageReceipt {
        stage,
        status,
        detail: None,
        reason: None,
        attempts: 0,
        started_at_ms: None,
        finished_at_ms: None,
        data: None,
    }
}

/// Whether `options` asks for `stage` at all.
#[must_use]
pub fn stage_enabled(o: &MachineDecommissionOptions, stage: MachineDecommissionStage) -> bool {
    match stage {
        MachineDecommissionStage::Drain | MachineDecommissionStage::WaitRuns => true,
        MachineDecommissionStage::UninstallWipe => o.uninstall || o.wipe.any(),
        MachineDecommissionStage::PenLeave => o.leave_mesh,
        MachineDecommissionStage::FleetForget => o.forget_across_fleet,
        MachineDecommissionStage::PoweroffHook => {
            o.power_off == goat2_contracts::MachineDecommissionPowerOff::ProviderHook
        }
    }
}

/// Whether the plan retires the machine: it stops its host, leaves the mesh or is forgotten by the fleet. Only such a
/// plan detaches the machine's OpenCodex Child link and revokes its recorded Home links (a caches-only or
/// power-off-only plan keeps them).
#[must_use]
pub fn retires_machine(o: &MachineDecommissionOptions) -> bool {
    o.uninstall || o.leave_mesh || o.forget_across_fleet
}

/// The stage whose start runs the OpenCodex cleanup: the first enabled one of `uninstall_wipe`, `pen_leave` and
/// `fleet_forget`, which is before the machine is asked to tear itself down or leave, or is forgotten. None for a record
/// written before the cleanup existed or a plan that does not retire the machine.
#[must_use]
pub fn opencodex_cleanup_stage(r: &MachineDecommissionRecord) -> Option<MachineDecommissionStage> {
    if r.opencodex_cleanup != Some(true) {
        return None;
    }
    [
        MachineDecommissionStage::UninstallWipe,
        MachineDecommissionStage::PenLeave,
        MachineDecommissionStage::FleetForget,
    ]
    .into_iter()
    .find(|&stage| stage_enabled(&r.options, stage))
}

/// A new record: every asked-for stage pending, the others skipped.
#[must_use]
pub fn new_record(
    node_id: &str,
    name: Option<String>,
    pen_node_id: Option<String>,
    options: MachineDecommissionOptions,
    dry_run: bool,
    now_ms: u64,
) -> MachineDecommissionRecord {
    let stages = MachineDecommissionStage::ALL
        .iter()
        .map(|&stage| {
            let mut r = receipt(
                stage,
                if stage_enabled(&options, stage) {
                    MachineDecommissionStageStatus::Pending
                } else {
                    MachineDecommissionStageStatus::Skipped
                },
            );
            if r.status == MachineDecommissionStageStatus::Skipped {
                r.detail = Some("Not asked for.".to_owned());
            }
            r
        })
        .collect();
    MachineDecommissionRecord {
        node_id: node_id.to_owned(),
        name,
        pen_node_id,
        options,
        state: if dry_run {
            MachineDecommissionState::Planned
        } else {
            MachineDecommissionState::Running
        },
        stages,
        dry_run,
        opencodex_cleanup: Some(retires_machine(&options)),
        active_runs: None,
        wait_deadline_ms: None,
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    }
}

/// The first stage that is neither done nor skipped.
#[must_use]
pub fn next_stage(r: &MachineDecommissionRecord) -> Option<MachineDecommissionStage> {
    r.stages
        .iter()
        .find(|s| {
            !matches!(
                s.status,
                MachineDecommissionStageStatus::Done | MachineDecommissionStageStatus::Skipped
            )
        })
        .map(|s| s.stage)
}

/// The overall state the stages add up to (a dry run stays planned, an abort stays aborted).
#[must_use]
pub fn derive_state(r: &MachineDecommissionRecord) -> MachineDecommissionState {
    if r.dry_run {
        return MachineDecommissionState::Planned;
    }
    if r.state == MachineDecommissionState::Aborted {
        return MachineDecommissionState::Aborted;
    }
    let has = |st| r.stages.iter().any(|s| s.status == st);
    if has(MachineDecommissionStageStatus::Failed) {
        MachineDecommissionState::Failed
    } else if has(MachineDecommissionStageStatus::Waiting) {
        MachineDecommissionState::Waiting
    } else if next_stage(r).is_none() {
        MachineDecommissionState::Done
    } else {
        MachineDecommissionState::Running
    }
}

/// One stage outcome.
#[derive(Debug, Clone, Default)]
pub struct StageUpdate {
    pub detail: Option<String>,
    pub reason: Option<String>,
    pub data: Option<Value>,
}

impl StageUpdate {
    #[must_use]
    pub fn detail(detail: impl Into<String>) -> Self {
        Self {
            detail: Some(detail.into()),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    #[must_use]
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
}

/// Moves `stage` to `status`. Running counts an attempt; a settled status stamps the end. The record's state
/// follows ([derive_state]).
pub fn set_stage(
    r: &mut MachineDecommissionRecord,
    stage: MachineDecommissionStage,
    status: MachineDecommissionStageStatus,
    update: StageUpdate,
    now_ms: u64,
) {
    if let Some(s) = r.stages.iter_mut().find(|s| s.stage == stage) {
        if status == MachineDecommissionStageStatus::Running
            && s.status != MachineDecommissionStageStatus::Running
        {
            s.attempts = s.attempts.saturating_add(1);
            s.started_at_ms = Some(now_ms);
            s.finished_at_ms = None;
        }
        if matches!(
            status,
            MachineDecommissionStageStatus::Done
                | MachineDecommissionStageStatus::Failed
                | MachineDecommissionStageStatus::Skipped
        ) {
            s.finished_at_ms = Some(now_ms);
        }
        s.status = status;
        s.detail = update.detail;
        s.reason = update.reason;
        if update.data.is_some() {
            s.data = update.data;
        }
    }
    r.updated_at_ms = now_ms;
    r.state = derive_state(r);
}

/// Picks up a stored decommission for a new call. The same options are required; a failed or aborted one starts
/// again from its first unfinished stage. A finished one is left as it is.
pub fn resume(
    r: &mut MachineDecommissionRecord,
    options: &MachineDecommissionOptions,
    now_ms: u64,
) -> Result<(), Refusal> {
    if &r.options != options {
        return Err(Refusal::new(
            "options_changed",
            "A decommission of this machine is already on record with other options; call again with the same options, or abort it first and start over once it is aborted.",
        ));
    }
    if r.state == MachineDecommissionState::Done {
        return Ok(());
    }
    if r.state == MachineDecommissionState::Aborted {
        r.state = MachineDecommissionState::Running;
    }
    for s in &mut r.stages {
        if s.status == MachineDecommissionStageStatus::Failed {
            s.status = MachineDecommissionStageStatus::Pending;
        }
    }
    r.updated_at_ms = now_ms;
    r.state = derive_state(r);
    Ok(())
}

/// Stops a running or waiting decommission where it is. A finished one cannot be aborted. A waiting stage fails as
/// aborted; a stage that already started (running) keeps running: its side effect is under way, the driver records
/// its real outcome and runs nothing after it. Answers that stage, if any.
pub fn abort(
    r: &mut MachineDecommissionRecord,
    now_ms: u64,
) -> Result<Option<MachineDecommissionStage>, Refusal> {
    if r.state == MachineDecommissionState::Done {
        return Err(Refusal::new(
            "already_done",
            "This machine's decommission already finished; there is nothing to abort.",
        ));
    }
    let started = r
        .stages
        .iter()
        .find(|s| s.status == MachineDecommissionStageStatus::Running)
        .map(|s| s.stage);
    for s in &mut r.stages {
        if s.status == MachineDecommissionStageStatus::Waiting {
            s.status = MachineDecommissionStageStatus::Failed;
            s.reason = Some("aborted".to_owned());
            s.detail = Some("Aborted by a person.".to_owned());
            s.finished_at_ms = Some(now_ms);
        }
    }
    r.state = MachineDecommissionState::Aborted;
    r.updated_at_ms = now_ms;
    Ok(started)
}

/// Whether the stages that change the machine itself have started: past that point an abort only stops the
/// remaining hub-side stages.
#[must_use]
pub fn machine_side_started(r: &MachineDecommissionRecord) -> bool {
    r.stage(MachineDecommissionStage::UninstallWipe)
        .is_some_and(|s| s.attempts > 0)
}

// ---- wipe plan -------------------------------------------------------------------------------------------

/// What one wipe target belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WipeCategory {
    GoatData,
    Worktrees,
    ProviderAuth,
    Caches,
}

impl WipeCategory {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GoatData => "goatData",
            Self::Worktrees => "worktrees",
            Self::ProviderAuth => "providerAuth",
            Self::Caches => "caches",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "goatData" => Some(Self::GoatData),
            "worktrees" => Some(Self::Worktrees),
            "providerAuth" => Some(Self::ProviderAuth),
            "caches" => Some(Self::Caches),
            _ => None,
        }
    }
}

/// One path the machine removes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WipeTarget {
    pub category: WipeCategory,
    pub path: PathBuf,
}

/// The two folders every wipe path hangs off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WipeRoots {
    pub home: PathBuf,
    pub data_dir: PathBuf,
}

/// Provider sign-in files GOAT's engines use, relative to the home folder. SSH keys are never in it.
pub const PROVIDER_AUTH_FILES: [&str; 3] = [
    ".codex/auth.json",
    ".claude/.credentials.json",
    ".config/gh/hosts.yml",
];

/// GOAT 2's cache folder, relative to the home folder.
pub const CACHE_DIR: &str = ".cache/goat2";

fn normal_components(p: &Path) -> Option<usize> {
    let mut n = 0;
    for c in p.components() {
        match c {
            Component::Normal(_) => n += 1,
            Component::RootDir | Component::Prefix(_) => {}
            Component::CurDir | Component::ParentDir => return None,
        }
    }
    Some(n)
}

/// The guardrail every wipe path passes, both when the machine plans it and when its finalizer runs it: an
/// absolute, plain path (no `.` or `..`), never the filesystem root, the home folder or a folder above it; inside
/// the home folder, or (the data folder only) at least two folders deep.
pub fn check_wipe_path(target: &WipeTarget, roots: &WipeRoots) -> Result<(), Refusal> {
    let path = &target.path;
    let refuse = |why: &str| {
        Err(Refusal::new(
            "unsafe_wipe_path",
            format!("Refusing to remove {}: {why}.", path.display()),
        ))
    };
    if !roots.home.is_absolute() || normal_components(&roots.home).is_none_or(|n| n == 0) {
        return refuse("the home folder is not a plain absolute folder");
    }
    if !path.is_absolute() {
        return refuse("it is not an absolute path");
    }
    let Some(depth) = normal_components(path) else {
        return refuse("it has '.' or '..' in it");
    };
    if depth == 0 {
        return refuse("it is the filesystem root");
    }
    if roots.home.starts_with(path) {
        return refuse("it is the home folder or a folder above it");
    }
    let inside_home = path.starts_with(&roots.home);
    match target.category {
        WipeCategory::GoatData => {
            if path != &roots.data_dir {
                return refuse("it is not this machine's GOAT 2 data folder");
            }
            if !inside_home && depth < 2 {
                return refuse(
                    "the data folder outside the home folder must be at least two folders deep",
                );
            }
        }
        WipeCategory::Worktrees => {
            if !path.starts_with(&roots.data_dir) || path == &roots.data_dir {
                return refuse("worktrees are removed only inside the GOAT 2 data folder");
            }
        }
        WipeCategory::ProviderAuth | WipeCategory::Caches => {
            if !inside_home {
                return refuse("it is outside the home folder");
            }
        }
    }
    Ok(())
}

/// The paths a wipe selection removes, in the order they are removed (the data folder last), each checked by
/// [check_wipe_path].
pub fn plan_wipe(
    sel: &MachineDecommissionWipe,
    roots: &WipeRoots,
) -> Result<Vec<WipeTarget>, Refusal> {
    let mut out = Vec::new();
    if sel.worktrees {
        out.push(WipeTarget {
            category: WipeCategory::Worktrees,
            path: roots.data_dir.join("worktrees"),
        });
    }
    if sel.caches {
        out.push(WipeTarget {
            category: WipeCategory::Caches,
            path: roots.home.join(CACHE_DIR),
        });
    }
    if sel.provider_auth {
        for rel in PROVIDER_AUTH_FILES {
            out.push(WipeTarget {
                category: WipeCategory::ProviderAuth,
                path: roots.home.join(rel),
            });
        }
    }
    if sel.goat_data {
        out.push(WipeTarget {
            category: WipeCategory::GoatData,
            path: roots.data_dir.clone(),
        });
    }
    for t in &out {
        check_wipe_path(t, roots)?;
    }
    Ok(out)
}

/// What happened to one wipe target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WipeOutcome {
    Removed,
    /// Nothing was there.
    Absent,
    /// A symbolic link: only the link was removed, never what it points to.
    LinkRemoved,
    Refused(String),
    Failed(String),
}

impl WipeOutcome {
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Removed => "removed",
            Self::Absent => "absent",
            Self::LinkRemoved => "link_removed",
            Self::Refused(_) => "refused",
            Self::Failed(_) => "failed",
        }
    }
}

/// The folder a target's own path is checked against for links: the home folder, the data folder (worktrees) or the
/// data folder's parent (the data folder itself).
fn link_anchor(target: &WipeTarget, roots: &WipeRoots) -> Option<PathBuf> {
    match target.category {
        WipeCategory::GoatData => roots.data_dir.parent().map(Path::to_path_buf),
        WipeCategory::Worktrees => Some(roots.data_dir.clone()),
        WipeCategory::ProviderAuth | WipeCategory::Caches => Some(roots.home.clone()),
    }
}

/// Whether every folder between the anchor and the target is a plain folder (no symbolic link redirects the target
/// elsewhere): the target's parent resolves to exactly the resolved anchor plus the same names. A parent that does
/// not exist holds nothing to remove.
fn parents_are_plain(target: &WipeTarget, roots: &WipeRoots) -> std::io::Result<bool> {
    let (Some(anchor), Some(parent)) = (link_anchor(target, roots), target.path.parent()) else {
        return Ok(false);
    };
    let Ok(rel) = parent.strip_prefix(&anchor) else {
        return Ok(false);
    };
    let anchor = match std::fs::canonicalize(&anchor) {
        Ok(a) => a,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    };
    match std::fs::canonicalize(parent) {
        Ok(resolved) => Ok(resolved == anchor.join(rel)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    }
}

/// Removes each target after checking it again ([check_wipe_path]) and checking that no folder above it (below its
/// anchor) is a symbolic link; the target itself, when a link, is removed as a link and never followed. Every target
/// gets an outcome; one failure does not stop the others.
pub fn execute_wipe(targets: &[WipeTarget], roots: &WipeRoots) -> Vec<(WipeTarget, WipeOutcome)> {
    targets
        .iter()
        .map(|t| {
            if let Err(refusal) = check_wipe_path(t, roots) {
                return (t.clone(), WipeOutcome::Refused(refusal.message));
            }
            match parents_are_plain(t, roots) {
                Ok(true) => {}
                Ok(false) => {
                    return (
                        t.clone(),
                        WipeOutcome::Refused(format!(
                            "Refusing to remove {}: a folder above it is a symbolic link.",
                            t.path.display()
                        )),
                    );
                }
                Err(e) => return (t.clone(), WipeOutcome::Failed(e.to_string())),
            }
            let outcome = match std::fs::symlink_metadata(&t.path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => WipeOutcome::Absent,
                Err(e) => WipeOutcome::Failed(e.to_string()),
                Ok(meta) if meta.file_type().is_symlink() => match remove_link(&t.path) {
                    Ok(()) => WipeOutcome::LinkRemoved,
                    Err(e) => WipeOutcome::Failed(e.to_string()),
                },
                Ok(meta) if meta.is_dir() => match std::fs::remove_dir_all(&t.path) {
                    Ok(()) => WipeOutcome::Removed,
                    Err(e) => WipeOutcome::Failed(e.to_string()),
                },
                Ok(_) => match std::fs::remove_file(&t.path) {
                    Ok(()) => WipeOutcome::Removed,
                    Err(e) => WipeOutcome::Failed(e.to_string()),
                },
            };
            (t.clone(), outcome)
        })
        .collect()
}

/// Removes what is inside the data folder target, except the names in `keep` (its store lock, held by the caller so no
/// host starts on it meanwhile), after the same checks as [execute_wipe]. A data folder that is itself a link is left
/// to [execute_wipe] (it removes only the link). Answers the first failure, if any.
pub fn execute_wipe_contents(
    target: &WipeTarget,
    roots: &WipeRoots,
    keep: &[&str],
) -> Result<(), WipeOutcome> {
    if let Err(refusal) = check_wipe_path(target, roots) {
        return Err(WipeOutcome::Refused(refusal.message));
    }
    match parents_are_plain(target, roots) {
        Ok(true) => {}
        Ok(false) => {
            return Err(WipeOutcome::Refused(format!(
                "Refusing to remove {}: a folder above it is a symbolic link.",
                target.path.display()
            )));
        }
        Err(e) => return Err(WipeOutcome::Failed(e.to_string())),
    }
    match std::fs::symlink_metadata(&target.path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        _ => return Ok(()),
    }
    let entries =
        std::fs::read_dir(&target.path).map_err(|e| WipeOutcome::Failed(e.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|e| WipeOutcome::Failed(e.to_string()))?;
        if keep
            .iter()
            .any(|k| entry.file_name() == std::ffi::OsStr::new(k))
        {
            continue;
        }
        let path = entry.path();
        let removed = match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
                std::fs::remove_dir_all(&path)
            }
            Ok(meta) if meta.file_type().is_symlink() => remove_link(&path),
            Ok(_) => std::fs::remove_file(&path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        removed.map_err(|e| WipeOutcome::Failed(format!("{}: {e}", path.display())))?;
    }
    Ok(())
}

fn remove_link(path: &Path) -> std::io::Result<()> {
    // A directory symlink on Windows is removed with remove_dir; everywhere else remove_file removes the link.
    std::fs::remove_file(path).or_else(|e| {
        if cfg!(windows) {
            std::fs::remove_dir(path)
        } else {
            Err(e)
        }
    })
}

// ---- power-off hook --------------------------------------------------------------------------------------

/// The hub-side file that configures power-off hooks, in the hub's data folder.
pub const HOOKS_FILE: &str = "decommission-hooks.json";

/// VM providers a hook may name. The hook itself is always an argv the owner configured.
pub const HOOK_PROVIDERS: [&str; 7] = [
    "cursor-cloud",
    "aws",
    "gcp",
    "fly",
    "tart",
    "local-vm",
    "custom-cmd",
];

/// Default and upper bound of a hook's run time.
pub const HOOK_DEFAULT_TIMEOUT_SECS: u64 = 120;
pub const HOOK_MAX_TIMEOUT_SECS: u64 = 900;

const HOOK_PLACEHOLDERS: [&str; 3] = ["{nodeId}", "{name}", "{penNodeId}"];

/// One configured power-off hook: run without a shell, with a scrubbed environment and a deadline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerOffHook {
    pub provider: String,
    pub argv: Vec<String>,
    pub timeout_secs: u64,
    /// How long after the machine left the mesh the hook waits, so the machine's own finalizer (uninstall, data
    /// folder) finishes before its VM stops (default 60, at most 600).
    pub grace_secs: u64,
}

/// Default and upper bound of [PowerOffHook::grace_secs].
pub const HOOK_DEFAULT_GRACE_SECS: u64 = 60;
pub const HOOK_MAX_GRACE_SECS: u64 = 600;

fn parse_hook(v: &Value) -> Result<PowerOffHook, Refusal> {
    let bad = |m: &str| Refusal::new("invalid_poweroff_hook", m.to_owned());
    let obj = v
        .as_object()
        .ok_or_else(|| bad("a hook must be an object"))?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "provider" | "argv" | "timeoutSecs" | "graceSecs"
        ) {
            return Err(bad(&format!("unknown hook field '{key}'")));
        }
    }
    let provider = obj
        .get("provider")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("provider is required"))?
        .to_owned();
    let argv = obj
        .get("argv")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("argv is required (a list of strings)"))?
        .iter()
        .map(|a| {
            a.as_str()
                .map(str::to_owned)
                .ok_or_else(|| bad("argv items must be strings"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let timeout_secs = match obj.get("timeoutSecs") {
        None => HOOK_DEFAULT_TIMEOUT_SECS,
        Some(t) => t
            .as_u64()
            .ok_or_else(|| bad("timeoutSecs must be a whole number"))?,
    };
    let grace_secs = match obj.get("graceSecs") {
        None => HOOK_DEFAULT_GRACE_SECS,
        Some(t) => t
            .as_u64()
            .ok_or_else(|| bad("graceSecs must be a whole number"))?,
    };
    let hook = PowerOffHook {
        provider,
        argv,
        timeout_secs,
        grace_secs,
    };
    validate_hook(&hook)?;
    Ok(hook)
}

/// The hook's shape: a known provider, an absolute program, at most 32 arguments of at most 1024 characters
/// without control characters, only the placeholders {nodeId}, {name} and {penNodeId}, and a 1-900 s deadline.
pub fn validate_hook(h: &PowerOffHook) -> Result<(), Refusal> {
    let bad = |m: String| Err(Refusal::new("invalid_poweroff_hook", m));
    if !HOOK_PROVIDERS.contains(&h.provider.as_str()) {
        return bad(format!(
            "provider '{}' is not one of {}",
            h.provider,
            HOOK_PROVIDERS.join(", ")
        ));
    }
    let Some(program) = h.argv.first() else {
        return bad("argv is empty".into());
    };
    if !Path::new(program).is_absolute() || program.contains('{') {
        return bad("argv[0] must be an absolute program path without placeholders".into());
    }
    if h.argv.len() > 32 {
        return bad("argv has more than 32 items".into());
    }
    for a in &h.argv {
        if a.len() > 1024 || a.chars().any(char::is_control) {
            return bad(
                "argv items must be at most 1024 characters, without control characters".into(),
            );
        }
        let mut rest = a.as_str();
        while let Some(start) = rest.find('{') {
            let tail = &rest[start..];
            let Some(p) = HOOK_PLACEHOLDERS.iter().find(|p| tail.starts_with(*p)) else {
                return bad(format!(
                    "argv item '{a}' has an unknown placeholder; use {}",
                    HOOK_PLACEHOLDERS.join(", ")
                ));
            };
            rest = &tail[p.len()..];
        }
    }
    if h.timeout_secs == 0 || h.timeout_secs > HOOK_MAX_TIMEOUT_SECS {
        return bad(format!("timeoutSecs must be 1 to {HOOK_MAX_TIMEOUT_SECS}"));
    }
    if h.grace_secs > HOOK_MAX_GRACE_SECS {
        return bad(format!("graceSecs must be 0 to {HOOK_MAX_GRACE_SECS}"));
    }
    Ok(())
}

/// The hook for `node_id` in a hooks file (`{"machines": {"<deviceId>": hook}, "default": hook}`): the machine's
/// own entry, else the default, else none.
pub fn hook_for_machine(file_text: &str, node_id: &str) -> Result<Option<PowerOffHook>, Refusal> {
    let v: Value = serde_json::from_str(file_text).map_err(|e| {
        Refusal::new(
            "invalid_poweroff_hook",
            format!("{HOOKS_FILE} is not valid JSON: {e}"),
        )
    })?;
    let obj = v.as_object().ok_or_else(|| {
        Refusal::new(
            "invalid_poweroff_hook",
            format!("{HOOKS_FILE} must be an object"),
        )
    })?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "machines" | "default") {
            return Err(Refusal::new(
                "invalid_poweroff_hook",
                format!("{HOOKS_FILE} has an unknown field '{key}'"),
            ));
        }
    }
    if let Some(h) = obj
        .get("machines")
        .and_then(Value::as_object)
        .and_then(|m| m.get(node_id))
    {
        return parse_hook(h).map(Some);
    }
    match obj.get("default") {
        Some(h) => parse_hook(h).map(Some),
        None => Ok(None),
    }
}

/// The values a hook's placeholders take.
#[derive(Debug, Clone)]
pub struct HookVars<'a> {
    pub node_id: &'a str,
    pub name: Option<&'a str>,
    pub pen_node_id: Option<&'a str>,
}

/// The hook's argv with its placeholders filled in; a placeholder with no value is refused.
pub fn resolve_hook_argv(h: &PowerOffHook, vars: &HookVars<'_>) -> Result<Vec<String>, Refusal> {
    let missing = |p: &str| {
        Refusal::new(
            "invalid_poweroff_hook",
            format!("the hook uses {p}, which this machine has no value for"),
        )
    };
    h.argv
        .iter()
        .map(|a| {
            let mut s = a.replace("{nodeId}", vars.node_id);
            if s.contains("{name}") {
                let name = vars
                    .name
                    .filter(|n| !n.chars().any(char::is_control))
                    .ok_or_else(|| missing("{name}"))?;
                s = s.replace("{name}", name);
            }
            if s.contains("{penNodeId}") {
                s = s.replace(
                    "{penNodeId}",
                    vars.pen_node_id.ok_or_else(|| missing("{penNodeId}"))?,
                );
            }
            Ok(s)
        })
        .collect()
}

#[cfg(test)]
mod tests;
