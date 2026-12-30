//! The host drives staged decommissioning. The retiring machine's finalizer runs [execute_wipe].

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

/// Only retirement detaches OpenCodex Child links and revokes Home links.
#[must_use]
pub fn retires_machine(o: &MachineDecommissionOptions) -> bool {
    o.uninstall || o.leave_mesh || o.forget_across_fleet
}

/// Clean up before the first retirement stage. Older records without the flag skip cleanup.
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

/// Count attempts on entry to running, timestamp settlement and recompute the overall state.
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

/// Require identical options. Resume at the first unfinished stage and leave completed plans alone.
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

/// Abort waiting stages and return any running stage. Its side effect must finish and be recorded
/// before the driver stops. Completed plans cannot be aborted.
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

/// Once teardown starts, abort can stop only the remaining hub stages.
#[must_use]
pub fn machine_side_started(r: &MachineDecommissionRecord) -> bool {
    r.stage(MachineDecommissionStage::UninstallWipe)
        .is_some_and(|s| s.attempts > 0)
}

// Validate wipe paths both when planning and in the finalizer.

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WipeTarget {
    pub category: WipeCategory,
    pub path: PathBuf,
}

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

/// Require an absolute path without dot components. Exclude root, home and its ancestors.
/// Only the data directory may lie outside home, at least two components deep.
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

/// Validate each target with [check_wipe_path] and schedule the data directory last.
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WipeOutcome {
    Removed,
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

/// Check links below home, the data directory for worktrees, or its parent for the directory itself.
fn link_anchor(target: &WipeTarget, roots: &WipeRoots) -> Option<PathBuf> {
    match target.category {
        WipeCategory::GoatData => roots.data_dir.parent().map(Path::to_path_buf),
        WipeCategory::Worktrees => Some(roots.data_dir.clone()),
        WipeCategory::ProviderAuth | WipeCategory::Caches => Some(roots.home.clone()),
    }
}

/// Reject redirected parents below the resolved anchor. Missing parents leave nothing to remove.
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

/// Recheck paths and reject symlinked parents below the anchor. Unlink target links without
/// following them. Report each outcome and continue after individual failures.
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

/// Apply [execute_wipe] checks. Include the held store lock in `keep` to prevent host startup.
/// Leave a linked data directory for [execute_wipe] to unlink. Return the first failure.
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

// Power-off hooks run on the hub after the machine leaves the mesh.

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

pub const HOOK_DEFAULT_TIMEOUT_SECS: u64 = 120;
pub const HOOK_MAX_TIMEOUT_SECS: u64 = 900;

const HOOK_PLACEHOLDERS: [&str; 3] = ["{nodeId}", "{name}", "{penNodeId}"];

/// One configured power-off hook: run without a shell, with a scrubbed environment and a deadline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerOffHook {
    pub provider: String,
    pub argv: Vec<String>,
    pub timeout_secs: u64,
    /// Allow the finalizer to finish before shutdown (default 60 seconds, maximum 600).
    pub grace_secs: u64,
}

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

/// Require a known provider, absolute program and 1–900 s deadline. Allow up to 32 arguments of
/// 1024 characters each, no control characters and only `{nodeId}`, `{name}` and `{penNodeId}` placeholders.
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

/// Prefer `machines[node_id]` over `default`. Return `None` if neither exists.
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
