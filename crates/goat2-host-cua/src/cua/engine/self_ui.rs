//! What an agent hears when it goes for GOAT's own window: app_excluded, or the lease's own reason.

use super::*;
use crate::cua::manifest::is_goat_window_app;
use crate::cua::refusal_routing::RecoveryAction;
use crate::cua::self_ui_lease::{SelfUiCall, SelfUiLeaseBoundary, SelfUiNow, SelfUiRefusal};
use crate::screen::app_port::SafeRefusalCode;

impl CuaAppEngine {
    /// The leases on GOAT's own window. Off until the host turns them on.
    pub fn self_ui_leases(&self) -> &Arc<SelfUiLeaseBoundary> {
        &self.self_ui_leases
    }

    #[cfg(test)]
    pub(super) fn set_self_ui_leases(&mut self, leases: Arc<SelfUiLeaseBoundary>) {
        *self
            .stop
            .self_ui_leases
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Arc::clone(&leases);
        self.self_ui_leases = leases;
    }

    /// Makes an app_excluded refusal of GOAT's own window more precise. The call is refused either way:
    /// this takes an error and returns one, and only for a call that sent nothing.
    pub(super) async fn explain_self_ui_refusal(
        &self,
        ctx: &AppCallCtx,
        method: AppMethod,
        args: &Value,
        error: AppError,
    ) -> AppError {
        if error.code() != "app_excluded"
            || error.effect() != Effect::NotSent
            || goat2_contracts::is_remote_app_thread(&ctx.thread)
            || !self.self_ui_leases.is_on()
        {
            return error;
        }
        let Some(window_id) = self.refused_goat_window(ctx, method, args).await else {
            return error;
        };
        let call = SelfUiCall {
            thread: &ctx.thread,
            window_id,
            method,
            args,
        };
        let now = SelfUiNow {
            wall_ms: now_ms(),
            steady: std::time::Instant::now(),
        };
        match self.self_ui_leases.judge(&call, now) {
            None | Some(Ok(())) => error,
            Some(Err(refusal)) => refused(refusal),
        }
    }

    /// The window of a refused call when GOAT is what was refused. Other excluded apps answer the same
    /// code, so a window id beside another app's name says nothing about GOAT.
    async fn refused_goat_window(
        &self,
        ctx: &AppCallCtx,
        method: AppMethod,
        args: &Value,
    ) -> Option<u64> {
        if let Some(binding) = ctx.binding {
            let pid = u64::try_from(binding.pid).ok()?;
            let inner = tokio::time::timeout_at(ctx.deadline, self.inner.lock())
                .await
                .ok()?;
            let (app, bundle) =
                inner
                    .bindings
                    .get(&(ctx.thread.clone(), pid, binding.window_id))?;
            return is_goat_window_app(bundle.as_deref().unwrap_or(app))
                .then_some(binding.window_id);
        }
        if method != AppMethod::BindApp {
            return None;
        }
        let text = |keys: [&str; 2]| {
            keys.iter().find_map(|key| {
                args.get(*key)
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
            })
        };
        let mention = text(["mentionId", "mention_id"]);
        let hint = mention.and_then(|id| ctx.binding_hints.window_by_mention_id(id));
        let bundle = match (mention, hint) {
            (_, Some(window)) => Some(window.app_bundle_id.as_str()),
            // bind_app refuses a mention it does not know, so nothing here says it meant GOAT.
            (Some(id), None) => Some(
                ctx.binding_hints
                    .app_by_mention_id(id)?
                    .app_bundle_id
                    .as_str(),
            ),
            (None, None) => text(["bundle_id", "bundleId"]),
        };
        let named_goat = match bundle {
            Some(bundle) => is_goat_window_app(bundle),
            // Without a bundle id the name chose the app, and without a name the window did.
            None => args
                .get("name")
                .and_then(Value::as_str)
                .is_none_or(|name| name.is_empty() || is_goat_window_name(name)),
        };
        let window_id = match hint {
            Some(hint) => hint.window_id.parse().ok(),
            None => args
                .get("window_id")
                .or_else(|| args.get("windowId"))
                .and_then(Value::as_u64),
        };
        window_id.filter(|id| named_goat && *id > 0)
    }
}

/// The names GOAT's desktop app is listed under.
fn is_goat_window_name(name: &str) -> bool {
    ["GOAT 2", "GOAT 2 (Dev)", "GOAT 2 (Nightly)"]
        .iter()
        .any(|known| name.trim().eq_ignore_ascii_case(known))
}

fn refused(refusal: SelfUiRefusal) -> AppError {
    let (error, detail) = match refusal {
        SelfUiRefusal::HardExcluded(excluded) => (
            not_sent(
                "self_ui_hard_excluded",
                "This part of GOAT's own window is never open to an agent.",
                "Ask the person to do this step in GOAT.",
            ),
            excluded.zone.as_str(),
        ),
        other => (
            not_sent(
                "self_ui_lease_refused",
                "No valid lease covers this GOAT window.",
                "Use a GOAT tool for this step, or ask the person to do it in GOAT.",
            ),
            other.as_str(),
        ),
    };
    let error = error.with_recovery_action(RecoveryAction::AskUser.as_str());
    match SafeRefusalCode::parse(detail) {
        Some(detail) => error.with_detail(detail),
        None => error,
    }
}
