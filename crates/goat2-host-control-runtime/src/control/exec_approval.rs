//! Control-plane runtime wiring for exec approvals, `RuntimeMode` ceiling intersection,
//! narrowed-turn steer validation, container pre-start bind-mount revalidation, and
//! sleep-wake-fenced PID reservations (Layer 6, zero `goat2-host-core` line growth).

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use goat2_contracts::RuntimeMode;
use goat2_host_kit::exec_concurrency::{ExecutionConcurrencyGate, ExecutionLane, ExecutionPermit};
use goat2_host_kit::pid_wake_guard::{PidWakeGuardError, PidWakeRegistry, PidWakeReservation};
use goat2_host_kit::sleep_monitor::SleepEventBus;
use goat2_sandbox::{
    AllowOnceGrant, AllowOnceRegistry, ApprovalDecision, ContainerBindMountSpec,
    ContainerLifecycleGate, ContainerMountError, ExecApprovalError, ExecExecutionMode,
    ExecRejectionTracker, FilesystemAskGrant, FilesystemAskOutcome, ImmutableExecGrant,
    PermissionCeiling, ReviewerDecision, SanitizedReviewerInput, TurnPermissionState,
    sanitize_reviewer_payload,
};
use serde_json::Value;

/// Convert a wire [`RuntimeMode`] into a fail-closed [`PermissionCeiling`].
pub fn runtime_mode_to_ceiling(mode: &RuntimeMode) -> PermissionCeiling {
    match mode {
        RuntimeMode::ApprovalRequired => PermissionCeiling::ApprovalRequired,
        RuntimeMode::AutoAcceptEdits => PermissionCeiling::AutoAcceptEdits,
        RuntimeMode::Auto => PermissionCeiling::Auto,
        RuntimeMode::FullAccess => PermissionCeiling::FullAccess,
        RuntimeMode::Unknown(raw) => PermissionCeiling::Unknown(raw.clone()),
    }
}

/// Convert a [`PermissionCeiling`] back into a wire [`RuntimeMode`] (unknown fails closed to
/// [`RuntimeMode::ApprovalRequired`]).
pub fn ceiling_to_runtime_mode(ceiling: &PermissionCeiling) -> RuntimeMode {
    match ceiling {
        PermissionCeiling::ApprovalRequired | PermissionCeiling::Unknown(_) => {
            RuntimeMode::ApprovalRequired
        }
        PermissionCeiling::AutoAcceptEdits => RuntimeMode::AutoAcceptEdits,
        PermissionCeiling::Auto => RuntimeMode::Auto,
        PermissionCeiling::FullAccess => RuntimeMode::FullAccess,
    }
}

/// Intersect sender and target [`RuntimeMode`] ceilings fail-closed (`min(sender, target)`).
pub fn intersect_runtime_modes(sender: &RuntimeMode, target: &RuntimeMode) -> RuntimeMode {
    let intersected = PermissionCeiling::intersect(
        runtime_mode_to_ceiling(sender),
        runtime_mode_to_ceiling(target),
    );
    ceiling_to_runtime_mode(&intersected)
}

/// Maximum number of active turn ceilings retained in [`ControlExecPolicyGate`].
pub const DEFAULT_MAX_TRACKED_TURNS: usize = 4096;

#[derive(Debug, Default)]
struct BoundedTurnCeilings {
    entries: HashMap<String, TurnPermissionState>,
    order: VecDeque<String>,
    max_entries: usize,
}

impl BoundedTurnCeilings {
    fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            max_entries: max_entries.max(1),
        }
    }

    fn insert(&mut self, turn_id: String, state: TurnPermissionState) {
        if !self.entries.contains_key(&turn_id) {
            while self.entries.len() >= self.max_entries {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    break;
                }
            }
            self.order.push_back(turn_id.clone());
        }
        self.entries.insert(turn_id, state);
    }

    fn get(&self, turn_id: &str) -> Option<&TurnPermissionState> {
        self.entries.get(turn_id)
    }

    fn get_mut(&mut self, turn_id: &str) -> Option<&mut TurnPermissionState> {
        self.entries.get_mut(turn_id)
    }

    fn remove(&mut self, turn_id: &str) {
        if self.entries.remove(turn_id).is_some() {
            self.order.retain(|k| k != turn_id);
        }
    }
}

/// Control-plane exec security & resilience coordinator owned above `goat2-host-core`.
#[derive(Debug)]
pub struct ControlExecPolicyGate {
    turns: Mutex<BoundedTurnCeilings>,
    approvals: Mutex<AllowOnceRegistry>,
    rejections: Mutex<ExecRejectionTracker>,
    concurrency: ExecutionConcurrencyGate,
    sleep_bus: Arc<SleepEventBus>,
    pid_guards: Mutex<PidWakeRegistry>,
}

impl Default for ControlExecPolicyGate {
    fn default() -> Self {
        Self::new(goat2_host_kit::sleep_monitor::global_sleep_event_bus())
    }
}

/// Process-global control-plane exec policy gate backed by the shared OS sleep event bus.
pub fn global_control_exec_policy_gate() -> &'static ControlExecPolicyGate {
    static GLOBAL: OnceLock<ControlExecPolicyGate> = OnceLock::new();
    GLOBAL.get_or_init(ControlExecPolicyGate::default)
}

impl ControlExecPolicyGate {
    pub fn new(sleep_bus: Arc<SleepEventBus>) -> Self {
        Self {
            turns: Mutex::new(BoundedTurnCeilings::new(DEFAULT_MAX_TRACKED_TURNS)),
            approvals: Mutex::new(AllowOnceRegistry::new()),
            rejections: Mutex::new(ExecRejectionTracker::new()),
            concurrency: ExecutionConcurrencyGate::new(),
            sleep_bus,
            pid_guards: Mutex::new(PidWakeRegistry::new()),
        }
    }

    /// Begin tracking a turn's monotonic permission ceiling from `min(sender, target)`.
    pub fn start_turn(
        &self,
        turn_id: &str,
        sender: &RuntimeMode,
        target: &RuntimeMode,
    ) -> RuntimeMode {
        let initial = PermissionCeiling::intersect(
            runtime_mode_to_ceiling(sender),
            runtime_mode_to_ceiling(target),
        );
        let mode = ceiling_to_runtime_mode(&initial);
        let mut turns = self
            .turns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        turns.insert(turn_id.to_owned(), TurnPermissionState::new(initial));
        mode
    }

    /// Monotonically narrow an active turn's permission ceiling.
    pub fn narrow_turn(&self, turn_id: &str, ceiling: &RuntimeMode) -> Option<RuntimeMode> {
        let mut turns = self
            .turns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = turns.get_mut(turn_id)?;
        let narrowed = state.narrow(runtime_mode_to_ceiling(ceiling));
        Some(ceiling_to_runtime_mode(&narrowed))
    }

    /// Validate that a steer does not elevate an active (especially narrowed) turn.
    pub fn validate_turn_steer(
        &self,
        turn_id: &str,
        requested: &RuntimeMode,
    ) -> Result<(), ExecApprovalError> {
        let turns = self
            .turns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(state) = turns.get(turn_id) else {
            return Err(ExecApprovalError::InvalidInput(format!(
                "unknown active turn {turn_id:?}"
            )));
        };
        state.validate_steer(runtime_mode_to_ceiling(requested))
    }

    /// Return the effective [`RuntimeMode`] for `turn_id` intersected with any narrowed turn
    /// ceiling registered on this gate (`min(registered_ceiling, requested)`). If `turn_id` has
    /// no active narrowed ceiling entry, returns `requested` unchanged.
    pub fn effective_turn_mode(&self, turn_id: &str, requested: &RuntimeMode) -> RuntimeMode {
        let turns = self
            .turns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match turns.get(turn_id) {
            Some(state) => {
                let effective = PermissionCeiling::intersect(
                    state.effective_ceiling(),
                    runtime_mode_to_ceiling(requested),
                );
                ceiling_to_runtime_mode(&effective)
            }
            None => requested.clone(),
        }
    }

    /// Finish tracking `turn_id`.
    pub fn finish_turn(&self, turn_id: &str) {
        let mut turns = self
            .turns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        turns.remove(turn_id);
    }

    /// Build a sealed [`ImmutableExecGrant`] for a control-plane execution.
    pub fn build_exec_grant(
        &self,
        grant_id: &str,
        sender: &RuntimeMode,
        target: &RuntimeMode,
        cwd: &Path,
        allow_unsandboxed: bool,
        script_sha256: Option<String>,
    ) -> Result<ImmutableExecGrant, ExecApprovalError> {
        ImmutableExecGrant::new(
            grant_id,
            runtime_mode_to_ceiling(sender),
            runtime_mode_to_ceiling(target),
            cwd,
            allow_unsandboxed,
            script_sha256,
        )
    }

    /// Register a login-shell allow-once approval.
    pub fn register_allow_once(&self, grant: AllowOnceGrant) -> Result<(), ExecApprovalError> {
        let mut reg = self
            .approvals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reg.register(grant)
    }

    /// Consume and verify an allow-once approval before execution.
    pub fn consume_allow_once(
        &self,
        approval_id: &str,
        cwd: &Path,
        script_bytes: Option<&[u8]>,
        mode: ExecExecutionMode,
    ) -> Result<AllowOnceGrant, ExecApprovalError> {
        let mut reg = self
            .approvals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reg.consume_and_verify(approval_id, cwd, script_bytes, mode)
    }

    /// Turn a person's answer about paths outside the workspace into grants for one run. Paths the
    /// policy allows anyway need none. Any other outcome, and any path no approval may open, is an
    /// error.
    pub fn grant_filesystem_asks(
        &self,
        decisions: Vec<ApprovalDecision>,
        outcome: FilesystemAskOutcome,
    ) -> Result<Vec<FilesystemAskGrant>, ExecApprovalError> {
        decisions
            .into_iter()
            .filter_map(|decision| FilesystemAskGrant::from_answer(decision, outcome).transpose())
            .collect()
    }

    /// Sanitize an automated exec reviewer payload (stripping all raw conversation transcripts).
    pub fn sanitize_reviewer_input(
        &self,
        raw: &Value,
    ) -> Result<SanitizedReviewerInput, ExecApprovalError> {
        sanitize_reviewer_payload(raw)
    }

    /// Record a rejection without ever auto-promoting after repeated rejections.
    pub fn record_rejection(&self, thread_id: &str, command_key: &str) -> ReviewerDecision {
        let mut tracker = self
            .rejections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        tracker.record_rejection(thread_id, command_key)
    }

    /// Create a container bind-mount lifecycle gate requiring fresh revalidation before every start.
    pub fn create_container_mount_gate(
        &self,
        specs: Vec<ContainerBindMountSpec>,
        allowed_roots: Vec<std::path::PathBuf>,
    ) -> Result<ContainerLifecycleGate, ContainerMountError> {
        ContainerLifecycleGate::create(specs, allowed_roots)
    }

    /// Acquire a non-screen (cap 4) or single-screen (cap 1) execution permit.
    pub async fn acquire_execution_permit(
        &self,
        lane: ExecutionLane,
    ) -> Result<ExecutionPermit, goat2_host_kit::exec_concurrency::ConcurrencyError> {
        self.concurrency.acquire(lane).await
    }

    /// Reserve a child PID fenced to the current sleep-bus wake epoch.
    pub fn reserve_pid(
        &self,
        key: &str,
        pid: u32,
        identity: &str,
    ) -> Result<(), PidWakeGuardError> {
        let reservation =
            PidWakeReservation::reserve_live(pid, identity, self.sleep_bus.wake_epoch())?;
        let mut guards = self
            .pid_guards
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guards.insert(key, reservation)
    }

    /// Verify a reserved PID before signaling or waking it across potential system sleep/wake.
    pub fn verify_pid_before_wake(
        &self,
        key: &str,
        probe_identity: impl FnOnce(u32) -> Option<String>,
    ) -> Result<u32, PidWakeGuardError> {
        let mut guards = self
            .pid_guards
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guards.verify_before_wake(key, self.sleep_bus.wake_epoch(), probe_identity)
    }

    /// Release a reserved PID after clean reap.
    pub fn release_pid(&self, key: &str) {
        let mut guards = self
            .pid_guards
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = guards.release(key);
    }

    pub fn sleep_bus(&self) -> &Arc<SleepEventBus> {
        &self.sleep_bus
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_host_kit::sleep_monitor::SystemSleepEvent;

    #[test]
    fn control_exec_policy_gate_enforces_narrowed_turn_steer_and_wake_fenced_pids() {
        assert_eq!(
            intersect_runtime_modes(&RuntimeMode::FullAccess, &RuntimeMode::ApprovalRequired),
            RuntimeMode::ApprovalRequired
        );
        assert_eq!(
            intersect_runtime_modes(
                &RuntimeMode::FullAccess,
                &RuntimeMode::Unknown("mystery".into())
            ),
            RuntimeMode::ApprovalRequired
        );

        let bus = Arc::new(SleepEventBus::new());
        let gate = ControlExecPolicyGate::new(bus.clone());

        let initial = gate.start_turn(
            "turn-1",
            &RuntimeMode::FullAccess,
            &RuntimeMode::AutoAcceptEdits,
        );
        assert_eq!(initial, RuntimeMode::AutoAcceptEdits);
        assert!(
            gate.validate_turn_steer("turn-1", &RuntimeMode::FullAccess)
                .is_err()
        );

        let narrowed = gate
            .narrow_turn("turn-1", &RuntimeMode::ApprovalRequired)
            .unwrap();
        assert_eq!(narrowed, RuntimeMode::ApprovalRequired);
        assert!(matches!(
            gate.validate_turn_steer("turn-1", &RuntimeMode::AutoAcceptEdits),
            Err(ExecApprovalError::TurnCeilingEscalationDenied { .. })
        ));
        assert!(
            gate.validate_turn_steer("turn-1", &RuntimeMode::ApprovalRequired)
                .is_ok()
        );
        // Effective turn mode intersects any narrowed turn ceiling so FullAccess bypass cannot escalate.
        assert_eq!(
            gate.effective_turn_mode("turn-1", &RuntimeMode::FullAccess),
            RuntimeMode::ApprovalRequired
        );
        assert_eq!(
            gate.effective_turn_mode("untracked-turn", &RuntimeMode::FullAccess),
            RuntimeMode::FullAccess
        );

        // PID reservation survives matching identity on a live PID and fails closed on reuse after sleep/wake.
        let my_pid = std::process::id();
        gate.reserve_pid("worker-1", my_pid, "start-100 helper")
            .unwrap();
        bus.publish(SystemSleepEvent::WillSleep);
        bus.publish(SystemSleepEvent::DidWake {
            sleep_duration: None,
        });
        assert!(matches!(
            gate.verify_pid_before_wake("worker-1", |_| Some("start-999 other".into())),
            Err(PidWakeGuardError::PidReusedAfterWake { pid, .. }) if pid == my_pid
        ));
        assert_eq!(
            gate.verify_pid_before_wake("worker-1", |_| Some("start-100 helper".into()))
                .unwrap(),
            my_pid
        );
        gate.release_pid("worker-1");
        assert!(
            gate.verify_pid_before_wake("worker-1", |_| Some("start-100 helper".into()))
                .is_err()
        );
    }

    #[test]
    fn only_a_persons_approval_grants_an_asked_path() {
        use goat2_sandbox::FilesystemAskAccess;

        let gate = ControlExecPolicyGate::default();
        let ask = || ApprovalDecision::Ask {
            matched_rules: Vec::new(),
            requested_path: "/srv/data".into(),
            access: FilesystemAskAccess::Read,
        };
        let granted = gate
            .grant_filesystem_asks(
                vec![ApprovalDecision::Allow, ask()],
                FilesystemAskOutcome::ApprovedByPerson,
            )
            .unwrap();
        assert_eq!(granted.len(), 1, "an allowed path needs no grant");
        assert_eq!(granted[0].path(), Path::new("/srv/data"));
        for outcome in [
            FilesystemAskOutcome::Declined,
            FilesystemAskOutcome::TimedOut,
            FilesystemAskOutcome::NonInteractive,
        ] {
            let err = gate
                .grant_filesystem_asks(vec![ask()], outcome)
                .unwrap_err();
            assert_eq!(err.code(), "filesystem_ask_denied");
        }
        let never = ApprovalDecision::Deny {
            path: "/home/a/.ssh".into(),
            reason: "a credential store".into(),
        };
        let approved = FilesystemAskOutcome::ApprovedByPerson;
        assert!(
            gate.grant_filesystem_asks(vec![ask(), never], approved)
                .is_err()
        );
    }
}
