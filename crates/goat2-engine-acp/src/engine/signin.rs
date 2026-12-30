//! [SigninPending]: a start that failed after the agent sent a sign-in link.

use std::sync::PoisonError;

use super::*;

/// A start that failed after the agent sent the person a sign-in link (final review finding 7).
/// v1 hands such a link to the provider's runtime coordinator, which outlives the failed start
/// (registry adapter.ts:425-436; the probe keeps it too, probe.ts:461-487). GOAT 2 hands it to
/// the host as a session-scoped `AuthRequired` on this handle, so it stays until the person
/// resolves it or the session stops. The turn that caused the start is declined with the start
/// error; a later turn starts the agent again and then runs on it.
pub(super) struct SigninPending {
    factory: AcpEngineFactory,
    spec: SessionSpec,
    /// P0-01.8: the session's gate ([EngineFactory::start_gated]), for the later start.
    session_gate: Option<Arc<dyn SendGate>>,
    /// [EngineSession::set_goat_turn], for the agent a later start brings up.
    goat_turn: Mutex<Option<String>>,
    events: mpsc::UnboundedSender<EngineEvent>,
    /// The start error, answered to the first turn.
    error: Mutex<Option<String>>,
    /// The agent once a later start worked.
    live: Mutex<Option<Arc<AcpSession>>>,
    stopped: AtomicBool,
    /// The host stopped the start in flight before its turn was known (`interrupt("")`) while
    /// the agent was still starting: the start is declined once the agent is up.
    start_stopped: AtomicBool,
    /// One start at a time.
    starting: tokio::sync::Mutex<()>,
}

impl SigninPending {
    pub(super) fn handle(
        factory: AcpEngineFactory,
        spec: SessionSpec,
        session_gate: Option<Arc<dyn SendGate>>,
        error: EngineError,
        links: Vec<EngineEvent>,
    ) -> EngineHandle {
        let (events, rx) = mpsc::unbounded_channel();
        for link in links {
            let _ = events.send(link);
        }
        // A resumable session stays the card's pointer; without one there is none yet.
        let engine_ref = spec.resume.clone().unwrap_or_else(|| EngineRef {
            driver: factory.flavor.engine_driver(),
            id: String::new(),
        });
        EngineHandle {
            session: Box::new(Self {
                factory,
                spec,
                session_gate,
                goat_turn: Mutex::default(),
                events,
                error: Mutex::new(Some(error.to_string())),
                live: Mutex::new(None),
                stopped: AtomicBool::new(false),
                start_stopped: AtomicBool::new(false),
                starting: tokio::sync::Mutex::new(()),
            }),
            events: rx,
            engine_ref,
        }
    }

    pub(super) fn live(&self) -> Option<Arc<AcpSession>> {
        self.live
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// [EngineSession::start_turn]; P0-01.8: the start goes through the session's gate (a
    /// refusal starts no agent and declines with SEND_REFUSED), the turn through `gate`.
    pub(super) async fn start_turn_with(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let starting = self.starting.lock().await;
        // Consume this turn's goatTurn so a declined/stopped start never leaks it to a later turn.
        let goat_turn = self
            .goat_turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if self.stopped.load(Ordering::SeqCst) {
            return TurnStartResult::Declined {
                reason: "the agent process has ended".into(),
            };
        }
        // A new start: a stop sent before it belongs to an earlier start.
        self.start_stopped.store(false, Ordering::SeqCst);
        if let Some(live) = self.live() {
            drop(starting);
            return live
                .start_turn_stoppable(
                    inputs,
                    settings,
                    gate,
                    Some(&self.start_stopped),
                    Some(goat_turn),
                )
                .await;
        }
        if let Some(reason) = self
            .error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            return TurnStartResult::Declined { reason };
        }
        match self
            .factory
            .start_inner_gated(self.spec.clone(), self.session_gate.clone())
            .await
        {
            Ok(started) => {
                let live = Arc::new(started.session);
                *self.live.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&live));
                let mut agent_events = started.events;
                let events = self.events.clone();
                tokio::spawn(async move {
                    while let Some(event) = agent_events.recv().await {
                        if events.send(event).is_err() {
                            return;
                        }
                    }
                });
                drop(starting);
                live.start_turn_stoppable(
                    inputs,
                    settings,
                    gate,
                    Some(&self.start_stopped),
                    Some(goat_turn),
                )
                .await
            }
            Err(failure) if is_refusal(&failure.error) => TurnStartResult::Declined {
                reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            },
            Err(failure) => {
                for link in signin_links(failure.events) {
                    let _ = self.events.send(link);
                }
                TurnStartResult::Declined {
                    reason: failure.error.to_string(),
                }
            }
        }
    }

    async fn start_continuation_with(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let goat_turn = self
            .goat_turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(live) = self.live() else {
            return TurnStartResult::Declined {
                reason: "the agent has not started".into(),
            };
        };
        let res = match gate {
            Some(gate) => {
                live.start_continuation_gated(key, inputs, settings, Some(gate))
                    .await
            }
            None => live.start_continuation(key, inputs, settings).await,
        };
        if matches!(res, TurnStartResult::Accepted { .. }) {
            live.set_goat_turn(goat_turn);
        }
        res
    }
}

#[async_trait]
impl EngineSession for SigninPending {
    fn reports_turn_started(&self) -> bool {
        true
    }
    fn set_goat_turn(&self, goat_turn: Option<String>) {
        if goat_turn.is_none()
            && let Some(live) = self.live()
        {
            live.set_goat_turn(None);
        }
        *self
            .goat_turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = goat_turn;
    }
    fn live_capabilities(&self) -> Option<ProviderCapabilities> {
        self.live()?.live_capabilities()
    }
    async fn native_skill_snapshot(
        &self,
    ) -> Result<Option<Arc<goat2_engine_api::NativeSkillSnapshot>>, EngineError> {
        match self.live() {
            Some(live) => live.native_skill_snapshot().await,
            None => Ok(None),
        }
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_with(inputs, settings, None).await
    }

    /// P0-01.8: as [AcpSession], and the later start goes through the session's gate.
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.start_turn_with(inputs, settings, gate).await
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        match self.live() {
            Some(live) => live.steer(turn_id, inputs).await,
            None => SteerResult::Declined {
                reason: "the agent has not started".into(),
            },
        }
    }

    async fn interject_withdraw(
        &self,
        interject_id: &str,
    ) -> Result<goat2_engine_api::InterjectWithdrawal, EngineError> {
        match self.live() {
            Some(live) => live.interject_withdraw(interject_id).await,
            None => Err(EngineError::Unavailable("the agent has not started".into())),
        }
    }

    async fn stop_subagent(&self, target_id: &str) -> Result<(), EngineError> {
        match self.live() {
            Some(live) => live.stop_subagent(target_id).await,
            None => Err(EngineError::Unavailable("the agent has not started".into())),
        }
    }

    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_continuation_with(key, inputs, settings, None)
            .await
    }

    async fn start_continuation_gated(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.start_continuation_with(key, inputs, settings, gate)
            .await
    }

    async fn withdraw_memory(
        &self,
        replacement: Option<goat2_engine_api::Instructions>,
    ) -> Result<(), EngineError> {
        match self.live() {
            Some(live) => live.withdraw_memory(replacement).await,
            None => Ok(()),
        }
    }

    async fn read_item(
        &self,
        locator: &goat2_contracts::EngineItemLocator,
    ) -> Result<goat2_contracts::TurnItem, EngineError> {
        match self.live() {
            Some(live) => live.read_item(locator).await,
            None => Err(EngineError::Unavailable("the agent has not started".into())),
        }
    }

    fn running_program(&self) -> Option<goat2_engine_api::RunningProgram> {
        self.live().and_then(|live| live.running_program())
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        // The host's stop during a start names no turn. It is recorded here first and then passed
        // to the live session: the live start reads this record when it marks itself in flight,
        // under its state lock, so a stop on either side of the handoff stops it.
        if turn_id.is_empty() {
            self.start_stopped.store(true, Ordering::SeqCst);
        }
        match self.live() {
            Some(live) => live.interrupt(turn_id).await,
            None => Ok(()),
        }
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        match self.live() {
            Some(live) => live.answer_request(key, answer).await,
            None => Err(EngineError::Unavailable(format!("no open request {key}"))),
        }
    }

    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        match self.live() {
            Some(live) => live.set_config(settings).await,
            // The next start applies the turn's settings.
            None => Ok(()),
        }
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        self.live().and_then(|live| live.group_rss_bytes())
    }

    fn uses_os_group_rss(&self) -> bool {
        self.live().is_some_and(|live| live.uses_os_group_rss())
    }

    fn process_group_id(&self) -> Option<i32> {
        self.live().and_then(|live| live.process_group_id())
    }

    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        match self.live() {
            Some(live) => live.read_subagent_detail(item_id).await,
            None => Ok(None),
        }
    }

    fn program_status(&self) -> goat2_engine_api::ProgramStatus {
        self.live()
            .map_or(goat2_engine_api::ProgramStatus::Unknown, |live| {
                live.program_status()
            })
    }

    fn is_exited(&self) -> bool {
        self.stopped.load(Ordering::SeqCst) || self.live().is_some_and(|live| live.is_exited())
    }

    /// Part 4 P4-D: the agent started after the sign-in decides (session/load or session/resume);
    /// with none running there is no process for the idle reclaim to stop.
    fn is_resumable(&self) -> bool {
        self.live().is_some_and(|live| live.is_resumable())
    }

    fn has_pending_background_work(&self) -> bool {
        self.live()
            .is_some_and(|live| live.has_pending_background_work())
    }

    async fn shutdown(&self) {
        let _starting = self.starting.lock().await;
        *self
            .goat_turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        match self.live() {
            Some(live) => {
                live.set_goat_turn(None);
                live.shutdown().await;
            }
            None => {
                let _ = self.events.send(EngineEvent::Exited {
                    reason: "shutdown".into(),
                });
            }
        }
    }

    async fn shutdown_for_idle_reclaim(&self) {
        let _starting = self.starting.lock().await;
        *self
            .goat_turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        match self.live() {
            Some(live) => {
                live.set_goat_turn(None);
                live.shutdown_for_idle_reclaim().await;
            }
            None => {
                let _ = self.events.send(EngineEvent::Exited {
                    reason: "idle".into(),
                });
            }
        }
    }

    /// The live session's hard teardown; before the agent started, the same as [Self::shutdown].
    async fn force_shutdown(&self, reason: &str) {
        *self
            .goat_turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        match self.live() {
            Some(live) => {
                self.stopped.store(true, Ordering::SeqCst);
                live.set_goat_turn(None);
                live.force_shutdown(reason).await
            }
            None => self.shutdown().await,
        }
    }
}
