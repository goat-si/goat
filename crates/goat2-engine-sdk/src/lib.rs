//! Native Pi, OmO and Muse drivers for GOAT.
//!
//! Each session runs in its own engine process and process group.

pub mod attachments;
pub mod capabilities;
pub mod catalog;
/// Redaction of engine events and diagnostics.
pub mod event_redaction;
mod inline_image;
mod jsonl;
pub mod muse;
pub mod pi;
pub mod process;
mod terminal;
mod translator;

pub use attachments::AttachmentResolver;
pub use muse::MuseFactory;
pub use pi::{PiFactory, PiProfile};

/// Core safe provider-failure categories shared across native SDK drivers (Muse, OpenCode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SafeFailureCategory {
    Auth,
    UsageLimit,
    Billing,
    ModelNotFound,
}

/// Fixed user-facing failure text and wire metadata emitted instead of raw provider error bodies.
#[derive(Debug, PartialEq, Eq)]
pub struct SafeFailure {
    pub message: String,
    pub kind: &'static str,
    pub auth: bool,
}

/// Fixed safe sentences for core failure categories (`apps/engine-helper/src/failures.ts:62-68`).
pub fn safe_failure(engine: &str, category: SafeFailureCategory) -> SafeFailure {
    let (message, kind, auth) = match category {
        SafeFailureCategory::Auth => (
            format!("{engine} sign-in required: the provider rejected the credentials."),
            "provider_error",
            true,
        ),
        SafeFailureCategory::UsageLimit => (
            format!("{engine} usage limit reached."),
            "usage_limit",
            false,
        ),
        SafeFailureCategory::Billing => (
            format!("{engine} stopped: the provider account needs billing or credits."),
            "provider_error",
            false,
        ),
        SafeFailureCategory::ModelNotFound => (
            format!("{engine} stopped: the selected model was not found."),
            "provider_error",
            false,
        ),
    };
    SafeFailure {
        message,
        kind,
        auth,
    }
}

/// Extracts the companion [goat2_engine_api::EngineEvent::UsageLimited] event implied by a
/// completed `usage_limit` error item, normalizing any reported `reset_at` via
/// `normalize_reset_at`.
pub fn usage_limited_event(
    event: &goat2_engine_api::EngineEvent,
    normalize_reset_at: impl FnOnce(&str) -> Option<String>,
) -> Option<goat2_engine_api::EngineEvent> {
    let goat2_engine_api::EngineEvent::ItemCompleted { turn_id, item, .. } = event else {
        return None;
    };
    match &item.body {
        goat2_contracts::TurnItemBody::Error { failure, .. }
            if failure.class == goat2_contracts::ProviderFailureClass::UsageLimit =>
        {
            Some(goat2_engine_api::EngineEvent::UsageLimited {
                turn_id: Some(turn_id.clone()),
                message: failure.message.clone(),
                reset_at: failure
                    .reset_at
                    .as_ref()
                    .and_then(Option::as_deref)
                    .and_then(normalize_reset_at),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod shared_failure_tests {
    use super::{SafeFailure, SafeFailureCategory, safe_failure, usage_limited_event};
    use goat2_contracts::{
        ItemId, ProviderFailure, ProviderFailureClass, ThreadId, TurnItem, TurnItemBody,
        TurnItemStatus,
    };
    use goat2_engine_api::EngineEvent;

    #[test]
    fn safe_failure_formats_all_core_categories() {
        assert_eq!(
            safe_failure("Muse", SafeFailureCategory::Auth),
            SafeFailure {
                message: "Muse sign-in required: the provider rejected the credentials.".into(),
                kind: "provider_error",
                auth: true,
            }
        );
        assert_eq!(
            safe_failure("OpenCode", SafeFailureCategory::UsageLimit),
            SafeFailure {
                message: "OpenCode usage limit reached.".into(),
                kind: "usage_limit",
                auth: false,
            }
        );
        assert_eq!(
            safe_failure("Muse", SafeFailureCategory::Billing),
            SafeFailure {
                message: "Muse stopped: the provider account needs billing or credits.".into(),
                kind: "provider_error",
                auth: false,
            }
        );
        assert_eq!(
            safe_failure("OpenCode", SafeFailureCategory::ModelNotFound),
            SafeFailure {
                message: "OpenCode stopped: the selected model was not found.".into(),
                kind: "provider_error",
                auth: false,
            }
        );
    }

    #[test]
    fn usage_limited_event_projects_usage_limit_errors_and_normalizes_reset_at() {
        let make_event =
            |class: ProviderFailureClass, reset_at: Option<String>| EngineEvent::ItemCompleted {
                turn_id: "turn-1".into(),
                locator: None,
                item: Box::new(TurnItem {
                    id: ItemId::from("err-1"),
                    thread_id: ThreadId::new("thr-1"),
                    run_id: None,
                    provider_thread_id: None,
                    provider_turn_id: Some("turn-1".into()),
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: 0,
                    status: TurnItemStatus::Failed,
                    title: None,
                    started_at: None,
                    completed_at: None,
                    updated_at: "2026-12-29T00:00:00.000Z".into(),
                    body: TurnItemBody::Error {
                        failure: ProviderFailure {
                            class,
                            message: "Muse usage limit reached.".into(),
                            code: None,
                            retryable: Some(true),
                            reset_at: reset_at.map(Some),
                            log: None,
                        },
                        retry: None,
                    },
                }),
            };

        let non_limit = make_event(ProviderFailureClass::ProviderError, None);
        assert!(usage_limited_event(&non_limit, |s| Some(s.to_owned())).is_none());

        let limit = make_event(
            ProviderFailureClass::UsageLimit,
            Some("2026-12-29T12:00:00Z".into()),
        );
        assert!(matches!(
            usage_limited_event(&limit, |s| Some(s.to_owned())),
            Some(EngineEvent::UsageLimited {
                turn_id: Some(ref turn),
                ref message,
                reset_at: Some(ref ts),
            }) if turn == "turn-1" && message == "Muse usage limit reached." && ts == "2026-12-29T12:00:00Z"
        ));
        assert!(matches!(
            usage_limited_event(&limit, |_| None),
            Some(EngineEvent::UsageLimited {
                turn_id: Some(ref turn),
                reset_at: None,
                ..
            }) if turn == "turn-1"
        ));
    }
}
