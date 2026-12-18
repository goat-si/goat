use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::links::DeepLinkTarget;
use crate::preferences::NotificationPrivacyMode;

use super::{
    DismissDirective, IncomingNotification, LiveActivityInput, NotificationActionKind,
    NotificationCategory, NotificationDecision, NotificationDecisionReason, NotificationError,
    NotificationTap, ProjectedLiveActivity, PushRegistrationRecord, PushTokenRegistry,
    RegisterPushInput, project_live_activity, project_notification,
};

/// Maximum number of deduplicated notification `event_id`s retained.
pub const MAX_SEEN_EVENTS: usize = 512;
/// Maximum number of handled tap `notification_id`s retained.
pub const MAX_HANDLED_TAPS: usize = 128;
/// Default per-thread coalesce window for rapid non-urgent alerts (4 seconds).
pub const DEFAULT_COALESCE_WINDOW_MS: u64 = 4_000;
/// Maximum tracked thread timestamps for fatigue suppression.
const MAX_TRACKED_THREADS: usize = 128;

/// Bounded FIFO set for deterministic event/tap deduplication.
#[derive(Debug, Default, Clone)]
struct BoundedSeenSet {
    max_entries: usize,
    order: VecDeque<String>,
    members: BTreeSet<String>,
}

impl BoundedSeenSet {
    fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            order: VecDeque::new(),
            members: BTreeSet::new(),
        }
    }

    /// Record `id`. Returns `true` if newly inserted, `false` if already seen.
    fn insert(&mut self, id: String) -> bool {
        if self.members.contains(&id) {
            return false;
        }
        while self.order.len() >= self.max_entries {
            if let Some(oldest) = self.order.pop_front() {
                self.members.remove(&oldest);
            }
        }
        self.members.insert(id.clone());
        self.order.push_back(id);
        true
    }

    fn clear(&mut self) {
        self.order.clear();
        self.members.clear();
    }
}

/// Stateful, pure deterministic notification & push coordinator (`M1-G`).
///
/// Combines:
/// - Side-by-side-safe [`PushTokenRegistry`] keyed by `(device_id, bundle_id)`
/// - Local + remote notification event deduplication
/// - Per-thread fatigue coalescing with [`NotificationCategory::NeedsApproval`] exemption
/// - `B-18` `safe_generic` lock-screen notification & Live Activity projection
/// - Monotonic cross-device dismiss sequence fencing
/// - Deduplicated notification tap routing to validated [`DeepLinkTarget`]
#[derive(Debug, Clone)]
pub struct NotificationCoordinator {
    registry: PushTokenRegistry,
    seen_events: BoundedSeenSet,
    handled_taps: BoundedSeenSet,
    coalesce_window_ms: u64,
    last_thread_delivery_ms: BTreeMap<String, u64>,
    highest_dismiss_seq_by_env: BTreeMap<String, u64>,
}

impl Default for NotificationCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl NotificationCoordinator {
    pub fn new() -> Self {
        Self::with_coalesce_window_ms(DEFAULT_COALESCE_WINDOW_MS)
    }

    pub fn with_coalesce_window_ms(coalesce_window_ms: u64) -> Self {
        Self {
            registry: PushTokenRegistry::new(),
            seen_events: BoundedSeenSet::new(MAX_SEEN_EVENTS),
            handled_taps: BoundedSeenSet::new(MAX_HANDLED_TAPS),
            coalesce_window_ms,
            last_thread_delivery_ms: BTreeMap::new(),
            highest_dismiss_seq_by_env: BTreeMap::new(),
        }
    }

    /// Borrow the `(device_id, bundle_id)` push token registry.
    pub fn registry(&self) -> &PushTokenRegistry {
        &self.registry
    }

    /// Register or update a push token scoped strictly to `(device_id, bundle_id)`.
    pub fn register_push_token(
        &mut self,
        input: RegisterPushInput,
    ) -> Result<(PushRegistrationRecord, bool), NotificationError> {
        self.registry.register(input)
    }

    /// Rotate an existing push token scoped strictly to `(device_id, bundle_id)`.
    pub fn rotate_push_token(
        &mut self,
        device_id: &str,
        bundle_id: &str,
        new_push_token: &str,
        updated_at_ms: u64,
    ) -> Result<PushRegistrationRecord, NotificationError> {
        self.registry
            .rotate_token(device_id, bundle_id, new_push_token, updated_at_ms)
    }

    /// Unregister only the exact `(device_id, bundle_id)` entry.
    pub fn unregister_push_token(&mut self, device_id: &str, bundle_id: &str) -> bool {
        self.registry.unregister(device_id, bundle_id)
    }

    /// Evaluate an incoming local or remote notification against deduplication, fatigue policy,
    /// and the active lock-screen privacy mode (`B-18`).
    pub fn evaluate_incoming(
        &mut self,
        incoming: &IncomingNotification,
        privacy_mode: NotificationPrivacyMode,
        now_ms: u64,
    ) -> Result<NotificationDecision, NotificationError> {
        // Project and validate payload first so malformed payloads fail before mutating dedup state.
        let projected = project_notification(incoming, privacy_mode)?;
        let dedup_key =
            canonical_event_dedup_key(projected.environment_id.as_deref(), &projected.event_id);

        if !self.seen_events.insert(dedup_key) {
            return Ok(NotificationDecision {
                action: NotificationActionKind::Ignore,
                reason: NotificationDecisionReason::DuplicateEvent,
                projected: None,
            });
        }

        // Urgent approvals (`needs_you`) are NEVER suppressed by non-urgent coalesce windows.
        if projected.category == NotificationCategory::NeedsApproval {
            return Ok(NotificationDecision {
                action: NotificationActionKind::Display,
                reason: NotificationDecisionReason::UrgentApprovalExempt,
                projected: Some(projected),
            });
        }

        let thread_key = format!(
            "{}::{}",
            projected.environment_id.as_deref().unwrap_or("_"),
            projected.thread_id.as_deref().unwrap_or("_")
        );

        if let Some(&last_ms) = self.last_thread_delivery_ms.get(&thread_key)
            && now_ms >= last_ms
            && now_ms - last_ms < self.coalesce_window_ms
        {
            return Ok(NotificationDecision {
                action: NotificationActionKind::SuppressFatigue,
                reason: NotificationDecisionReason::CoalesceWindow,
                projected: None,
            });
        }

        if !self.last_thread_delivery_ms.contains_key(&thread_key)
            && self.last_thread_delivery_ms.len() >= MAX_TRACKED_THREADS
            && let Some(oldest_key) = self
                .last_thread_delivery_ms
                .iter()
                .min_by_key(|(_, ts)| **ts)
                .map(|(k, _)| k.clone())
        {
            self.last_thread_delivery_ms.remove(&oldest_key);
        }
        self.last_thread_delivery_ms.insert(thread_key, now_ms);

        Ok(NotificationDecision {
            action: NotificationActionKind::Display,
            reason: NotificationDecisionReason::DeliverNormal,
            projected: Some(projected),
        })
    }

    /// Evaluate a cross-device dismissal frame or silent dismiss push with monotonic sequence fencing.
    pub fn evaluate_dismiss(
        &mut self,
        directive: &DismissDirective,
    ) -> Result<NotificationActionKind, NotificationError> {
        validate_non_empty_id("event_id", &directive.event_id)?;
        validate_non_empty_id("environment_id", &directive.environment_id)?;
        validate_non_empty_id("thread_id", &directive.thread_id)?;
        if let Some(ref req_id) = directive.request_id {
            validate_non_empty_id("request_id", req_id)?;
        }
        if directive.sequence == 0 {
            return Err(NotificationError::InvalidPayload {
                reason: "dismiss sequence must be >= 1".into(),
            });
        }

        let dedup_key = format!(
            "dismiss::{}::{}",
            directive.environment_id, directive.event_id
        );
        if !self.seen_events.insert(dedup_key) {
            return Ok(NotificationActionKind::Ignore);
        }

        let prev_seq = self
            .highest_dismiss_seq_by_env
            .get(&directive.environment_id)
            .copied()
            .unwrap_or(0);
        if directive.sequence <= prev_seq {
            return Ok(NotificationActionKind::Ignore);
        }

        self.highest_dismiss_seq_by_env
            .insert(directive.environment_id.clone(), directive.sequence);
        Ok(NotificationActionKind::DismissExisting)
    }

    /// Project a lock-screen Live Activity update under `privacy_mode`.
    pub fn evaluate_live_activity(
        &self,
        input: &LiveActivityInput,
        privacy_mode: NotificationPrivacyMode,
    ) -> (NotificationActionKind, ProjectedLiveActivity) {
        let projected = project_live_activity(input, privacy_mode);
        (NotificationActionKind::UpdateLiveActivity, projected)
    }

    /// Route a user notification tap to a validated [`DeepLinkTarget`], deduplicating repeated
    /// deliveries for the same `notification_id`.
    ///
    /// Returns `Ok(None)` if this `notification_id` was already routed.
    pub fn route_tap(
        &mut self,
        tap: &NotificationTap,
        known_environments: &BTreeSet<String>,
    ) -> Result<Option<DeepLinkTarget>, NotificationError> {
        validate_non_empty_id("notification_id", &tap.notification_id)?;
        if let Some(ref env_id) = tap.environment_id {
            validate_non_empty_id("environment_id", env_id)?;
        }
        if let Some(ref thread_id) = tap.thread_id {
            validate_non_empty_id("thread_id", thread_id)?;
        }
        if let Some(ref bot_id) = tap.bot_id {
            validate_non_empty_id("bot_id", bot_id)?;
        }
        if let Some(ref req_id) = tap.request_id {
            validate_non_empty_id("request_id", req_id)?;
        }

        if !self
            .handled_taps
            .insert(tap.notification_id.trim().to_owned())
        {
            return Ok(None);
        }

        let known_env = tap
            .environment_id
            .as_deref()
            .map(str::trim)
            .filter(|env| known_environments.contains(*env))
            .map(str::to_owned);

        let target = match (tap.category, known_env) {
            (NotificationCategory::NeedsApproval, Some(env)) => {
                if let Some(ref req_id) = tap.request_id {
                    DeepLinkTarget::Approval {
                        environment_id: env,
                        request_id: req_id.trim().to_owned(),
                        thread_id: tap.thread_id.as_deref().map(|s| s.trim().to_owned()),
                    }
                } else if let Some(ref thread_id) = tap.thread_id {
                    DeepLinkTarget::Thread {
                        environment_id: env,
                        thread_id: thread_id.trim().to_owned(),
                        message_id: None,
                    }
                } else {
                    DeepLinkTarget::Inbox {
                        environment_id: Some(env),
                        filter: Some("approvals".into()),
                    }
                }
            }
            (NotificationCategory::NeedsApproval, None) => DeepLinkTarget::Inbox {
                environment_id: None,
                filter: Some("approvals".into()),
            },
            (NotificationCategory::BotReply, Some(env)) => {
                if let Some(ref bot_id) = tap.bot_id {
                    DeepLinkTarget::Bot {
                        environment_id: Some(env),
                        bot_id: Some(bot_id.trim().to_owned()),
                        task_id: tap.thread_id.as_deref().map(|s| s.trim().to_owned()),
                    }
                } else if let Some(ref thread_id) = tap.thread_id {
                    DeepLinkTarget::Thread {
                        environment_id: env,
                        thread_id: thread_id.trim().to_owned(),
                        message_id: None,
                    }
                } else {
                    DeepLinkTarget::Bot {
                        environment_id: Some(env),
                        bot_id: None,
                        task_id: None,
                    }
                }
            }
            (_, Some(env)) => {
                if let Some(ref thread_id) = tap.thread_id {
                    DeepLinkTarget::Thread {
                        environment_id: env,
                        thread_id: thread_id.trim().to_owned(),
                        message_id: None,
                    }
                } else {
                    DeepLinkTarget::Inbox {
                        environment_id: Some(env),
                        filter: None,
                    }
                }
            }
            (NotificationCategory::BotReply, None) => DeepLinkTarget::Bot {
                environment_id: None,
                bot_id: None,
                task_id: None,
            },
            (_, None) => DeepLinkTarget::Inbox {
                environment_id: None,
                filter: None,
            },
        };

        Ok(Some(target))
    }

    /// Clear transient deduplication, fatigue, and dismiss tracking state (preserving push tokens).
    pub fn reset_transient_state(&mut self) {
        self.seen_events.clear();
        self.handled_taps.clear();
        self.last_thread_delivery_ms.clear();
        self.highest_dismiss_seq_by_env.clear();
    }
}

fn canonical_event_dedup_key(environment_id: Option<&str>, event_id: &str) -> String {
    match environment_id {
        Some(env) => format!("{env}::{event_id}"),
        None => format!("_::{event_id}"),
    }
}

fn validate_non_empty_id(field: &str, raw: &str) -> Result<(), NotificationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err(NotificationError::InvalidPayload {
            reason: format!("`{field}` must be 1..=256 bytes"),
        });
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7F)
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed == "."
        || trimmed == ".."
    {
        return Err(NotificationError::InvalidPayload {
            reason: format!("`{field}` contains forbidden characters"),
        });
    }
    Ok(())
}
