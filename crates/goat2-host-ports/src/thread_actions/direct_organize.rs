//! Card decisions for the direct (non-actor) pin and archive MCP actions.
use crate::api::{ErrorCode, SurfaceResult};
use crate::core::cross_thread::runtime_mode_exceeds;
use goat2_contracts::{
    LogEvent, RuntimeMode, ThreadCard, ThreadChanged, ThreadOrganizeInput as Action,
};

/// A main thread's archive stamp also identifies the side chats to restore.
pub struct Cascade {
    pub archive: bool,
    stamp: String,
}

impl Cascade {
    pub fn side_change(&self, side: &ThreadCard, ceiling: &RuntimeMode) -> Vec<LogEvent> {
        if runtime_mode_exceeds(ceiling, &side.engine.runtime_mode)
            || if self.archive {
                side.archived_at.is_some()
            } else {
                side.archived_at.as_ref() != Some(&self.stamp)
            }
        {
            return vec![];
        }
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            archived_at: Some(self.archive.then(|| self.stamp.clone())),
            ..Default::default()
        }))]
    }
}

/// Before touching the primary thread, check each side the cascade would change.
/// The callback is lazy so a pin never enumerates other cards.
pub fn denied_side(
    main: &ThreadCard,
    archive: bool,
    ceiling: &RuntimeMode,
    cards: impl FnOnce() -> Vec<ThreadCard>,
) -> Option<SurfaceResult> {
    if main.side_chat_of.is_some() {
        return None;
    }
    let side = cards().into_iter().find(|side| {
        side.side_chat_of.as_ref() == Some(&main.id)
            && if archive {
                side.archived_at.is_none()
            } else {
                main.archived_at.is_some() && side.archived_at == main.archived_at
            }
            && runtime_mode_exceeds(ceiling, &side.engine.runtime_mode)
    })?;
    Some(SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "runtime_mode_escalation_denied",
        format!(
            "Side chat {} of thread {} runs in {} mode, above caller ceiling {}; nothing was changed.",
            side.id,
            main.id,
            side.engine.runtime_mode.as_str(),
            ceiling.as_str()
        ),
        false,
    ))
}

#[derive(Default)]
pub struct Decision {
    pub refusal: Option<SurfaceResult>,
    pub cascade: Option<Cascade>,
}

impl Decision {
    pub fn events(
        &mut self,
        action: &Action,
        card: &ThreadCard,
        ceiling: &RuntimeMode,
    ) -> Vec<LogEvent> {
        if runtime_mode_exceeds(ceiling, &card.engine.runtime_mode) {
            self.refusal = Some(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Thread {} runs in {} mode, above caller ceiling {}.",
                    card.id,
                    card.engine.runtime_mode.as_str(),
                    ceiling.as_str()
                ),
                false,
            ));
            return vec![];
        }
        let change = match action {
            Action::Pin { .. } => {
                if card.archived_at.is_some() {
                    self.refusal = Some(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        format!("Thread {} is archived.", card.id),
                        false,
                    ));
                    return vec![];
                }
                let Some(change) = super::pin_change(card, None, super::now_ms()) else {
                    return vec![];
                };
                change
            }
            Action::Unpin { .. } => {
                if card.pinned_at.is_none() && card.pin_order_key.is_none() {
                    return vec![];
                }
                ThreadChanged {
                    pinned_at: Some(None),
                    pin_order_key: Some(None),
                    ..Default::default()
                }
            }
            Action::Archive { .. } | Action::Unarchive { .. } => {
                let archive = matches!(action, Action::Archive { .. });
                if card.archived_at.is_some() == archive {
                    return vec![];
                }
                let stamp = if card.side_chat_of.is_some() {
                    archive.then(crate::util::now_rfc3339)
                } else {
                    let stamp = card.archived_at.clone().unwrap_or_else(|| {
                        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
                    });
                    self.cascade = Some(Cascade {
                        archive,
                        stamp: stamp.clone(),
                    });
                    archive.then_some(stamp)
                };
                ThreadChanged {
                    archived_at: Some(stamp),
                    ..Default::default()
                }
            }
            _ => unreachable!("only pin and archive actions reach direct organize"),
        };
        vec![LogEvent::ThreadChanged(Box::new(change))]
    }
}
