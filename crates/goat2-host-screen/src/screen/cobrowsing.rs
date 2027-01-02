//! Turn-less co-browsing state machine for shared human/agent browser tabs.
//!
//! Coordinates:
//! - Implicit takeover on first qualifying human input (`inUse = true`, `turn += 1` aborting
//!   in-flight agent actions) while ignoring mouse hover (`pointermove` without buttons) and bare
//!   modifier keys.
//! - Action-typed inactivity decay timers: 10s click/action, 20s typing/composition, 3s
//!   scroll/copy (scroll-only without bumping `deeds`), and 60s while a mouse button is held or
//!   an unanswered JS dialog / file picker opened during the user's turn remains open (never
//!   auto-returning while that dialog/picker stays open).
//! - Instant yield on sending a new user chat message to the owning thread.
//! - Agent read/wait blocking up to 25s (`agentWaiting: true`) vs immediate `browser_control_paused`
//!   refusal for mutating calls, one-time `browser_page_used` guard when `deeds > known`, and
//!   scroll-only invalidation of raw `(x, y)` coordinates while preserving valid DOM refs.
//! - Login/2FA auto-return after all sign-in/OTP fields disappear for >= 3s post-user-action,
//!   strictly excluding checkout, payment, and order-review pages.

pub mod detectors;

pub use detectors::{
    classify_live_view_input, has_signin_or_otp_fields, is_checkout_or_payment_page,
    is_copy_shortcut, is_modifier_only_key,
};

use goat2_contracts::ThreadId;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

/// Decay after click, navigation, or atomic user action (10s).
pub const DECAY_ACTION_MS: u64 = 10_000;
/// Decay after typing or IME composition (20s).
pub const DECAY_TYPING_MS: u64 = 20_000;
/// Decay after scroll or copy (3s).
pub const DECAY_SCROLL_COPY_MS: u64 = 3_000;
/// Hold decay while a mouse button is held or a user-turn dialog/file picker is open (60s).
pub const DECAY_HOLD_MS: u64 = 60_000;
/// Maximum duration read-only/wait agent calls block waiting for control return (25s).
pub const AGENT_READ_WAIT_MAX_MS: u64 = 25_000;
/// Duration sign-in/2FA fields must stay absent after user action before auto-returning (3s).
pub const LOGIN_CLEAR_AUTO_RETURN_MS: u64 = 3_000;

/// Error code returned immediately when a mutating call arrives while `inUse == true` (or when a
/// read-only call's 25s wait cap expires).
pub const CODE_CONTROL_PAUSED: &str = "browser_control_paused";
/// One-time error code returned on the agent's first non-read action after human mutations
/// (`deeds > known`), requiring a fresh observation.
pub const CODE_PAGE_USED: &str = "browser_page_used";

/// Human input events classified for turn-less co-browsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HumanInputEvent {
    /// Mouse move with no buttons pressed (or probe). Must NEVER take or extend control.
    Hover,
    /// Standalone modifier keydown (`Shift`, `Control`, `Alt`, `Meta`, etc.). Must NEVER take or
    /// extend control.
    ModifierKeyDown,
    /// Pointer button pressed down. `buttons != 0` arms the 60s hold until `PointerUp`.
    PointerDown { buttons: u8 },
    /// Pointer move; `buttons == 0` is ignored as hover, `buttons != 0` extends 60s hold.
    PointerMove { buttons: u8 },
    /// Pointer button released; `buttons == 0` ends held-button state and sets 10s action decay.
    PointerUp { buttons: u8 },
    /// Atomic click or generic user action (10s decay, bumps `deeds`).
    Click,
    /// Non-modifier keydown (20s decay, bumps `deeds`, unless copy chord -> 3s no `deeds` bump).
    KeyDown { key: String, modifiers: u8 },
    /// Text insertion or IME composition (20s decay, bumps `deeds`).
    TextOrComposition,
    /// Wheel scroll (3s decay, scroll-only: does NOT bump `deeds`, DOES bump `scroll_gen`).
    Wheel,
    /// Clipboard copy (3s decay, does NOT bump `deeds` or `scroll_gen`).
    Copy,
    /// User-driven browser navigation, back/forward, or reload (10s decay, bumps `deeds`).
    Navigation,
    /// An unanswered JS dialog opened during the user's turn (60s hold, never auto-returns while open).
    UserDialogOpened,
    /// The user's JS dialog closed (clears dialog hold, sets 10s decay).
    UserDialogClosed,
    /// A file picker opened during the user's turn (60s hold, never auto-returns while open).
    UserFilePickerOpened,
    /// The user's file picker closed (clears file-picker hold, sets 10s decay).
    UserFilePickerClosed,
    /// Explicit handover takeover (e.g., sign-in/2FA or payment handoff).
    ExplicitTakeover {
        signin_handover: bool,
        checkout_locked: bool,
    },
    /// Local desktop browser ownership reported via `BrowserTabOwner::Human`. Local desktop's own
    /// `Input.ts` enforces 10s/20s/3s/60s decay and explicit takeovers, so host decay never fires.
    LocalDesktopOwned,
}

/// Whether an agent tab call is read-only/wait (blocks up to 25s while `inUse`) or mutating
/// (refused immediately with `browser_control_paused`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentCallClass {
    ReadWait,
    Mutating,
}

/// Synchronous result of feeding a human input event into [TabCobrowsingState].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HumanInputOutcome {
    pub ignored: bool,
    pub took_control: bool,
    pub in_use: bool,
    pub turn: u64,
    pub deeds: u64,
    pub scroll_gen: u64,
    pub decay_until_ms: Option<u64>,
}

/// Gate decision for an incoming agent tab call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentGateDecision {
    Allow,
    WaitForReturn { max_wait_ms: u64 },
    ControlPaused,
    PageUsed,
    StaleCoordinates,
}

/// Result of polling a page during an explicit sign-in/2FA handover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginPollOutcome {
    NotArmed,
    BlockedCheckout,
    WaitingForUserAction,
    WaitingForSigninFields,
    WaitingForOpenHold,
    FieldsStillPresent,
    ClearingCountdown { remaining_ms: u64 },
    AutoReturned,
}

/// Atomic result of checking whether a scheduled decay timer should release control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecayExpiryOutcome {
    Expired,
    Reschedule {
        delay_ms: u64,
        turn: u64,
        deadline_ms: u64,
    },
    NoOp,
}

/// Published snapshot of one tab's co-browsing state for async watchers and diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CobrowsingSnapshot {
    pub in_use: bool,
    pub agent_waiting: bool,
    pub turn: u64,
    pub deeds: u64,
    pub known_deeds: u64,
    pub scroll_gen: u64,
    pub known_scroll_gen: u64,
    pub decay_until_ms: Option<u64>,
    pub user_dialog_open: bool,
    pub user_file_picker_open: bool,
    pub pointer_held: bool,
    pub explicit_signin_handover: bool,
    pub checkout_locked: bool,
    pub local_desktop_owned: bool,
}

/// Pure, clock-injected turn-less co-browsing FSM for a single browser tab.
#[derive(Debug, Clone, Default)]
pub struct TabCobrowsingState {
    in_use: bool,
    turn: u64,
    deeds: u64,
    known_deeds: u64,
    scroll_gen: u64,
    known_scroll_gen: u64,
    decay_until_ms: Option<u64>,
    pointer_held: bool,
    user_dialog_open: bool,
    user_file_picker_open: bool,
    explicit_signin_handover: bool,
    signin_saw_fields: bool,
    signin_user_acted: bool,
    signin_fields_clear_since_ms: Option<u64>,
    checkout_locked: bool,
    local_desktop_owned: bool,
    probed_decay_owned: bool,
    last_runtime_tab_id: Option<String>,
    waiting_agents: usize,
}

impl TabCobrowsingState {
    pub fn snapshot(&self) -> CobrowsingSnapshot {
        CobrowsingSnapshot {
            in_use: self.in_use,
            agent_waiting: self.waiting_agents > 0,
            turn: self.turn,
            deeds: self.deeds,
            known_deeds: self.known_deeds,
            scroll_gen: self.scroll_gen,
            known_scroll_gen: self.known_scroll_gen,
            decay_until_ms: self.decay_until_ms,
            user_dialog_open: self.user_dialog_open,
            user_file_picker_open: self.user_file_picker_open,
            pointer_held: self.pointer_held,
            explicit_signin_handover: self.explicit_signin_handover,
            checkout_locked: self.checkout_locked,
            local_desktop_owned: self.local_desktop_owned,
        }
    }

    pub fn is_in_use(&mut self, now_ms: u64) -> bool {
        self.tick(now_ms);
        self.in_use
    }

    pub fn has_blocking_open_hold(&self) -> bool {
        self.user_dialog_open || self.user_file_picker_open
    }

    pub fn is_scroll_only_since_observe(&self) -> bool {
        self.deeds == self.known_deeds && self.scroll_gen > self.known_scroll_gen
    }

    fn ignored_outcome(&self) -> HumanInputOutcome {
        HumanInputOutcome {
            ignored: true,
            took_control: false,
            in_use: self.in_use,
            turn: self.turn,
            deeds: self.deeds,
            scroll_gen: self.scroll_gen,
            decay_until_ms: self.decay_until_ms,
        }
    }

    fn active_outcome(&self, took_control: bool) -> HumanInputOutcome {
        HumanInputOutcome {
            ignored: false,
            took_control,
            in_use: self.in_use,
            turn: self.turn,
            deeds: self.deeds,
            scroll_gen: self.scroll_gen,
            decay_until_ms: self.decay_until_ms,
        }
    }

    /// Evaluates inactivity decay at `now_ms`. Returns `true` if `in_use` transitioned to `false`.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        self.tick_inner(now_ms, false)
    }

    fn tick_inner(&mut self, now_ms: u64, allow_probed_expiry: bool) -> bool {
        if !self.in_use {
            return false;
        }
        // Unanswered JS dialogs / file pickers opened during the user's turn NEVER auto-return.
        if self.user_dialog_open || self.user_file_picker_open {
            let floor = now_ms.saturating_add(DECAY_HOLD_MS);
            self.decay_until_ms = Some(self.decay_until_ms.map_or(floor, |cur| cur.max(floor)));
            return false;
        }
        if self.checkout_locked || self.explicit_signin_handover || self.local_desktop_owned {
            return false;
        }
        // When live_control owns a probed decay timer for this tab, only the post-probe
        // `try_expire_decay` path may expire `in_use` (never a concurrent reader or mutator).
        if self.probed_decay_owned && !allow_probed_expiry {
            return false;
        }
        if let Some(until) = self.decay_until_ms
            && now_ms >= until
        {
            self.in_use = false;
            self.pointer_held = false;
            self.decay_until_ms = None;
            self.probed_decay_owned = false;
            return true;
        }
        false
    }

    /// Feeds one human input event into the FSM at `now_ms`.
    pub fn on_human_input(&mut self, now_ms: u64, event: HumanInputEvent) -> HumanInputOutcome {
        self.tick(now_ms);
        match event {
            HumanInputEvent::Hover | HumanInputEvent::ModifierKeyDown => {
                return self.ignored_outcome();
            }
            HumanInputEvent::PointerMove { buttons: 0 } => {
                return self.ignored_outcome();
            }
            HumanInputEvent::KeyDown { ref key, modifiers } => {
                if is_modifier_only_key(key) {
                    return self.ignored_outcome();
                }
                if is_copy_shortcut(key, modifiers) {
                    return self.on_human_input(now_ms, HumanInputEvent::Copy);
                }
            }
            HumanInputEvent::PointerUp { buttons } => {
                if !self.in_use {
                    return self.ignored_outcome();
                }
                if buttons == 0 {
                    self.pointer_held = false;
                    if !self.has_blocking_open_hold()
                        && !self.explicit_signin_handover
                        && !self.checkout_locked
                    {
                        self.decay_until_ms = Some(now_ms.saturating_add(DECAY_ACTION_MS));
                    }
                }
                return self.active_outcome(false);
            }
            HumanInputEvent::UserDialogClosed => {
                if !self.user_dialog_open && !self.in_use {
                    return self.ignored_outcome();
                }
                self.user_dialog_open = false;
                self.deeds = self.deeds.saturating_add(1);
                self.scroll_gen = self.scroll_gen.saturating_add(1);
                if self.explicit_signin_handover {
                    self.signin_user_acted = true;
                    self.signin_fields_clear_since_ms = None;
                }
                if !self.has_blocking_open_hold()
                    && !self.pointer_held
                    && !self.explicit_signin_handover
                    && !self.checkout_locked
                {
                    self.decay_until_ms = Some(now_ms.saturating_add(DECAY_ACTION_MS));
                }
                return self.active_outcome(false);
            }
            HumanInputEvent::UserFilePickerClosed => {
                if !self.user_file_picker_open && !self.in_use {
                    return self.ignored_outcome();
                }
                self.user_file_picker_open = false;
                self.deeds = self.deeds.saturating_add(1);
                self.scroll_gen = self.scroll_gen.saturating_add(1);
                if self.explicit_signin_handover {
                    self.signin_user_acted = true;
                    self.signin_fields_clear_since_ms = None;
                }
                if !self.has_blocking_open_hold()
                    && !self.pointer_held
                    && !self.explicit_signin_handover
                    && !self.checkout_locked
                {
                    self.decay_until_ms = Some(now_ms.saturating_add(DECAY_ACTION_MS));
                }
                return self.active_outcome(false);
            }
            _ => {}
        }

        let was_in_use = self.in_use;
        self.in_use = true;
        let took_control = !was_in_use;
        if took_control || matches!(event, HumanInputEvent::ExplicitTakeover { .. }) {
            self.turn = self.turn.saturating_add(1);
        }

        if !matches!(event, HumanInputEvent::LocalDesktopOwned) {
            self.local_desktop_owned = false;
        }

        let (decay_ms, mutates, scrolls, is_user_action) = match event {
            HumanInputEvent::PointerDown { buttons } => {
                if buttons != 0 {
                    self.pointer_held = true;
                }
                let decay = if self.pointer_held {
                    DECAY_HOLD_MS
                } else {
                    DECAY_ACTION_MS
                };
                (decay, true, true, true)
            }
            HumanInputEvent::PointerMove { buttons } => {
                debug_assert!(buttons != 0);
                self.pointer_held = true;
                (DECAY_HOLD_MS, !was_in_use, true, true)
            }
            HumanInputEvent::Click | HumanInputEvent::Navigation => {
                (DECAY_ACTION_MS, true, true, true)
            }
            HumanInputEvent::KeyDown { .. } | HumanInputEvent::TextOrComposition => {
                (DECAY_TYPING_MS, true, true, true)
            }
            HumanInputEvent::Wheel => (DECAY_SCROLL_COPY_MS, false, true, true),
            HumanInputEvent::Copy => (DECAY_SCROLL_COPY_MS, false, false, true),
            HumanInputEvent::UserDialogOpened => {
                self.user_dialog_open = true;
                (DECAY_HOLD_MS, true, true, true)
            }
            HumanInputEvent::UserFilePickerOpened => {
                self.user_file_picker_open = true;
                (DECAY_HOLD_MS, true, true, true)
            }
            HumanInputEvent::ExplicitTakeover {
                signin_handover,
                checkout_locked,
            } => {
                if checkout_locked {
                    self.checkout_locked = true;
                    self.explicit_signin_handover = false;
                    self.signin_saw_fields = false;
                    self.signin_fields_clear_since_ms = None;
                } else if signin_handover {
                    self.explicit_signin_handover = true;
                    self.signin_saw_fields = false;
                    self.signin_user_acted = false;
                    self.signin_fields_clear_since_ms = None;
                }
                (DECAY_ACTION_MS, false, false, false)
            }
            HumanInputEvent::LocalDesktopOwned => {
                self.local_desktop_owned = true;
                (DECAY_ACTION_MS, true, true, true)
            }
            HumanInputEvent::Hover
            | HumanInputEvent::ModifierKeyDown
            | HumanInputEvent::PointerUp { .. }
            | HumanInputEvent::UserDialogClosed
            | HumanInputEvent::UserFilePickerClosed => unreachable!("handled above"),
        };

        if mutates {
            self.deeds = self.deeds.saturating_add(1);
        }
        if scrolls {
            self.scroll_gen = self.scroll_gen.saturating_add(1);
        }
        if is_user_action && self.explicit_signin_handover {
            self.signin_user_acted = true;
            self.signin_fields_clear_since_ms = None;
        }

        if self.checkout_locked || self.explicit_signin_handover || self.local_desktop_owned {
            self.decay_until_ms = None;
        } else {
            let effective_decay = if self.has_blocking_open_hold() || self.pointer_held {
                DECAY_HOLD_MS
            } else {
                decay_ms
            };
            let next_deadline = now_ms.saturating_add(effective_decay);
            self.decay_until_ms = Some(if was_in_use {
                self.decay_until_ms
                    .map_or(next_deadline, |cur| cur.max(next_deadline))
            } else {
                next_deadline
            });
        }

        self.active_outcome(took_control)
    }

    /// Immediately yields human control back to the agent (e.g., user sent a new chat message to
    /// the owning thread or explicitly released control).
    pub fn yield_control(&mut self) -> bool {
        let had_hold = self.in_use
            || self.explicit_signin_handover
            || self.checkout_locked
            || self.local_desktop_owned
            || self.user_dialog_open
            || self.user_file_picker_open
            || self.pointer_held;
        self.in_use = false;
        self.pointer_held = false;
        self.user_dialog_open = false;
        self.user_file_picker_open = false;
        self.decay_until_ms = None;
        self.explicit_signin_handover = false;
        self.signin_saw_fields = false;
        self.signin_user_acted = false;
        self.signin_fields_clear_since_ms = None;
        self.checkout_locked = false;
        self.local_desktop_owned = false;
        self.probed_decay_owned = false;
        had_hold
    }

    /// Yields human control ONLY when the tab is not protected by an explicit payment/checkout
    /// lock or an active sign-in handover (used by viewer disconnects and desktop Agent hand-back).
    pub fn yield_if_not_locked(&mut self) -> bool {
        if self.checkout_locked || self.explicit_signin_handover {
            return false;
        }
        self.yield_control()
    }

    /// Clears explicit handover locks (sign-in/2FA or checkout) when a handoff request is
    /// dismissed, declined, cancelled, or expired, arming normal action decay if still in use so
    /// the agent is never permanently locked out.
    pub fn clear_explicit_handover(&mut self, now_ms: u64) -> Option<u64> {
        let was_locked = self.explicit_signin_handover || self.checkout_locked;
        self.explicit_signin_handover = false;
        self.signin_saw_fields = false;
        self.signin_user_acted = false;
        self.signin_fields_clear_since_ms = None;
        self.checkout_locked = false;
        if !was_locked || !self.in_use || self.local_desktop_owned {
            return None;
        }
        if self.has_blocking_open_hold() || self.pointer_held {
            let until = now_ms.saturating_add(DECAY_HOLD_MS);
            self.decay_until_ms = Some(until);
            return Some(until);
        }
        let until = now_ms.saturating_add(DECAY_ACTION_MS);
        self.decay_until_ms = Some(until);
        Some(until)
    }

    /// Evaluates whether an agent call may proceed, must wait (up to 25s for reads), or must be
    /// refused (`browser_control_paused`, one-time `browser_page_used`, or `StaleCoordinates`).
    pub fn check_agent_call(
        &mut self,
        now_ms: u64,
        class: AgentCallClass,
        uses_raw_coords: bool,
    ) -> AgentGateDecision {
        self.tick(now_ms);
        if self.in_use {
            return match class {
                AgentCallClass::ReadWait => AgentGateDecision::WaitForReturn {
                    max_wait_ms: AGENT_READ_WAIT_MAX_MS,
                },
                AgentCallClass::Mutating => AgentGateDecision::ControlPaused,
            };
        }
        if class == AgentCallClass::ReadWait {
            return AgentGateDecision::Allow;
        }
        if self.deeds > self.known_deeds {
            // One-time guard per human mutation episode: fails once with browser_page_used.
            self.known_deeds = self.deeds;
            return AgentGateDecision::PageUsed;
        }
        if uses_raw_coords && self.scroll_gen > self.known_scroll_gen {
            return AgentGateDecision::StaleCoordinates;
        }
        AgentGateDecision::Allow
    }

    /// Marks that the agent completed a fresh DOM observation while `!in_use`.
    pub fn mark_observed(&mut self, now_ms: u64) -> bool {
        self.tick(now_ms);
        if self.in_use {
            return false;
        }
        self.known_deeds = self.deeds;
        self.known_scroll_gen = self.scroll_gen;
        true
    }

    /// Marks that the agent completed a fresh screenshot while `!in_use`, refreshing raw
    /// coordinate validity without clearing an unacknowledged `deeds > known_deeds` DOM mutation.
    pub fn mark_screenshot_observed(&mut self, now_ms: u64) -> bool {
        self.tick(now_ms);
        if self.in_use {
            return false;
        }
        self.known_scroll_gen = self.scroll_gen;
        true
    }

    /// Polls page state during an explicit sign-in/2FA handover. Auto-returns once all password
    /// and OTP/2FA fields disappear for >= 3s after user action. NEVER auto-returns on checkout,
    /// payment, or order-review pages.
    pub fn poll_signin_return(
        &mut self,
        now_ms: u64,
        url: Option<&str>,
        page: &Value,
    ) -> LoginPollOutcome {
        if !self.explicit_signin_handover || !self.in_use {
            return LoginPollOutcome::NotArmed;
        }
        if self.checkout_locked || is_checkout_or_payment_page(url, page) {
            self.signin_fields_clear_since_ms = None;
            return LoginPollOutcome::BlockedCheckout;
        }
        if has_signin_or_otp_fields(page) {
            self.signin_saw_fields = true;
            self.signin_fields_clear_since_ms = None;
            return LoginPollOutcome::FieldsStillPresent;
        }
        if !self.signin_saw_fields {
            self.signin_fields_clear_since_ms = None;
            return LoginPollOutcome::WaitingForSigninFields;
        }
        if !self.signin_user_acted {
            return LoginPollOutcome::WaitingForUserAction;
        }
        if self.has_blocking_open_hold() || self.pointer_held {
            self.signin_fields_clear_since_ms = None;
            return LoginPollOutcome::WaitingForOpenHold;
        }
        let since = *self.signin_fields_clear_since_ms.get_or_insert(now_ms);
        let elapsed = now_ms.saturating_sub(since);
        if elapsed >= LOGIN_CLEAR_AUTO_RETURN_MS {
            self.in_use = false;
            self.decay_until_ms = None;
            self.explicit_signin_handover = false;
            self.signin_saw_fields = false;
            self.signin_user_acted = false;
            self.signin_fields_clear_since_ms = None;
            LoginPollOutcome::AutoReturned
        } else {
            LoginPollOutcome::ClearingCountdown {
                remaining_ms: LOGIN_CLEAR_AUTO_RETURN_MS - elapsed,
            }
        }
    }
}

struct TabSlot {
    state: Mutex<TabCobrowsingState>,
    tx: watch::Sender<CobrowsingSnapshot>,
}

impl TabSlot {
    fn new() -> Arc<Self> {
        let state = TabCobrowsingState::default();
        let (tx, _) = watch::channel(state.snapshot());
        Arc::new(Self {
            state: Mutex::new(state),
            tx,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, TabCobrowsingState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn publish(&self, snap: CobrowsingSnapshot) {
        let _ = self.tx.send_replace(snap);
    }
}

/// Callback notified when a tab automatically yields human control (decay or login/2FA return).
pub type AutoReturnCallback = Arc<dyn Fn(&ThreadId, &str) + Send + Sync>;

/// Host-wide turn-less co-browsing coordinator keyed by `(thread_id, canonical_tab_id)`.
pub struct CobrowsingHub {
    origin: Instant,
    skew_ms: AtomicU64,
    slots: Mutex<HashMap<(String, String), Arc<TabSlot>>>,
    on_auto_return: Mutex<Option<AutoReturnCallback>>,
}

impl std::fmt::Debug for CobrowsingHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CobrowsingHub").finish_non_exhaustive()
    }
}

impl Default for CobrowsingHub {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            skew_ms: AtomicU64::new(0),
            slots: Mutex::new(HashMap::new()),
            on_auto_return: Mutex::new(None),
        }
    }
}

fn canonical_tab_key(thread_id: &ThreadId, tab_id: &str) -> (String, String) {
    let bare = super::supervisor::clean_tab_id(Some(tab_id)).unwrap_or_else(|| tab_id.to_owned());
    (thread_id.as_str().to_owned(), bare)
}

impl CobrowsingHub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Registers a hook called whenever a tab auto-returns control (e.g. so live-view releases
    /// its browser takeover lease).
    pub fn set_on_auto_return(&self, cb: AutoReturnCallback) {
        *self
            .on_auto_return
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    pub fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .saturating_add(self.skew_ms.load(Ordering::Relaxed))
    }

    #[cfg(test)]
    pub fn advance_for_test(&self, ms: u64) {
        self.skew_ms.fetch_add(ms, Ordering::Relaxed);
    }

    fn slot(&self, thread_id: &ThreadId, tab_id: &str) -> Arc<TabSlot> {
        let key = canonical_tab_key(thread_id, tab_id);
        let mut map = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(key).or_insert_with(TabSlot::new).clone()
    }

    fn existing_slot(&self, thread_id: &ThreadId, tab_id: &str) -> Option<Arc<TabSlot>> {
        let key = canonical_tab_key(thread_id, tab_id);
        self.slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned()
    }

    fn fire_auto_return(&self, thread_id: &ThreadId, tab_id: &str) {
        let cb = self
            .on_auto_return
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(thread_id, tab_id);
        }
    }

    pub fn snapshot(&self, thread_id: &ThreadId, tab_id: &str) -> CobrowsingSnapshot {
        let Some(slot) = self.existing_slot(thread_id, tab_id) else {
            return CobrowsingSnapshot::default();
        };
        let now = self.now_ms();
        let (snap, returned) = {
            let mut st = slot.lock();
            let returned = st.tick(now);
            (st.snapshot(), returned)
        };
        if returned {
            slot.publish(snap);
            self.fire_auto_return(thread_id, tab_id);
        }
        snap
    }

    /// Reads the current snapshot WITHOUT ticking decay (used by the decay probe to check for an
    /// open JS dialog before allowing inactivity auto-return to expire `in_use`).
    pub fn raw_snapshot(&self, thread_id: &ThreadId, tab_id: &str) -> CobrowsingSnapshot {
        self.existing_slot(thread_id, tab_id)
            .map_or_else(CobrowsingSnapshot::default, |slot| slot.lock().snapshot())
    }

    pub fn record_human_input(
        &self,
        thread_id: &ThreadId,
        tab_id: &str,
        event: HumanInputEvent,
    ) -> HumanInputOutcome {
        if matches!(
            event,
            HumanInputEvent::Hover
                | HumanInputEvent::ModifierKeyDown
                | HumanInputEvent::PointerMove { buttons: 0 }
        ) {
            return self.existing_slot(thread_id, tab_id).map_or_else(
                || HumanInputOutcome {
                    ignored: true,
                    took_control: false,
                    in_use: false,
                    turn: 0,
                    deeds: 0,
                    scroll_gen: 0,
                    decay_until_ms: None,
                },
                |slot| {
                    let st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.ignored_outcome()
                },
            );
        }
        let slot = self.slot(thread_id, tab_id);
        let now = self.now_ms();
        let (outcome, snap) = {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_runtime_tab_id = Some(tab_id.to_owned());
            let outcome = st.on_human_input(now, event);
            (outcome, st.snapshot())
        };
        if !outcome.ignored {
            slot.publish(snap);
        }
        outcome
    }

    pub fn check_agent_call(
        &self,
        thread_id: &ThreadId,
        tab_id: &str,
        class: AgentCallClass,
        uses_raw_coords: bool,
    ) -> (AgentGateDecision, u64) {
        let Some(slot) = self.existing_slot(thread_id, tab_id) else {
            return (AgentGateDecision::Allow, 0);
        };
        let now = self.now_ms();
        let (decision, snap, returned) = {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            let was_in_use = st.in_use;
            let decision = st.check_agent_call(now, class, uses_raw_coords);
            let returned = was_in_use && !st.in_use;
            (decision, st.snapshot(), returned)
        };
        if returned || decision == AgentGateDecision::PageUsed {
            slot.publish(snap);
        }
        if returned {
            self.fire_auto_return(thread_id, tab_id);
        }
        (decision, snap.turn)
    }

    /// Marks whether a probed decay task owns expiry for `(thread_id, tab_id)` so concurrent
    /// reads/mutations cannot bypass the open-dialog probe and expire `in_use` early.
    pub fn set_probed_decay_owned(&self, thread_id: &ThreadId, tab_id: &str, owned: bool) {
        let Some(slot) = self.existing_slot(thread_id, tab_id) else {
            return;
        };
        let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
        st.probed_decay_owned = owned;
    }

    /// Atomically verifies that the tab's scheduled `(expected_turn, expected_deadline)` has not
    /// been superseded by newer human input before expiring `in_use`.
    pub fn try_expire_decay(
        &self,
        thread_id: &ThreadId,
        tab_id: &str,
        expected_turn: u64,
        expected_deadline: u64,
    ) -> DecayExpiryOutcome {
        let Some(slot) = self.existing_slot(thread_id, tab_id) else {
            return DecayExpiryOutcome::NoOp;
        };
        let now = self.now_ms();
        let (outcome, snap) = {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.in_use {
                return DecayExpiryOutcome::NoOp;
            }
            if st.turn != expected_turn || st.decay_until_ms != Some(expected_deadline) {
                return match st.decay_until_ms {
                    Some(until) => DecayExpiryOutcome::Reschedule {
                        delay_ms: until.saturating_sub(now).max(50),
                        turn: st.turn,
                        deadline_ms: until,
                    },
                    None => DecayExpiryOutcome::NoOp,
                };
            }
            if st.tick_inner(now, true) {
                (DecayExpiryOutcome::Expired, Some(st.snapshot()))
            } else if let Some(until) = st.decay_until_ms {
                (
                    DecayExpiryOutcome::Reschedule {
                        delay_ms: until.saturating_sub(now).max(50),
                        turn: st.turn,
                        deadline_ms: until,
                    },
                    None,
                )
            } else {
                (DecayExpiryOutcome::NoOp, None)
            }
        };
        if let Some(snap) = snap {
            slot.publish(snap);
        }
        outcome
    }

    pub fn mark_observed(&self, thread_id: &ThreadId, tab_id: &str) -> bool {
        let Some(slot) = self.existing_slot(thread_id, tab_id) else {
            return true;
        };
        let now = self.now_ms();
        let (ok, snap) = {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            let ok = st.mark_observed(now);
            (ok, st.snapshot())
        };
        slot.publish(snap);
        ok
    }

    pub fn mark_screenshot_observed(&self, thread_id: &ThreadId, tab_id: &str) -> bool {
        let Some(slot) = self.existing_slot(thread_id, tab_id) else {
            return true;
        };
        let now = self.now_ms();
        let (ok, snap) = {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            let ok = st.mark_screenshot_observed(now);
            (ok, st.snapshot())
        };
        slot.publish(snap);
        ok
    }

    pub fn is_scroll_only_since_observe(&self, thread_id: &ThreadId, tab_id: &str) -> bool {
        self.existing_slot(thread_id, tab_id)
            .is_some_and(|slot| slot.lock().is_scroll_only_since_observe())
    }

    /// Immediately yields human control on every tab owned by `thread_id` (chat-send instant yield).
    pub fn yield_on_user_chat_send(&self, thread_id: &ThreadId) -> usize {
        self.yield_on_user_chat_send_with_local_tabs(thread_id).0
    }

    /// Yields human control on every tab owned by `thread_id`, returning `(total_yielded,
    /// local_desktop_tab_ids)` so the caller dispatches `HumanReleaseControl` ONLY to tabs that
    /// actually had local desktop human control (never touching untouched headless tabs).
    pub fn yield_on_user_chat_send_with_local_tabs(
        &self,
        thread_id: &ThreadId,
    ) -> (usize, Vec<String>) {
        let matching: Vec<(String, Arc<TabSlot>)> = {
            let map = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            map.iter()
                .filter(|((tid, _), _)| tid == thread_id.as_str())
                .map(|((_, tab_id), slot)| (tab_id.clone(), Arc::clone(slot)))
                .collect()
        };
        let mut yielded = 0usize;
        let mut local_tabs = Vec::new();
        for (tab_id, slot) in matching {
            let (changed, was_local, runtime_id, snap) = {
                let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
                let was_local = st.local_desktop_owned;
                let runtime_id = st.last_runtime_tab_id.clone().unwrap_or(tab_id);
                let changed = st.yield_control();
                (changed, was_local, runtime_id, st.snapshot())
            };
            if changed {
                yielded += 1;
                if was_local {
                    local_tabs.push(runtime_id);
                }
                slot.publish(snap);
            }
        }
        (yielded, local_tabs)
    }

    /// Yields human control on a single tab (explicit release or login/2FA auto-return).
    pub fn yield_tab(&self, thread_id: &ThreadId, tab_id: &str) -> bool {
        self.yield_tab_returning_local(thread_id, tab_id).0
    }

    /// Yields human control on a single tab, returning `(changed, was_local_desktop_owned)`.
    pub fn yield_tab_returning_local(&self, thread_id: &ThreadId, tab_id: &str) -> (bool, bool) {
        let Some(slot) = self.existing_slot(thread_id, tab_id) else {
            return (false, false);
        };
        let (changed, was_local, snap) = {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            let was_local = st.local_desktop_owned;
            (st.yield_control(), was_local, st.snapshot())
        };
        if changed {
            slot.publish(snap);
        }
        (changed, was_local)
    }

    /// Yields human control on a single tab ONLY when it is not protected by an explicit payment
    /// checkout lock or active sign-in handover (e.g. viewer disconnect or desktop Agent event).
    pub fn yield_tab_if_not_locked(&self, thread_id: &ThreadId, tab_id: &str) -> bool {
        let Some(slot) = self.existing_slot(thread_id, tab_id) else {
            return false;
        };
        let (changed, snap) = {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            (st.yield_if_not_locked(), st.snapshot())
        };
        if changed {
            slot.publish(snap);
        }
        changed
    }

    /// Unlocks explicit sign-in/checkout handover state after dismissal/decline/expiry, returning
    /// `(turn, deadline_ms)` if normal inactivity decay should now be scheduled.
    pub fn clear_explicit_handover(
        &self,
        thread_id: &ThreadId,
        tab_id: &str,
    ) -> Option<(u64, u64)> {
        let slot = self.existing_slot(thread_id, tab_id)?;
        let now = self.now_ms();
        let (res, snap) = {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            let deadline = st.clear_explicit_handover(now);
            (deadline.map(|d| (st.turn, d)), st.snapshot())
        };
        slot.publish(snap);
        res
    }

    /// Polls sign-in/2FA handover state for `(thread_id, tab_id)` and fires auto-return when clear
    /// for >= 3s after user action (never on checkout/payment/order-review pages).
    pub fn poll_signin_return(
        &self,
        thread_id: &ThreadId,
        tab_id: &str,
        url: Option<&str>,
        page: &Value,
    ) -> LoginPollOutcome {
        let Some(slot) = self.existing_slot(thread_id, tab_id) else {
            return LoginPollOutcome::NotArmed;
        };
        let now = self.now_ms();
        let (outcome, snap) = {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            (st.poll_signin_return(now, url, page), st.snapshot())
        };
        if outcome == LoginPollOutcome::AutoReturned {
            slot.publish(snap);
            self.fire_auto_return(thread_id, tab_id);
        }
        outcome
    }

    /// Removes state when a tab closes and wakes any waiters.
    pub fn forget_tab(&self, thread_id: &ThreadId, tab_id: &str) {
        let key = canonical_tab_key(thread_id, tab_id);
        if let Some(slot) = self
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key)
        {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            st.yield_control();
            let snap = st.snapshot();
            drop(st);
            slot.publish(snap);
        }
    }

    /// Subscribes to live [CobrowsingSnapshot] updates for `(thread_id, tab_id)`.
    pub fn subscribe(
        &self,
        thread_id: &ThreadId,
        tab_id: &str,
    ) -> watch::Receiver<CobrowsingSnapshot> {
        self.slot(thread_id, tab_id).tx.subscribe()
    }

    /// Resolves when `turn` advances beyond `start_turn` (aborting an in-flight agent action on
    /// human takeover).
    pub async fn wait_turn_advanced(&self, thread_id: &ThreadId, tab_id: &str, start_turn: u64) {
        let mut rx = self.subscribe(thread_id, tab_id);
        if rx.borrow_and_update().turn > start_turn {
            return;
        }
        while rx.changed().await.is_ok() {
            if rx.borrow().turn > start_turn {
                return;
            }
        }
        std::future::pending::<()>().await;
    }

    /// Blocks a read-only/wait agent call up to `min(25s, deadline)` while `inUse == true`,
    /// signaling `agentWaiting: true` for the entire wait via an RAII guard. Returns `true` when
    /// control returned before the wait ceiling, or `false` if still `inUse` at timeout.
    pub async fn wait_for_return(
        &self,
        thread_id: &ThreadId,
        tab_id: &str,
        deadline: Instant,
    ) -> bool {
        let Some(slot) = self.existing_slot(thread_id, tab_id) else {
            return true;
        };
        struct WaitGuard(Arc<TabSlot>);
        impl Drop for WaitGuard {
            fn drop(&mut self) {
                let snap = {
                    let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.waiting_agents = st.waiting_agents.saturating_sub(1);
                    st.snapshot()
                };
                self.0.publish(snap);
            }
        }
        let _guard = {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            let now = self.now_ms();
            if !st.is_in_use(now) {
                let snap = st.snapshot();
                drop(st);
                slot.publish(snap);
                return true;
            }
            st.waiting_agents = st.waiting_agents.saturating_add(1);
            let snap = st.snapshot();
            drop(st);
            slot.publish(snap);
            WaitGuard(Arc::clone(&slot))
        };

        let wait_until =
            deadline.min(Instant::now() + Duration::from_millis(AGENT_READ_WAIT_MAX_MS));
        let mut rx = slot.tx.subscribe();

        loop {
            let now_ms = self.now_ms();
            let (in_use, returned, next_decay_wait_ms) = {
                let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
                let was_in_use = st.in_use;
                let returned = st.tick(now_ms);
                let wait_ms = if st.in_use
                    && !st.has_blocking_open_hold()
                    && !st.explicit_signin_handover
                    && !st.checkout_locked
                    && !st.local_desktop_owned
                    && !st.probed_decay_owned
                {
                    st.decay_until_ms.map(|until| until.saturating_sub(now_ms))
                } else {
                    None
                };
                (st.in_use, was_in_use && returned, wait_ms)
            };
            if returned {
                let snap = slot.lock().snapshot();
                slot.publish(snap);
                self.fire_auto_return(thread_id, tab_id);
            }
            if !in_use {
                return true;
            }
            let now_inst = Instant::now();
            if now_inst >= wait_until {
                return false;
            }
            let wake_at = match next_decay_wait_ms {
                Some(ms) => wait_until.min(now_inst + Duration::from_millis(ms)),
                None => wait_until,
            };
            let sleep = tokio::time::sleep_until(wake_at);
            tokio::pin!(sleep);
            tokio::select! {
                biased;
                changed = rx.changed() => {
                    if changed.is_err() {
                        return false;
                    }
                }
                () = &mut sleep => {}
            }
        }
    }
}

#[cfg(test)]
#[path = "cobrowsing_tests.rs"]
mod tests;
