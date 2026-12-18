//! Per-thread child ownership, capacity and cancellation.
pub use super::child::SecretVaultPolicy;
use super::child::{CellRequest, ChildError, ScreenChild};
use serde_json::Value;
use std::{
    collections::HashMap,
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    task::{Context, Poll},
    time::{Duration, Instant},
};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};

const IDLE: Duration = Duration::from_secs(10 * 60);
const CAPACITY: usize = 4;
/// Reserved lease-key prefix for ephemeral/named CLI REPL sessions (`POST /api/repl/run`).
const REPL_SESSION_PREFIX: &str = "repl-session:";
/// Upper bound on retained idle/dead non-REPL thread records (for `context_reset` tracking).
const MAX_RETAINED_DEAD_THREADS: usize = 256;

fn is_ephemeral_repl_key(thread_id: &str) -> bool {
    thread_id.starts_with(REPL_SESSION_PREFIX)
}

fn is_prunable_thread(thread: &Arc<Thread>, expected_strong_count: usize) -> bool {
    if Arc::strong_count(thread) != expected_strong_count {
        return false;
    }
    let mut state = thread.state.lock().unwrap();
    if state.child.is_none() && !state.busy && !state.reserved {
        if let Some(timer) = state.timer.take() {
            timer.abort();
        }
        true
    } else {
        false
    }
}

fn prune_thread_if_dead(threads: &mut HashMap<String, Arc<Thread>>, thread_id: &str) {
    let can_remove = threads
        .get(thread_id)
        .is_some_and(|thread| is_prunable_thread(thread, 1));
    if can_remove {
        threads.remove(thread_id);
    }
}

/// Prunes dead/idle `repl-session:*` entries unconditionally and bounds retained dead non-REPL
/// thread records to `MAX_RETAINED_DEAD_THREADS`, holding at most one `thread.state` lock at a time.
fn prune_dead_threads(threads: &mut HashMap<String, Arc<Thread>>, skip_key: Option<&str>) {
    let mut to_remove: Vec<String> = Vec::new();
    let check_non_repl = threads.len() > MAX_RETAINED_DEAD_THREADS;
    let mut dead_non_repl: Vec<(Option<Instant>, String)> = Vec::new();

    for (id, thread) in threads.iter() {
        if skip_key == Some(id.as_str()) {
            continue;
        }
        if Arc::strong_count(thread) != 1 {
            continue;
        }
        if is_ephemeral_repl_key(id) {
            if is_prunable_thread(thread, 1) {
                to_remove.push(id.clone());
            }
        } else if check_non_repl {
            let state = thread.state.lock().unwrap();
            if state.child.is_none() && !state.busy && !state.reserved {
                dead_non_repl.push((state.last_used, id.clone()));
            }
        }
    }

    for key in to_remove {
        threads.remove(&key);
    }

    if dead_non_repl.len() > MAX_RETAINED_DEAD_THREADS {
        dead_non_repl.sort_by_key(|(at, _)| *at);
        let overflow = dead_non_repl.len() - MAX_RETAINED_DEAD_THREADS;
        for (_, key) in dead_non_repl.into_iter().take(overflow) {
            prune_thread_if_dead(threads, &key);
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SupervisorError {
    #[error("a screen cell is already pending for this thread")]
    PendingLimit,
    #[error("screen cell stopped")]
    Stopped,
    #[error("computer use is halted by an emergency stop")]
    EmergencyStopped,
    #[error(transparent)]
    Child(#[from] ChildError),
}

#[cfg(test)]
mod tests;

pub struct CellResult {
    pub frame: Value,
    pub waited: bool,
    pub context_reset: bool,
    pub possibly_landed_call_ids: Vec<u64>,
    pub poisoned: bool,
    pub state_restored_to: Option<String>,
    pub needs_human: Option<Box<super::goat_port::CellNeedsHumanAbort>>,
    pub unknown_outcome: Option<(u32, String)>,
}

#[derive(Default)]
struct State {
    busy: bool,
    reserved: bool,
    active_mode: Option<super::goat_port::CellMode>,
    child: Option<Session>,
    lost: bool,
    last_good_cell_id: Option<String>,
    idle_generation: u64,
    last_used: Option<Instant>,
    timer: Option<tokio::task::JoinHandle<()>>,
}

struct Session {
    child: Option<ScreenChild>,
    live: Option<OwnedSemaphorePermit>,
    reaped: bool,
}

impl Session {
    fn child(&mut self) -> &mut ScreenChild {
        self.child.as_mut().expect("live session has a child")
    }
    async fn kill(&mut self) {
        self.child().kill().await;
        self.reaped = true;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        let (Some(mut child), Some(permit)) = (self.child.take(), self.live.take()) else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                child.kill().await;
                drop(permit);
            });
        }
    }
}

struct Startup {
    cancel: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<Session, ChildError>>,
}

impl Drop for Startup {
    fn drop(&mut self) {
        self.cancel.send_replace(true);
    }
}

struct Thread {
    state: Mutex<State>,
    bindings: Arc<Mutex<super::child::Bindings>>,
    cancel: watch::Sender<u64>,
}

impl Default for Thread {
    fn default() -> Self {
        let (cancel, _) = watch::channel(0);
        Self {
            state: Mutex::new(State::default()),
            bindings: Arc::new(Mutex::new(super::child::Bindings::default())),
            cancel,
        }
    }
}

/// The ticket is reserved under the host's run fence, before that fence is released.
pub struct Ticket {
    thread_id: String,
    landed: Arc<Mutex<std::collections::BTreeSet<u64>>>,
    images: Arc<Mutex<Vec<super::app_port::AppImage>>>,
    actions: Arc<Mutex<CellActions>>,
    thread: Arc<Thread>,
    threads: Weak<Mutex<HashMap<String, Arc<Thread>>>>,
    cancel: watch::Receiver<u64>,
    owns_child: bool,
    finished: bool,
    slot: Slot,
    idle_ready: Arc<Notify>,
}

impl Ticket {
    pub fn landed_calls(&self) -> Arc<Mutex<std::collections::BTreeSet<u64>>> {
        self.landed.clone()
    }

    /// Screenshots the cell's app calls returned, in call order; the caller attaches the ones
    /// whose imageRef the cell returned and drops the rest.
    pub fn images(&self) -> Arc<Mutex<Vec<super::app_port::AppImage>>> {
        self.images.clone()
    }

    /// What the cell's calls did, for its row's action label.
    pub fn actions(&self) -> Arc<Mutex<CellActions>> {
        self.actions.clone()
    }
}

/// Callback storing a validated PNG data URL into the host's bounded surface-icon cache and
/// returning its 64-hex SHA-256 digest.
pub type SurfaceIconStoreFn = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Returns the canonical `scheme://host[:port]` origin of an `http`/`https` URL, or `None`.
pub fn safe_http_origin(raw_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw_url.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let origin = parsed.origin();
    if !origin.is_tuple() {
        return None;
    }
    Some(origin.ascii_serialization())
}

/// Drops any `ScreenCallMeta` subject or error code altered by secret redaction.
pub fn scrub_screen_calls(
    calls: Vec<goat2_contracts::ScreenCallMeta>,
    redact: impl Fn(&str) -> String,
) -> Vec<goat2_contracts::ScreenCallMeta> {
    calls
        .into_iter()
        .map(|mut call| {
            if call
                .subject
                .as_ref()
                .is_some_and(|subject| redact(&subject.label) != subject.label)
            {
                call.subject = None;
            }
            if call
                .error_code
                .as_ref()
                .is_some_and(|code| redact(code) != *code)
            {
                call.error_code = None;
            }
            call
        })
        .collect()
}

/// Drops any `ScreenTargetLabel` whose display label, bundle id, or tab id is altered by secret
/// redaction. Extracted here so `goat2-host-core` stays below its line-count ratchet.
pub fn scrub_screen_targets(
    raw_targets: Vec<goat2_contracts::ScreenTargetLabel>,
    redact: impl Fn(&str) -> String,
) -> Vec<goat2_contracts::ScreenTargetLabel> {
    raw_targets
        .into_iter()
        .filter(|t| {
            redact(&t.label) == t.label
                && t.bundle_id.as_deref().is_none_or(|b| redact(b) == b)
                && t.tab_id.as_deref().is_none_or(|id| redact(id) == id)
        })
        .collect()
}

/// The kinds of call a cell made, plus GOAT 1-grade safe metadata (action count, bounded
/// fixed-vocabulary step verbs, and sanitized app/tab target labels; never raw DOM/code/secrets).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CellActions {
    pub open: bool,
    pub launch: bool,
    pub input: bool,
    /// An app call was refused because computer-use permission is still waiting for the person
    /// (P3-U G36: the engine opened the needs-you request and refused NotSent).
    pub permission_pending: bool,
    /// The cell filled a secret, login, card or one-time code; its screenshots are never attached
    /// unless it returned or emitted them itself.
    pub secret_fill: bool,
    pub action_count: u32,
    pub steps: Vec<String>,
    pub targets: Vec<goat2_contracts::ScreenTargetLabel>,
    pub calls: Vec<goat2_contracts::ScreenCallMeta>,
    /// Internal-only full origin per `"tab"` target index so subdomain/origin changes clear stale
    /// favicons (never serialized or persisted).
    tab_origins: HashMap<usize, String>,
}

const MAX_CELL_STEPS: usize = 16;
const MAX_CELL_TARGETS: usize = 4;

fn clean_bundle_id(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

pub(crate) fn clean_tab_id(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (base, popup_digits) = match trimmed.rsplit_once(":popup:") {
        Some((prefix, digits))
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (prefix, Some(digits))
        }
        _ => (trimmed, None),
    };
    let candidate = if base.starts_with('[') && base.ends_with(']') {
        serde_json::from_str::<serde_json::Value>(base)
            .ok()
            .and_then(|v| {
                let arr = v.as_array()?;
                if arr.len() != 4 {
                    return None;
                }
                let env_ok = arr[0].as_str().is_some_and(|s| !s.trim().is_empty());
                let thread_ok = arr[1].as_str().is_some_and(|s| !s.trim().is_empty());
                let epoch_ok = arr[2].is_null() || arr[2].is_string();
                let tab = arr[3].as_str()?.trim();
                (env_ok && thread_ok && epoch_ok && !tab.is_empty() && !tab.contains(":popup:"))
                    .then(|| match popup_digits {
                        Some(digits) => format!("{tab}:popup:{digits}"),
                        None => tab.to_owned(),
                    })
            })?
    } else {
        if base.contains(":popup:") {
            return None;
        }
        trimmed.to_owned()
    };
    clean_bundle_id(Some(&candidate))
}

impl CellActions {
    fn push_step(&mut self, verb: &'static str) {
        self.action_count = self.action_count.saturating_add(1);
        if self.steps.len() < MAX_CELL_STEPS {
            self.steps.push(verb.to_owned());
        }
    }

    pub(super) fn note_tab_open(&mut self) {
        self.open = true;
    }

    pub(super) fn note_tab(&mut self, method: super::tabs::TabMethod) {
        use super::tabs::TabMethod::*;
        if matches!(method, FillSecret | FillLogin | FillCard | FillOneTimeCode) {
            self.secret_fill = true;
        }
        match method {
            Open | Navigate | Reload => self.open = true,
            Back | Forward | Click | RightClick | Hover | TypeText | PressKey | Scroll
            | SetValue | Drag | SelectText | Select | Dialog | Upload | Evaluate | FillSecret
            | FillLogin | FillCard | FillOneTimeCode | WriteSiteNote | Emulate | Route
            | Unroute | ClearStorage | Batch => {
                self.input = true;
            }
            // Closing, reading, and managing tabs are not input of their own.
            Close | Observe | Logs | Screenshot | VerifyState | WaitFor | ListTabs | SelectTab
            | Claim | ClaimExternalTab | Keep | Status | ReadPage | Fetch | ReadSiteNote
            | Network | WsFrames | Analyze | WaitForFunction | Pdf | ExportHar => {}
        }
        let verb = match method {
            Open => "openTab",
            Navigate => "navigate",
            Back => "back",
            Forward => "forward",
            Close => "closeTab",
            Observe => "observe",
            Logs => "logs",
            ListTabs => "listTabs",
            SelectTab => "selectTab",
            Claim => "claim",
            ClaimExternalTab => "claimTab",
            Keep => "keep",
            Reload => "reload",
            Status => "status",
            ReadPage => "readPage",
            Select => "select",
            Evaluate => "evaluate",
            Dialog => "dialog",
            Upload => "upload",
            Screenshot => "screenshot",
            Click => "click",
            RightClick => "rightClick",
            Hover => "hover",
            TypeText => "typeText",
            PressKey => "pressKey",
            Scroll => "scroll",
            SetValue => "setValue",
            Drag => "drag",
            SelectText => "selectText",
            VerifyState => "verify",
            WaitFor => "waitFor",
            Fetch => "fetch",
            Emulate => "emulate",
            Network => "network",
            WsFrames => "wsFrames",
            Analyze => "analyze",
            WaitForFunction => "waitForFunction",
            Pdf => "pdf",
            ExportHar => "exportHar",
            Route => "route",
            Unroute => "unroute",
            ClearStorage => "clearStorage",
            FillSecret => "fillSecret",
            FillLogin => "fillLogin",
            FillCard => "fillCard",
            FillOneTimeCode => "fillOneTimeCode",
            ReadSiteNote => "readSiteNote",
            WriteSiteNote => "writeSiteNote",
            Batch => "batch",
        };
        self.push_step(verb);
    }

    pub(super) fn note_app(&mut self, method: super::app_port::AppMethod) {
        use super::app_port::AppMethod::*;
        if matches!(method, FillSecret | FillLogin) {
            self.secret_fill = true;
        }
        match method {
            LaunchApp => self.launch = true,
            Click | RightClick | Hover | Drag | Scroll | TypeText | FillSecret | FillLogin
            | PressKey | SetValue | SelectText | InvokeMenu => self.input = true,
            ListApps | ListWindows | ListMenuBarExtras | BindApp | BringToFront | EndForeground
            | GetWindowState | GetAccessibilityTree | VerifyState | Screenshot | WaitFor => {}
        }
        let verb = match method {
            ListApps => "listApps",
            ListWindows => "listWindows",
            ListMenuBarExtras => "listMenuBarExtras",
            BindApp => "bindApp",
            LaunchApp => "launchApp",
            BringToFront => "bringToFront",
            EndForeground => "endForeground",
            GetWindowState => "getWindowState",
            GetAccessibilityTree => "getAccessibilityTree",
            VerifyState => "verify",
            Screenshot => "screenshot",
            Click => "click",
            RightClick => "rightClick",
            Hover => "hover",
            Drag => "drag",
            Scroll => "scroll",
            TypeText => "typeText",
            FillSecret => "fillSecret",
            FillLogin => "fillLogin",
            PressKey => "pressKey",
            SetValue => "setValue",
            SelectText => "selectText",
            InvokeMenu => "invokeMenu",
            WaitFor => "waitFor",
        };
        self.push_step(verb);
    }

    pub(super) fn note_phone(&mut self, method: super::phone_port::PhoneMethod) {
        use super::phone_port::PhoneMethod::*;
        if matches!(method, PhoneFillSecret | PhoneFillLogin) {
            self.secret_fill = true;
        }
        match method {
            PhoneOpenApp => self.launch = true,
            PhoneTap
            | PhoneType
            | PhoneSwipe
            | PhoneScrollUntilVisible
            | PhonePinch
            | PhoneRotate
            | PhonePress
            | PhonePressKey
            | PhoneFillSecret
            | PhoneFillLogin
            | PhoneBatch => self.input = true,
            PhoneBind | PhoneDescribe | PhoneObserve | PhoneClaimControl | PhoneReleaseControl
            | PhoneEmergencyStop | PhoneWaitFor | PhoneWaitGone | PhoneWaitStable
            | PhoneReleaseHid | PhoneWaitAuth => {}
        }
        let verb = match method {
            PhoneBind => "phoneBind",
            PhoneDescribe => "phoneDescribe",
            PhoneObserve => "phoneObserve",
            PhoneTap => "phoneTap",
            PhoneType => "phoneType",
            PhoneSwipe => "phoneSwipe",
            PhoneScrollUntilVisible => "phoneScrollUntilVisible",
            PhonePinch => "phonePinch",
            PhoneRotate => "phoneRotate",
            PhonePress => "phonePress",
            PhoneOpenApp => "phoneOpenApp",
            PhoneFillSecret => "phoneFillSecret",
            PhoneFillLogin => "phoneFillLogin",
            PhoneClaimControl => "phoneClaimControl",
            PhoneReleaseControl => "phoneReleaseControl",
            PhoneEmergencyStop => "phoneEmergencyStop",
            PhonePressKey => "phonePressKey",
            PhoneWaitFor => "phoneWaitFor",
            PhoneWaitGone => "phoneWaitGone",
            PhoneWaitStable => "phoneWaitStable",
            PhoneReleaseHid => "phoneReleaseHid",
            PhoneWaitAuth => "phoneWaitAuth",
            PhoneBatch => "phoneBatch",
        };
        self.push_step(verb);
    }

    pub(super) fn note_phone_launch(&mut self) {
        self.launch = true;
    }

    /// Record a safe desktop app target label (bounded to GOAT 1's 40-char `APP_NAME_MAX`,
    /// never falling back to a raw bundle id as display text), capped at [MAX_CELL_TARGETS].
    pub(super) fn note_app_target(&mut self, app_name: Option<&str>, bundle_id: Option<&str>) {
        const APP_NAME_MAX: usize = 40;
        let bundle_id = clean_bundle_id(bundle_id);
        let Some(raw_label) = goat2_contracts::validate_safe_cell_title_str(app_name) else {
            return;
        };
        let label: String = raw_label.chars().take(APP_NAME_MAX).collect();
        let label = label.trim().to_owned();
        if label.is_empty() {
            return;
        }
        if self
            .targets
            .iter()
            .any(|t| t.kind == "app" && t.label == label && t.bundle_id == bundle_id)
        {
            return;
        }
        if self.targets.len() >= MAX_CELL_TARGETS {
            return;
        }
        self.targets.push(goat2_contracts::ScreenTargetLabel {
            kind: "app".to_owned(),
            label,
            bundle_id,
            tab_id: None,
            icon_hash: None,
            extra: std::collections::BTreeMap::new(),
        });
    }

    /// Record a safe bounded phone target label (human device name plus optional curated OS app
    /// name; never raw device IDs or raw bundle IDs), capped at [MAX_CELL_TARGETS].
    pub(super) fn note_phone_target(
        &mut self,
        device_label: Option<&str>,
        bundle_id: Option<&str>,
    ) {
        const PHONE_LABEL_MAX: usize = 40;
        fn safe_phone_app_display_name(bundle_id: &str) -> Option<&'static str> {
            match bundle_id.trim() {
                "com.apple.Preferences" | "com.android.settings" => Some("Settings"),
                "com.apple.mobilesafari" => Some("Safari"),
                "com.android.chrome" => Some("Chrome"),
                "com.apple.MobileSMS" | "com.google.android.apps.messaging" => Some("Messages"),
                "com.apple.mobilenotes" => Some("Notes"),
                "com.apple.mobilecal" | "com.google.android.calendar" => Some("Calendar"),
                "com.apple.mobilemail" | "com.google.android.gm" => Some("Mail"),
                "com.apple.AppStore" | "com.android.vending" => Some("App Store"),
                "com.apple.mobileslideshow" | "com.google.android.apps.photos" => Some("Photos"),
                "com.apple.Maps" | "com.google.android.apps.maps" => Some("Maps"),
                "com.apple.springboard" => Some("Home Screen"),
                _ => None,
            }
        }
        let bundle_id = clean_bundle_id(bundle_id);
        let app_name = bundle_id.as_deref().and_then(safe_phone_app_display_name);
        let base_device = device_label
            .and_then(|raw| goat2_contracts::validate_safe_cell_title_str(Some(raw)))
            .filter(|s| !s.contains(['/', '\\']))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let raw_combined = match (base_device.as_deref(), app_name) {
            (Some(dev), Some(app)) if !dev.eq_ignore_ascii_case(app) => format!("{dev} · {app}"),
            (Some(dev), _) => dev.to_owned(),
            (None, Some(app)) => app.to_owned(),
            (None, None) => return,
        };
        let label: String = raw_combined.chars().take(PHONE_LABEL_MAX).collect();
        let label = label.trim().trim_end_matches('·').trim().to_owned();
        if label.is_empty() || label.contains(['/', '\\']) {
            return;
        }
        let matches_device = |existing_label: &str| -> bool {
            if existing_label == label {
                return true;
            }
            let Some(dev) = base_device.as_deref() else {
                return false;
            };
            let dev_prefix: String = dev.chars().take(PHONE_LABEL_MAX).collect();
            let dev_prefix = dev_prefix.trim();
            existing_label == dev_prefix
                || existing_label
                    .strip_prefix(dev_prefix)
                    .is_some_and(|rest| rest.starts_with(" · "))
        };
        if let Some(existing) = self
            .targets
            .iter_mut()
            .find(|t| t.kind == "phone" && matches_device(&t.label))
        {
            if app_name.is_some() || !existing.label.contains(" · ") {
                existing.label = label;
            }
            if bundle_id.is_some() {
                existing.bundle_id = bundle_id;
            }
            return;
        }
        if self.targets.len() >= MAX_CELL_TARGETS {
            return;
        }
        self.targets.push(goat2_contracts::ScreenTargetLabel {
            kind: "phone".to_owned(),
            label,
            bundle_id,
            tab_id: None,
            icon_hash: None,
            extra: std::collections::BTreeMap::new(),
        });
    }

    /// Record a privacy-narrow site label for an `http://` or `https://` tab URL matching GOAT 1
    /// `siteSubject`: registrable domain only (no per-user subdomains/preview tokens), `"localhost"`
    /// for loopback hosts, and `"web page"` for raw IP addresses or single-label intranet hosts.
    /// When `raw_tab_id` identifies a bound tab, updates that tab's target label in place so a
    /// single tab navigating across domains stays 1:1 with one target entry.
    pub(super) fn note_tab_url(
        &mut self,
        raw_url: &str,
        raw_tab_id: Option<&str>,
        icon_hash: Option<String>,
    ) {
        let Ok(parsed) = url::Url::parse(raw_url.trim()) else {
            return;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            return;
        }
        let Some(host) = parsed.host() else {
            return;
        };
        let origin = safe_http_origin(raw_url);
        let clean_hash =
            icon_hash.filter(|h| goat2_contracts::tool_output_meta::is_valid_surface_icon_hash(h));
        let label = match host {
            url::Host::Ipv4(ip) if ip.is_loopback() => "localhost".to_owned(),
            url::Host::Ipv6(ip) if ip.is_loopback() => "localhost".to_owned(),
            url::Host::Ipv4(_) | url::Host::Ipv6(_) => "web page".to_owned(),
            url::Host::Domain(domain) => {
                let d = domain.trim_end_matches('.').to_ascii_lowercase();
                if d == "localhost" || d.ends_with(".localhost") {
                    "localhost".to_owned()
                } else {
                    let parts: Vec<&str> = d.split('.').filter(|p| !p.is_empty()).collect();
                    if parts.len() < 2 {
                        "web page".to_owned()
                    } else {
                        const TLDS: &[&str] = &[
                            "com", "org", "net", "io", "dev", "app", "ai", "co", "me", "xyz",
                            "info", "edu", "gov", "de", "fr", "nl", "ch", "se", "no", "fi", "dk",
                            "it", "es", "pl", "cz", "ca", "us", "eu",
                        ];
                        if TLDS.contains(&parts[parts.len() - 1]) {
                            format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
                        } else {
                            "web page".to_owned()
                        }
                    }
                }
            }
        };
        let Some(label) = goat2_contracts::validate_safe_cell_title_str(Some(&label)) else {
            return;
        };
        let tab_id = clean_tab_id(raw_tab_id);
        if let Some(ref id) = tab_id {
            if let Some(idx) = self
                .targets
                .iter()
                .position(|t| t.kind == "tab" && t.tab_id.as_deref() == Some(id.as_str()))
            {
                let same_origin = origin.is_some()
                    && self.tab_origins.get(&idx).map(String::as_str) == origin.as_deref();
                let existing = &mut self.targets[idx];
                existing.label = label;
                if same_origin {
                    if clean_hash.is_some() {
                        existing.icon_hash = clean_hash;
                    }
                } else {
                    existing.icon_hash = clean_hash;
                    if let Some(next_origin) = origin {
                        self.tab_origins.insert(idx, next_origin);
                    } else {
                        self.tab_origins.remove(&idx);
                    }
                }
                return;
            }
        } else if let Some(idx) = self.targets.iter().position(|t| {
            t.kind == "tab" && t.label == label && t.bundle_id.is_none() && t.tab_id.is_none()
        }) {
            let same_origin = origin.is_some()
                && self.tab_origins.get(&idx).map(String::as_str) == origin.as_deref();
            if same_origin && clean_hash.is_some() {
                self.targets[idx].icon_hash = clean_hash;
            }
            return;
        }
        if self.targets.len() >= MAX_CELL_TARGETS {
            return;
        }
        let idx = self.targets.len();
        self.targets.push(goat2_contracts::ScreenTargetLabel {
            kind: "tab".to_owned(),
            label,
            bundle_id: None,
            tab_id,
            icon_hash: clean_hash,
            extra: std::collections::BTreeMap::new(),
        });
        if let Some(next_origin) = origin {
            self.tab_origins.insert(idx, next_origin);
        }
    }

    /// The row's label: the one kind it did, mixed for more than one, observe for none.
    pub fn kind(&self) -> goat2_contracts::ScreenCellActionKind {
        use goat2_contracts::ScreenCellActionKind as K;
        match (self.open, self.launch, self.input) {
            (false, false, false) => K::Observe,
            (true, false, false) => K::Open,
            (false, true, false) => K::Launch,
            (false, false, true) => K::Input,
            _ => K::Mixed,
        }
    }
}

enum Slot {
    Ready(Option<OwnedSemaphorePermit>),
    Waiting(
        Pin<
            Box<
                dyn Future<Output = Result<OwnedSemaphorePermit, tokio::sync::AcquireError>> + Send,
            >,
        >,
    ),
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if !self.finished {
            {
                let mut state = self.thread.state.lock().unwrap();
                state.busy = false;
                state.reserved = false;
                state.active_mode = None;
                state.lost |= self.owns_child;
                self.idle_ready.notify_waiters();
            }
            if is_ephemeral_repl_key(&self.thread_id)
                && let Some(threads) = self.threads.upgrade()
            {
                let mut map = threads.lock().unwrap();
                let can_remove = map.get(&self.thread_id).is_some_and(|entry| {
                    Arc::ptr_eq(entry, &self.thread) && is_prunable_thread(entry, 2)
                });
                if can_remove {
                    map.remove(&self.thread_id);
                }
            }
        }
    }
}

pub enum VaultAccess {
    Granted(tokio::sync::OwnedRwLockReadGuard<()>),
    Denied,
    Busy,
}
pub type VaultPolicy = Arc<dyn Fn(&str) -> VaultAccess + Send + Sync>;

/// Screen surfaces a host setting turned off (a built-in skill disabled in Settings): `tab` for
/// `browser`, `phone` for `phone-use`, `app` for `computer-use`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisabledScreenSurfaces {
    pub tab: bool,
    pub phone: bool,
    pub app: bool,
}

/// The host's check of which screen surfaces are off for a thread, read on every call so a
/// toggle applies to the next call of any cell (`screen.run` and `code.run`).
pub type SurfacePolicy = Arc<dyn Fn(&str) -> DisabledScreenSurfaces + Send + Sync>;

pub struct Supervisor {
    app_engine: Option<Arc<dyn super::app_port::AppEngine>>,
    /// The local engine wrapped with `screen.app({ host })` routing, once a Pen 2 transport is attached.
    routed_app_engine: std::sync::OnceLock<Arc<dyn super::app_port::AppEngine>>,
    phone_engine: Option<Arc<dyn super::phone_port::PhoneEngine>>,
    tab_port: Option<Arc<dyn super::relay::TabPort>>,
    cursor_phases: Option<crate::cursor::ScreenCursorPhases>,
    site_notes: Option<Arc<super::site_notes::SiteNotesStore>>,
    emergency_stop: Option<watch::Receiver<goat2_contracts::ComputerUseControlState>>,
    stop_generation: watch::Sender<u64>,
    /// Whether agents may use browser tabs, read at every tab call. Defaults to deny-all.
    browser_policy: Arc<dyn super::browser_policy::BrowserPolicySource>,
    secret_requests: Mutex<Option<Arc<crate::secrets::SecretRequests>>>,
    vault_policy: Mutex<Option<VaultPolicy>>,
    surface_policy: Mutex<Option<SurfacePolicy>>,
    threads: Arc<Mutex<HashMap<String, Arc<Thread>>>>,
    slots: Arc<Semaphore>,
    live_slots: Arc<Semaphore>,
    concurrency_gate: goat2_host_kit::exec_concurrency::ExecutionConcurrencyGate,
    single_screen_exclusion: bool,
    idle_ready: Arc<Notify>,
    path: PathBuf,
    idle: Duration,
}

mod supervisor_impl;

#[cfg(test)]
mod phone_target_metadata_tests;
