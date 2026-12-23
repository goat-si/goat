//! Remote shared-computer CUA proxy guards (`G2-DSK-5` 3b):
//! - Admin tool & system app blocking for remote callers (`is_remote_blocked_app`, `is_remote_blocked_tool`)
//! - Explicit remote proxy approval gate (`RemoteApprovalGate`)
//! - Immediate per-thread remote teardown on Stop (`CuaAppEngine::stop_remote_thread`)
//! - 1568px JPEG screenshot cap (applied in shot_ingest.rs)

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::ThreadId;

use super::*;

/// Maximum longest edge (in pixels) for screenshots returned to remote callers (`G2-DSK-5` 3b).
pub const REMOTE_SCREENSHOT_MAX_EDGE: u32 = 1568;

/// Comma-separated lowercase names/bundle IDs of terminal, shell, admin, and system-config apps
/// blocked for remote callers.
const REMOTE_BLOCKED_APPS_CSV: &str = "\
com.apple.terminal,com.googlecode.iterm2,dev.warp.warp-stable,io.alacritty,net.kovidgoyal.kitty,\
com.mitchellh.ghostty,com.apple.systempreferences,com.apple.activitymonitor,com.apple.console,\
com.apple.diskutility,com.apple.scripteditor2,terminal,iterm,iterm2,warp,ghostty,\
system preferences,system settings,activity monitor,console,disk utility,script editor,\
powershell,powershell.exe,pwsh,pwsh.exe,cmd,cmd.exe,wt,wt.exe,conhost,conhost.exe,\
regedit,regedit.exe,taskmgr,taskmgr.exe,mmc,mmc.exe,systemsettings,systemsettings.exe,\
control,control.exe,windows terminal,command prompt,windows powershell,registry editor,task manager,\
gnome-terminal,gnome-terminal-server,org.gnome.terminal,konsole,org.kde.konsole,xterm,\
alacritty,kitty,wezterm,org.wezfurlong.wezterm,xfce4-terminal,terminator,tilix,foot,\
urxvt,rxvt,lxterminal,mate-terminal,qterminal,gnome-control-center,systemsettings5,systemsettings6";

/// Comma-separated lowercase admin/config/recording/clipboard/script/kill tools blocked for remote
/// callers in addition to [crate::cua::manifest::EXCLUDED_TOOLS].
const REMOTE_BLOCKED_TOOLS_CSV: &str = "\
run_command,shell,terminal,sudo,install_driver,uninstall_driver,update_driver,set_config,\
kill_app,clipboard_read,clipboard_write,run_script,start_recording,stop_recording,\
set_permissions,grant_permissions,execute_shell,bash,sh,zsh,powershell,pwsh,cmd";

fn is_blocked_name(name: &str) -> bool {
    let check = |tok: &str| REMOTE_BLOCKED_APPS_CSV.split(',').any(|e| e == tok);
    check(name)
        || name
            .strip_suffix(".app")
            .or_else(|| name.strip_suffix(".exe"))
            .is_some_and(check)
}

fn matches_remote_blocked_token(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    !lower.is_empty()
        && (is_blocked_name(&lower)
            || lower
                .rsplit(['/', '\\'])
                .next()
                .is_some_and(|base| base != lower && is_blocked_name(base)))
}

/// True if `app` is excluded or an admin/terminal/shell/system-config app blocked remotely.
pub fn is_remote_blocked_app(app: &str) -> bool {
    crate::cua::approvals::is_excluded(app)
        || matches_remote_blocked_token(app)
        || matches_remote_blocked_token(&app_key(app))
}

/// True if `tool_name` is excluded or an admin/config/recording/clipboard/script/kill tool.
pub fn is_remote_blocked_tool(tool_name: &str) -> bool {
    let normalized = tool_name.trim().to_ascii_lowercase();
    !normalized.is_empty()
        && (crate::cua::manifest::EXCLUDED_TOOLS
            .iter()
            .any(|(excluded, _)| excluded.eq_ignore_ascii_case(&normalized))
            || REMOTE_BLOCKED_TOOLS_CSV
                .split(',')
                .any(|entry| entry == normalized))
}

/// Explicit per-`(thread, app)` approval gate for remote callers (`require_explicit` defaults
/// to `false` for Pen 2 backward compatibility; fails closed when enabled).
#[derive(Debug, Default)]
pub(super) struct RemoteApprovalGate {
    require_explicit: AtomicBool,
    grants: Mutex<HashMap<ThreadId, BTreeSet<String>>>,
}

impl RemoteApprovalGate {
    pub(super) fn new() -> Self {
        Self::default()
    }
    fn grants_lock(&self) -> std::sync::MutexGuard<'_, HashMap<ThreadId, BTreeSet<String>>> {
        self.grants.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn set_require_explicit(&self, require: bool) {
        self.require_explicit.store(require, Ordering::SeqCst);
    }
    pub(super) fn grant(&self, thread: &ThreadId, app: &str) {
        self.grants_lock()
            .entry(thread.clone())
            .or_default()
            .insert(app_key(app));
    }
    pub(super) fn is_approved(&self, thread: &ThreadId, app: &str) -> bool {
        !self.require_explicit.load(Ordering::Acquire)
            || self
                .grants_lock()
                .get(thread)
                .is_some_and(|apps| apps.contains(&app_key(app)))
    }
    pub(super) fn revoke_thread(&self, thread: &ThreadId) -> bool {
        self.grants_lock().remove(thread).is_some()
    }
    pub(super) fn revoke_all(&self) {
        self.grants_lock().clear();
    }
}

impl CuaAppEngine {
    pub fn set_require_remote_approval(&self, require: bool) {
        self.remote_proxy_guard.set_require_explicit(require);
    }
    pub fn grant_remote_approval(&self, thread: &str, app: &str) {
        self.remote_proxy_guard
            .grant(&ThreadId::new(thread.to_owned()), app);
        self.live_frames_signal.bump();
    }
    pub fn revoke_remote_thread(&self, thread: &str) {
        self.remote_proxy_guard
            .revoke_thread(&ThreadId::new(thread.to_owned()));
        self.live_frames_signal.bump();
    }
    pub fn revoke_all_remote_approvals(&self) {
        self.remote_proxy_guard.revoke_all();
        self.live_frames_signal.bump();
    }

    /// Immediately tears down a remote thread's active CUA session: kills `active_kill` if owned
    /// by this remote thread, revokes remote approvals/live control, drops its bindings/leases,
    /// clears cursors/overlay/live targets, and bumps `hard_stop_epoch` + `live_frames_signal`.
    pub async fn stop_remote_thread(&self, thread: &str) {
        let tid = ThreadId::new(thread.to_owned());
        self.hard_stop_epoch.fetch_add(1, Ordering::SeqCst);
        self.remote_proxy_guard.revoke_thread(&tid);
        self.live_control_state.revoke_thread(&tid);
        let in_flight = self
            .in_flight_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&tid)
            .copied()
            .unwrap_or(0)
            > 0;
        if (in_flight || self.activity_handle().is_thread_active(&tid))
            && let Some(mut kill) = self
                .active_kill
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
        {
            kill.kill_now();
        }
        self.hide_thread_cursors(&tid, CursorHideReason::Ended);
        if let Some(cmd) = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .unbind_thread(&tid)
        {
            self.send_active_overlay(cmd);
        }
        self.clear_live_targets(&tid);
        self.activity_handle().clear_thread(&tid);
        let mut inner = self.inner.lock().await;
        inner.leases.release_thread(&tid);
        inner.foreground_window_leases.retain(|(t, _, _)| t != &tid);
        inner.bindings.retain(|(t, _, _), _| t != &tid);
        inner.implicit_window_bindings.retain(|(t, _, _)| t != &tid);
        inner.drop_thread_targets(&tid, "remote_stopped");
        inner.pending_approvals.retain(|(t, _)| t != &tid);
        self.pending_approval_count
            .store(inner.pending_approvals.len(), Ordering::Release);
        inner.resume_cards.retain(|(_, t, _)| t != &tid);
        self.pause().owner_ended(tid.as_str(), now_ms());
        drop(inner);
        self.live_frames_signal.bump();
    }

    pub(super) fn clear_remote_bindings_locked(&self, inner: &mut Inner) {
        let remote_threads: BTreeSet<ThreadId> = inner
            .bindings
            .keys()
            .map(|(t, _, _)| t)
            .chain(inner.bound.keys().map(|(t, _)| t))
            .filter(|t| goat2_contracts::is_remote_app_thread(t))
            .cloned()
            .collect();
        for tid in remote_threads {
            inner.bindings.retain(|(t, _, _), _| t != &tid);
            inner.implicit_window_bindings.retain(|(t, _, _)| t != &tid);
            inner.drop_thread_targets(&tid, "stopped");
        }
    }
}

#[cfg(test)]
#[path = "remote_proxy_guard_tests.rs"]
mod tests;
