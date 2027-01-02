//! Results of the actor's own background reads and writes (`Internal` messages).

mod goal;
mod turn_dispatch;

use super::*;

impl Actor {
    /// Report native limits as `ProviderUsage` and routed response headers as `ProviderUsageRouted`
    /// without an account ID.
    pub(super) fn report_usage(&mut self) {
        let instance = goat2_contracts::ProviderInstanceId::new(self.instance.clone());
        match self.usage_route {
            UsageRouteState::Native => {
                if let Some(usage) = self.usage.changed(&instance, now_ms()) {
                    self.emit(EngineEvent::ProviderUsage { usage });
                }
            }
            UsageRouteState::Routed => {
                if let Some(mut usage) = self.usage.changed(&instance, now_ms())
                    && !usage.windows.is_empty()
                {
                    usage.account_id = None;
                    self.emit(EngineEvent::ProviderUsageRouted { usage });
                }
            }
            UsageRouteState::Pending | UsageRouteState::Unread => {}
        }
    }

    pub(self) async fn drain_inbound(&mut self) -> bool {
        while let Ok(inbound) = self.inbound.try_recv() {
            Box::pin(self.on_inbound_event(Some(inbound))).await;
            if self.exited {
                return false;
            }
        }
        true
    }

    pub(self) fn begin_guarding(&mut self) {
        if let Some(dispatch) = self.dispatch.as_mut() {
            dispatch.phase = DispatchPhase::Guarding {
                listed: false,
                quiet_wait: None,
                refused_steer: None,
                recheck: None,
                failed_reads: 0,
            };
        }
    }

    fn on_usage_route(&mut self, route: Option<crate::probe::UsageRoute>) {
        match route {
            Some(crate::probe::UsageRoute::Native) => {
                self.usage_route = UsageRouteState::Native;
                self.report_usage();
            }
            Some(crate::probe::UsageRoute::Routed(named)) => {
                // Drop pre-route limits before publishing routed usage so only the endpoint's
                // live response headers populate its windows.
                self.usage.clear();
                self.usage_route = UsageRouteState::Routed;
                let instance = goat2_contracts::ProviderInstanceId::new(self.instance.clone());
                self.emit(EngineEvent::ProviderUsageRouted {
                    usage: goat2_usage::codex::usage::unavailable_snapshot(
                        &instance,
                        crate::items::rfc3339_ms(now_ms()),
                        Some(format!(
                            "Routed through {named}: the Codex sign-in's own limits do not apply"
                        )),
                    ),
                });
            }
            None => {
                // Whether the sign-in's limits gate this session is unknown: what the host
                // held is replaced, so no banner shows limits that may not apply.
                self.usage_route = UsageRouteState::Unread;
                let instance = goat2_contracts::ProviderInstanceId::new(self.instance.clone());
                self.emit(EngineEvent::ProviderUsage {
                    usage: goat2_usage::codex::usage::unavailable_snapshot(
                        &instance,
                        crate::items::rfc3339_ms(now_ms()),
                        Some(
                            "Codex configuration unreadable: the sign-in's limits may not apply"
                                .to_owned(),
                        ),
                    ),
                });
            }
        }
    }

    pub(super) async fn on_internal(&mut self, internal: Internal) {
        match internal {
            Internal::HooksListed { result } => self.on_hooks_listed(result),
            Internal::TerminalsListed {
                generation,
                answers,
            } => self
                .terminals
                .answered(generation, &answers, Instant::now()),
            Internal::PersistenceInterrupt {
                ticket,
                turn_id,
                accepted,
                reply,
            } => self.on_persistence_interrupt(ticket, turn_id, accepted, reply),
            Internal::GoalRead { revision, result } => self.on_goal_read(revision, result).await,
            Internal::GoalActivated {
                generation,
                goal_rev,
                result,
            } => self.on_goal_activated(generation, goal_rev, result).await,
            Internal::GoalControlAnswer {
                attempt,
                mutation,
                result,
            } => {
                self.on_goal_control_answer(attempt, mutation, result).await;
            }
            Internal::DirectGoalControlAnswered {
                id,
                generation,
                goal_rev,
                action,
                host_turn,
                result,
            } => {
                self.on_direct_goal_control_answered(
                    id, generation, goal_rev, action, host_turn, result,
                )
                .await;
            }
            Internal::TurnsListed { status_gen, result } => {
                self.on_turns_listed(status_gen, result).await;
            }
            Internal::TurnStartAnswered {
                attempt,
                ticket,
                result,
            } => {
                if self.dispatch.as_ref().is_some_and(|d| {
                    d.attempt == attempt && d.settings.model_selection.persistence_mode().is_some()
                }) {
                    // A different run's start or late reply may already be queued.
                    if !self.drain_inbound().await {
                        return;
                    }
                }
                self.on_turn_start_answer(attempt, ticket, result).await;
            }
            Internal::CompactAnswered {
                attempt,
                ticket,
                result,
            } => self.on_compact_answered(attempt, ticket, result).await,
            Internal::AudioSupportCached {
                ticket,
                model,
                supported,
            } => {
                self.audio.complete_warm(
                    self.rejected.credential_ticket(&self.instance),
                    ticket,
                    model,
                    supported,
                );
            }
            Internal::ConfigRead {
                ticket,
                audio_supported,
                attempt,
                supported,
                summary,
                native_code_mode,
            } => {
                self.on_config_read(
                    ticket,
                    audio_supported,
                    attempt,
                    supported,
                    summary,
                    native_code_mode,
                )
                .await;
            }
            Internal::UsageRead { generation, read } => {
                // `account/rateLimits/read` always queries the native ChatGPT backend, never a
                // custom/routed endpoint: drop it once the session is known to be routed.
                if self.usage_route == UsageRouteState::Routed {
                    return;
                }
                if let Some(read) = read {
                    self.usage.on_read(generation, *read);
                    self.report_usage();
                }
            }
            Internal::UsageRoute { route } => self.on_usage_route(route),
            Internal::AdoptAnswered {
                attempt,
                ticket,
                result,
            } => self.on_adopt_answer(attempt, ticket, result).await,
            Internal::StatusRead { status_gen, quiet } => {
                self.on_status_read(status_gen, quiet).await;
            }
            Internal::GoalPaused { goal } => self.on_goal_paused(goal),
            Internal::SteerAnswered { steer, result } => {
                self.on_steer_answered(steer, result).await;
            }
            Internal::CatalogRefreshed { generation, models } => {
                if self.catalog_refresh.on_refreshed(
                    generation,
                    models.clone(),
                    Instant::now(),
                    self.options.catalog_refresh_debounce,
                ) && let Some(models) = models
                {
                    self.model_catalog_cache.record_models(
                        &self.instance,
                        self.catalog_reconnect_epoch,
                        models,
                    );
                }
            }
        }
    }
}
