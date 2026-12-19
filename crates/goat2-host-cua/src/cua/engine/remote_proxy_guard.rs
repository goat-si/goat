//! Remote shared-computer CUA proxy guards (`G2-DSK-5` 3b):
//! - Admin tool & system app blocking for remote callers (`is_remote_blocked_app`, `is_remote_blocked_tool`)
//! - Explicit remote proxy approval gate (`RemoteApprovalGate`)
//! - Immediate per-thread remote teardown on Stop (`CuaAppEngine::stop_remote_thread`)
//! - 1568px JPEG screenshot cap + coordinate basis scaling (`cap_screenshot_jpeg`)

use std::collections::{BTreeSet, HashMap};
use std::io::Cursor;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::ThreadId;
use serde_json::{Value, json};

use super::*;
use crate::cua::desktop::bound::BoundWindow;
use crate::cua::desktop::observations::js_number;
use crate::screen::app_port::AppImage;

/// Maximum longest edge (in pixels) for screenshots returned to remote callers (`G2-DSK-5` 3b).
pub const REMOTE_SCREENSHOT_MAX_EDGE: u32 = 1568;

/// Default JPEG quality used when transcoding or downscaling remote screenshots.
const REMOTE_JPEG_QUALITY: u8 = 80;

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

/// Downscales `image` (if `max(width, height) > max_edge`, preserving aspect ratio) and encodes
/// it as `image/jpeg`, returning `(capped_image, Some((width, height)))` on success.
pub(super) fn cap_screenshot_jpeg_with_dims(
    image: AppImage,
    max_edge: u32,
) -> (AppImage, Option<(u32, u32)>) {
    if max_edge == 0 {
        return (image, None);
    }
    if image.mime_type == "image/jpeg"
        && let Some((w, h)) = crate::cua::driver::image_size(&image.bytes)
        && w > 0
        && h > 0
        && w.max(h) <= max_edge
    {
        return (image, Some((w, h)));
    }
    let Ok(decoded) = image::load_from_memory(&image.bytes) else {
        return (image, None);
    };
    let rgb = decoded.to_rgb8();
    let (src_w, src_h) = rgb.dimensions();
    if src_w == 0 || src_h == 0 {
        return (image, None);
    }
    let resized = if src_w.max(src_h) > max_edge {
        let scale_other = |num: u32, den: u32| -> u32 {
            ((u64::from(num) * u64::from(max_edge) + u64::from(den) / 2) / u64::from(den))
                .clamp(1, u64::from(max_edge)) as u32
        };
        let (dst_w, dst_h) = if src_w >= src_h {
            (max_edge, scale_other(src_h, src_w))
        } else {
            (scale_other(src_w, src_h), max_edge)
        };
        image::imageops::resize(&rgb, dst_w, dst_h, image::imageops::FilterType::Triangle)
    } else {
        rgb
    };
    let (out_w, out_h) = resized.dimensions();
    let mut out_bytes = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(
        Cursor::new(&mut out_bytes),
        REMOTE_JPEG_QUALITY,
    );
    if enc
        .encode(
            resized.as_raw(),
            out_w,
            out_h,
            image::ExtendedColorType::Rgb8,
        )
        .is_err()
    {
        return (image, None);
    }
    (
        AppImage {
            image_ref: image.image_ref,
            mime_type: "image/jpeg",
            bytes: out_bytes,
        },
        Some((out_w, out_h)),
    )
}

/// Caps a screenshot to `max_edge` pixels on its longest edge and transcodes it to `image/jpeg`.
pub fn cap_screenshot_jpeg(image: AppImage, max_edge: u32) -> AppImage {
    cap_screenshot_jpeg_with_dims(image, max_edge).0
}

/// Caps a screenshot for remote callers only, leaving local callers untouched.
pub(super) fn cap_remote_screenshot_if_needed(
    thread: &ThreadId,
    bound: Option<&mut BoundWindow>,
    value: &mut Value,
    image: Option<AppImage>,
) -> Option<AppImage> {
    if !goat2_contracts::is_remote_app_thread(thread) {
        return image;
    }
    image.map(|img| apply_remote_screenshot_cap(bound, value, img))
}

/// Applies [REMOTE_SCREENSHOT_MAX_EDGE] JPEG capping and updates `ScreenshotBasis` + metadata.
pub(super) fn apply_remote_screenshot_cap(
    bound: Option<&mut BoundWindow>,
    value: &mut Value,
    image: AppImage,
) -> AppImage {
    let (capped, dims) = cap_screenshot_jpeg_with_dims(image, REMOTE_SCREENSHOT_MAX_EDGE);
    let Some((new_w, new_h)) = dims else {
        return capped;
    };
    let new_w_f = f64::from(new_w);
    let new_h_f = f64::from(new_h);
    let mut updated_basis: Option<(f64, f64, f64)> = None;
    if let Some(b) = bound
        && let Some(shot) = b.latest_screenshot.as_mut()
    {
        shot.pixel_width = new_w_f;
        shot.pixel_height = new_h_f;
        if shot.basis.w > 0.0 {
            shot.scale = new_w_f / shot.basis.w;
        }
        updated_basis = Some((shot.basis.w, shot.basis.h, shot.scale));
        let (region_id, shot_clone) = (shot.region_id.clone(), shot.clone());
        if let Some(entry) = b.screenshots.get_mut(&region_id) {
            *entry = shot_clone;
        }
    }
    if let Some(map) = value.as_object_mut() {
        map.insert("mimeType".into(), json!("image/jpeg"));
        for (k, v) in [("pixelWidth", new_w_f), ("pixelHeight", new_h_f)] {
            if map.contains_key(k) {
                map.insert(k.into(), js_number(v));
            }
        }
        if let Some((rw, rh, scale)) = updated_basis {
            if map.contains_key("scale") {
                map.insert("scale".into(), js_number(scale));
            }
            if map.contains_key("pointsPerPixel") && new_w_f > 0.0 && new_h_f > 0.0 {
                map.insert(
                    "pointsPerPixel".into(),
                    json!({"x": js_number(rw / new_w_f), "y": js_number(rh / new_h_f)}),
                );
            }
        }
    }
    capped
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
