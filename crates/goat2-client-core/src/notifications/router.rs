// Parity-Pair: packages/goat2-client/src/appState/notifications.ts
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::links::{DeepLinkTarget, validate_target};
use crate::preferences::NotificationPrivacyMode;

pub use super::push_normalizer::{
    CanonicalPushRoute, MAX_PUSH_PAYLOAD_BYTES, NormalizedPushNotification,
    normalize_push_payload_json, normalize_push_payload_map,
};

use super::{
    DismissDirective, IncomingNotification, LiveActivityInput, NotificationActionKind,
    NotificationCategory, NotificationDecision, NotificationDecisionReason, NotificationError,
    NotificationTap, PreparedNotification, ProjectedLiveActivity, PushRegistrationRecord,
    PushTokenRegistry, RegisterPushInput, project_live_activity, project_notification_prepared,
};

/// Maximum number of deduplicated notification events retained.
pub const MAX_SEEN_EVENTS: usize = 512;
/// Maximum number of handled tap `notification_id`s retained.
pub const MAX_HANDLED_TAPS: usize = 128;
/// Default per-thread coalesce window for rapid non-urgent alerts (4 seconds).
pub const DEFAULT_COALESCE_WINDOW_MS: u64 = 4_000;
/// Maximum tracked thread timestamps for fatigue suppression.
const MAX_TRACKED_THREADS: usize = 128;
/// Maximum tracked `(environment_id, thread_id)` sweep watermarks for dismissal fencing.
const MAX_TRACKED_DISMISS_THREADS: usize = 256;
/// Maximum tracked `(environment_id, request_id)` exact dismissal records.
const MAX_SEEN_DISMISS_REQUESTS: usize = 512;

/// Outcome of routing a user notification tap against the current environment catalog state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TapRouteOutcome {
    /// Tap resolved to a validated navigation target and `notification_id` was marked handled.
    Routed { target: DeepLinkTarget },
    /// The paired environment catalog is still loading on cold start; `notification_id` was NOT
    /// consumed so the caller can retry once the catalog becomes ready.
    DeferredCatalogNotReady,
    /// This `notification_id` was already routed previously.
    Duplicate,
}

/// Typed, collision-free deduplication key separating alert events from dismiss events.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum EventDedupKey {
    Alert {
        environment_id: Option<String>,
        event_id: String,
    },
    Dismiss {
        environment_id: String,
        event_id: String,
    },
}

/// Typed, collision-free key for per-thread fatigue coalescing.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ThreadFatigueKey {
    environment_id: Option<String>,
    thread_id: Option<String>,
}

/// Typed, collision-free key for per-thread dismissal sweep watermarks.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DismissThreadKey {
    environment_id: String,
    thread_id: String,
}

/// Bounded FIFO set for deterministic deduplication over typed keys.
#[derive(Debug, Clone)]
struct BoundedSeenSet<K: Ord + Clone> {
    max_entries: usize,
    order: VecDeque<K>,
    members: BTreeSet<K>,
}

impl<K: Ord + Clone> BoundedSeenSet<K> {
    fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            order: VecDeque::new(),
            members: BTreeSet::new(),
        }
    }

    /// Record `key`. Returns `true` if newly inserted, `false` if already seen.
    fn insert(&mut self, key: K) -> bool {
        if self.members.contains(&key) {
            return false;
        }
        while self.order.len() >= self.max_entries {
            if let Some(oldest) = self.order.pop_front() {
                self.members.remove(&oldest);
            }
        }
        self.members.insert(key.clone());
        self.order.push_back(key);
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
/// - Typed, collision-free local + remote notification event deduplication
/// - Per-thread fatigue coalescing with [`NotificationCategory::NeedsApproval`] exemption
/// - `B-18` `safe_generic` lock-screen notification & Live Activity projection
/// - Per-thread sweep + per-request cross-device dismissal fencing (bounded)
/// - Cold-start catalog-aware, deduplicated notification tap routing to [`DeepLinkTarget`]
#[derive(Debug, Clone)]
pub struct NotificationCoordinator {
    registry: PushTokenRegistry,
    seen_events: BoundedSeenSet<EventDedupKey>,
    handled_taps: BoundedSeenSet<String>,
    coalesce_window_ms: u64,
    last_thread_delivery_ms: BTreeMap<ThreadFatigueKey, u64>,
    thread_sweep_seq: BTreeMap<DismissThreadKey, u64>,
    thread_sweep_order: VecDeque<DismissThreadKey>,
    seen_dismiss_requests: BoundedSeenSet<(String, String)>,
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
            thread_sweep_seq: BTreeMap::new(),
            thread_sweep_order: VecDeque::new(),
            seen_dismiss_requests: BoundedSeenSet::new(MAX_SEEN_DISMISS_REQUESTS),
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
        let prepared = project_notification_prepared(incoming, privacy_mode)?;
        Ok(self.evaluate_prepared(prepared, now_ms))
    }

    /// Evaluate an opaque [`PreparedNotification`] produced by [`project_notification_prepared`]
    /// (allowing FFI handles to run `FullPreview` redaction outside the coordinator mutex without
    /// weakening the `B-18` privacy boundary).
    pub fn evaluate_prepared(
        &mut self,
        prepared: PreparedNotification,
        now_ms: u64,
    ) -> NotificationDecision {
        let projected = prepared.into_inner();
        let dedup_key = EventDedupKey::Alert {
            environment_id: projected.environment_id.clone(),
            event_id: projected.event_id.clone(),
        };

        if !self.seen_events.insert(dedup_key) {
            return NotificationDecision {
                action: NotificationActionKind::Ignore,
                reason: NotificationDecisionReason::DuplicateEvent,
                projected: None,
            };
        }

        // Urgent approvals (`needs_you`) are NEVER suppressed by non-urgent coalesce windows.
        if projected.category == NotificationCategory::NeedsApproval {
            return NotificationDecision {
                action: NotificationActionKind::Display,
                reason: NotificationDecisionReason::UrgentApprovalExempt,
                projected: Some(projected),
            };
        }

        let thread_key = ThreadFatigueKey {
            environment_id: projected.environment_id.clone(),
            thread_id: projected.thread_id.clone(),
        };

        if let Some(&last_ms) = self.last_thread_delivery_ms.get(&thread_key)
            && now_ms >= last_ms
            && now_ms - last_ms < self.coalesce_window_ms
        {
            return NotificationDecision {
                action: NotificationActionKind::SuppressFatigue,
                reason: NotificationDecisionReason::CoalesceWindow,
                projected: None,
            };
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

        NotificationDecision {
            action: NotificationActionKind::Display,
            reason: NotificationDecisionReason::DeliverNormal,
            projected: Some(projected),
        }
    }

    /// Evaluate a cross-device dismissal frame or silent dismiss push.
    ///
    /// - Identifiers are canonicalized (trimmed) once before validation and storage.
    /// - Thread-wide sweeps (`request_id: None`) fence earlier sweeps and earlier request-level
    ///   dismissals on the **same** `(environment_id, thread_id)`.
    /// - Exact `request_id` dismissals preserve independent requests on the same thread, preserve
    ///   pending thread-wide sweeps, and never suppress unrelated threads in the same environment.
    pub fn evaluate_dismiss(
        &mut self,
        directive: &DismissDirective,
    ) -> Result<NotificationActionKind, NotificationError> {
        let event_id = canonicalize_id("event_id", &directive.event_id)?;
        let environment_id = canonicalize_id("environment_id", &directive.environment_id)?;
        let thread_id = canonicalize_id("thread_id", &directive.thread_id)?;
        let request_id = directive
            .request_id
            .as_deref()
            .map(|r| canonicalize_id("request_id", r))
            .transpose()?;

        if directive.sequence == 0 {
            return Err(NotificationError::InvalidPayload {
                reason: "dismiss sequence must be >= 1".into(),
            });
        }

        let dedup_key = EventDedupKey::Dismiss {
            environment_id: environment_id.clone(),
            event_id,
        };
        if !self.seen_events.insert(dedup_key) {
            return Ok(NotificationActionKind::Ignore);
        }

        let thread_key = DismissThreadKey {
            environment_id: environment_id.clone(),
            thread_id,
        };
        let prev_sweep_seq = self.thread_sweep_seq.get(&thread_key).copied().unwrap_or(0);

        if let Some(req_id) = request_id {
            // A thread-wide sweep at >= this sequence already superseded this request dismissal.
            if directive.sequence <= prev_sweep_seq {
                return Ok(NotificationActionKind::Ignore);
            }
            if !self.seen_dismiss_requests.insert((environment_id, req_id)) {
                return Ok(NotificationActionKind::Ignore);
            }
            return Ok(NotificationActionKind::DismissExisting);
        }

        // Thread-wide sweep: monotonic per `(environment_id, thread_id)`.
        if directive.sequence <= prev_sweep_seq {
            return Ok(NotificationActionKind::Ignore);
        }
        self.record_thread_sweep_seq(thread_key, directive.sequence);
        Ok(NotificationActionKind::DismissExisting)
    }

    fn record_thread_sweep_seq(&mut self, key: DismissThreadKey, sequence: u64) {
        if let Some(existing) = self.thread_sweep_seq.get_mut(&key) {
            *existing = sequence;
            return;
        }
        while self.thread_sweep_seq.len() >= MAX_TRACKED_DISMISS_THREADS {
            if let Some(oldest) = self.thread_sweep_order.pop_front() {
                self.thread_sweep_seq.remove(&oldest);
            } else {
                break;
            }
        }
        self.thread_sweep_order.push_back(key.clone());
        self.thread_sweep_seq.insert(key, sequence);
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

    /// Route a user notification tap to a validated [`DeepLinkTarget`] with cold-start catalog
    /// readiness awareness.
    ///
    /// When `catalog_ready` is `false` and the tap references a specific `environment_id` not yet
    /// in `known_environments`, returns [`TapRouteOutcome::DeferredCatalogNotReady`] without
    /// consuming `notification_id`, so the caller can retry once the paired machine catalog loads.
    pub fn route_tap_with_catalog(
        &mut self,
        tap: &NotificationTap,
        known_environments: &BTreeSet<String>,
        catalog_ready: bool,
    ) -> Result<TapRouteOutcome, NotificationError> {
        let notification_id = canonicalize_id("notification_id", &tap.notification_id)?;
        let env_id = tap
            .environment_id
            .as_deref()
            .map(|v| canonicalize_id("environment_id", v))
            .transpose()?;
        let thread_id = tap
            .thread_id
            .as_deref()
            .map(|v| canonicalize_id("thread_id", v))
            .transpose()?;
        let bot_id = tap
            .bot_id
            .as_deref()
            .map(|v| canonicalize_id("bot_id", v))
            .transpose()?;
        let request_id = tap
            .request_id
            .as_deref()
            .map(|v| canonicalize_id("request_id", v))
            .transpose()?;

        if self.handled_taps.members.contains(&notification_id) {
            return Ok(TapRouteOutcome::Duplicate);
        }

        if !catalog_ready
            && let Some(ref env) = env_id
            && !known_environments.contains(env)
        {
            return Ok(TapRouteOutcome::DeferredCatalogNotReady);
        }

        let known_env = env_id.filter(|env| known_environments.contains(env));

        let target = match (tap.category, known_env) {
            (NotificationCategory::NeedsApproval, Some(env)) => {
                if let Some(req_id) = request_id {
                    DeepLinkTarget::Approval {
                        environment_id: env,
                        request_id: req_id,
                        thread_id,
                    }
                } else if let Some(thr_id) = thread_id {
                    DeepLinkTarget::Thread {
                        environment_id: env,
                        thread_id: thr_id,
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
                if let Some(b_id) = bot_id {
                    DeepLinkTarget::Bot {
                        environment_id: Some(env),
                        bot_id: Some(b_id),
                        task_id: thread_id,
                    }
                } else if let Some(thr_id) = thread_id {
                    DeepLinkTarget::Thread {
                        environment_id: env,
                        thread_id: thr_id,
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
                if let Some(thr_id) = thread_id {
                    DeepLinkTarget::Thread {
                        environment_id: env,
                        thread_id: thr_id,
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

        // Validate the assembled target through the shared deep-link target validator BEFORE
        // consuming `notification_id`, ensuring total consistency with `ColdStartLinkBuffer`.
        validate_target(&target).map_err(|_| NotificationError::InvalidPayload {
            reason: "routed notification target failed deep-link validation".into(),
        })?;

        self.handled_taps.insert(notification_id);
        Ok(TapRouteOutcome::Routed { target })
    }

    /// Convenience wrapper for callers with an already-loaded environment catalog.
    pub fn route_tap(
        &mut self,
        tap: &NotificationTap,
        known_environments: &BTreeSet<String>,
    ) -> Result<Option<DeepLinkTarget>, NotificationError> {
        match self.route_tap_with_catalog(tap, known_environments, true)? {
            TapRouteOutcome::Routed { target } => Ok(Some(target)),
            TapRouteOutcome::Duplicate | TapRouteOutcome::DeferredCatalogNotReady => Ok(None),
        }
    }

    /// Clear transient deduplication, fatigue, and dismiss tracking state (preserving push tokens).
    pub fn reset_transient_state(&mut self) {
        self.seen_events.clear();
        self.handled_taps.clear();
        self.last_thread_delivery_ms.clear();
        self.thread_sweep_seq.clear();
        self.thread_sweep_order.clear();
        self.seen_dismiss_requests.clear();
    }
}

pub(super) fn canonicalize_id(field: &str, raw: &str) -> Result<String, NotificationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err(NotificationError::InvalidPayload {
            reason: format!("`{field}` must be 1..=256 bytes"),
        });
    }
    if trimmed.chars().any(|c| {
        c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#' | '&' | '=' | '%')
    }) || trimmed == "."
        || trimmed == ".."
        || has_residual_path_escape(trimmed)
    {
        return Err(NotificationError::InvalidPayload {
            reason: format!("`{field}` contains forbidden characters"),
        });
    }
    Ok(trimmed.to_owned())
}

pub(super) fn has_residual_path_escape(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            let decoded = ((hi << 4) | lo) as u8;
            if decoded < 0x20 || decoded == 0x7f || matches!(decoded, b'.' | b'/' | b'\\' | b'%') {
                return true;
            }
        }
    }
    false
}
