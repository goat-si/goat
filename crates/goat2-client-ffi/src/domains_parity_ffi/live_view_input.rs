//! UniFFI input action records, enums, and conversions for the `live_view` parity facade.

use std::fmt;

use goat2_client_core::domains::live_view::{
    LiveViewInputAction, LiveViewPointerButton, ValidatedLiveViewInput,
};

use crate::rpc_ffi::FfiRpcRequestSpec;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiLiveViewPointerButton {
    None,
    Left,
    Middle,
    Right,
}

impl From<FfiLiveViewPointerButton> for LiveViewPointerButton {
    fn from(v: FfiLiveViewPointerButton) -> Self {
        match v {
            FfiLiveViewPointerButton::None => Self::None,
            FfiLiveViewPointerButton::Left => Self::Left,
            FfiLiveViewPointerButton::Middle => Self::Middle,
            FfiLiveViewPointerButton::Right => Self::Right,
        }
    }
}

impl From<LiveViewPointerButton> for FfiLiveViewPointerButton {
    fn from(v: LiveViewPointerButton) -> Self {
        match v {
            LiveViewPointerButton::None => Self::None,
            LiveViewPointerButton::Left => Self::Left,
            LiveViewPointerButton::Middle => Self::Middle,
            LiveViewPointerButton::Right => Self::Right,
        }
    }
}

/// Interactive input action crossing UniFFI.
///
/// Custom [`fmt::Debug`] redacts both `TextInput` and `KeyPress` payloads so keystrokes never leak.
#[derive(Clone, PartialEq, uniffi::Enum)]
pub enum FfiLiveViewInputAction {
    Tap {
        x: f64,
        y: f64,
    },
    PointerMove {
        x: f64,
        y: f64,
    },
    PointerDown {
        x: f64,
        y: f64,
        button: FfiLiveViewPointerButton,
    },
    PointerUp {
        x: f64,
        y: f64,
        button: FfiLiveViewPointerButton,
    },
    Scroll {
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
    },
    Swipe {
        start_x: f64,
        start_y: f64,
        end_x: f64,
        end_y: f64,
        duration_ms: u32,
    },
    TextInput {
        text: String,
    },
    KeyPress {
        key: String,
        down: bool,
    },
    HistoryNavigate {
        back: bool,
    },
}

impl fmt::Debug for FfiLiveViewInputAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Avoid cloning secret keystroke/text strings while reusing `LiveViewInputAction`'s
        // canonical redacted Debug formatting.
        match self {
            Self::TextInput { text } => {
                write!(f, "TextInput {{ text: <{} bytes> }}", text.len())
            }
            Self::KeyPress { down, .. } => fmt::Debug::fmt(
                &LiveViewInputAction::KeyPress {
                    key: String::new(),
                    down: *down,
                },
                f,
            ),
            other => fmt::Debug::fmt(&LiveViewInputAction::from(other.clone()), f),
        }
    }
}

impl From<FfiLiveViewInputAction> for LiveViewInputAction {
    fn from(v: FfiLiveViewInputAction) -> Self {
        match v {
            FfiLiveViewInputAction::Tap { x, y } => Self::Tap { x, y },
            FfiLiveViewInputAction::PointerMove { x, y } => Self::PointerMove { x, y },
            FfiLiveViewInputAction::PointerDown { x, y, button } => Self::PointerDown {
                x,
                y,
                button: button.into(),
            },
            FfiLiveViewInputAction::PointerUp { x, y, button } => Self::PointerUp {
                x,
                y,
                button: button.into(),
            },
            FfiLiveViewInputAction::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            } => Self::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            },
            FfiLiveViewInputAction::Swipe {
                start_x,
                start_y,
                end_x,
                end_y,
                duration_ms,
            } => Self::Swipe {
                start_x,
                start_y,
                end_x,
                end_y,
                duration_ms,
            },
            FfiLiveViewInputAction::TextInput { text } => Self::TextInput { text },
            FfiLiveViewInputAction::KeyPress { key, down } => Self::KeyPress { key, down },
            FfiLiveViewInputAction::HistoryNavigate { back } => Self::HistoryNavigate { back },
        }
    }
}

impl From<LiveViewInputAction> for FfiLiveViewInputAction {
    fn from(v: LiveViewInputAction) -> Self {
        match v {
            LiveViewInputAction::Tap { x, y } => Self::Tap { x, y },
            LiveViewInputAction::PointerMove { x, y } => Self::PointerMove { x, y },
            LiveViewInputAction::PointerDown { x, y, button } => Self::PointerDown {
                x,
                y,
                button: button.into(),
            },
            LiveViewInputAction::PointerUp { x, y, button } => Self::PointerUp {
                x,
                y,
                button: button.into(),
            },
            LiveViewInputAction::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            } => Self::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            },
            LiveViewInputAction::Swipe {
                start_x,
                start_y,
                end_x,
                end_y,
                duration_ms,
            } => Self::Swipe {
                start_x,
                start_y,
                end_x,
                end_y,
                duration_ms,
            },
            LiveViewInputAction::TextInput { text } => Self::TextInput { text },
            LiveViewInputAction::KeyPress { key, down } => Self::KeyPress { key, down },
            LiveViewInputAction::HistoryNavigate { back } => Self::HistoryNavigate { back },
        }
    }
}

/// Validated, clamped live-view input returned across UniFFI.
/// Both `clamped_action` and `request` implement redacted `Debug`.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiValidatedLiveViewInput {
    pub session_id: String,
    pub clamped_action: FfiLiveViewInputAction,
    pub was_clamped: bool,
    pub request: FfiRpcRequestSpec,
}

impl From<ValidatedLiveViewInput> for FfiValidatedLiveViewInput {
    fn from(v: ValidatedLiveViewInput) -> Self {
        Self {
            session_id: v.session_id,
            clamped_action: v.clamped_action.into(),
            was_clamped: v.was_clamped,
            request: v.request.into(),
        }
    }
}
