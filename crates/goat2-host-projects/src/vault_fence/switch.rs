//! Turning the fence on and off with the setting.
//!
//! A host whose setting is on installs its fence in `main`, before it starts the first other program, and then keeps it in
//! step with the setting from the moment it serves.

use std::net::TcpListener as StdListener;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::SystemTime;

use goat2_engine_api::vault_fence::hide_left_folders;
use goat2_host_kit::net::{PortGuard, bind_exclusive};
use goat2_host_kit::settings::SettingsStore;
use tokio::net::TcpListener;

use super::fence::{AskChosen, FenceConfig, VaultFence};
use super::{VAULT_FENCE_OFFERED, policy::PRIVATE_STARTS, programs::Programs};

/// The fence that is installed in this process, None while the setting is off.
pub fn current() -> Option<Arc<VaultFence>> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(fence) = thread::fence() {
        return fence;
    }
    INSTALLED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

static INSTALLED: RwLock<Option<Arc<VaultFence>>> = RwLock::new(None);
static EARLY: Mutex<Option<Early>> = Mutex::new(None);

/// Where a fence is installed. Tests have a place of their own.
type Place = Arc<dyn Fn(Change<'_>) + Send + Sync>;

enum Change<'a> {
    Install(&'a Arc<VaultFence>),
    /// Only this one. Another host in this process may have installed its own.
    Clear(&'a Arc<VaultFence>),
}

/// The place all of GOAT asks.
fn everywhere(change: Change<'_>) {
    let mut installed = INSTALLED.write().unwrap_or_else(PoisonError::into_inner);
    match change {
        Change::Install(fence) => {
            *installed = Some(fence.clone());
            goat2_engine_api::vault_fence::install(fence.clone());
        }
        Change::Clear(fence) => {
            if installed
                .as_ref()
                .is_some_and(|now| Arc::ptr_eq(now, fence))
            {
                goat2_engine_api::vault_fence::clear();
                *installed = None;
            }
        }
    }
}

/// What a host did before it had a runtime.
struct Early {
    fence: Arc<VaultFence>,
    made: SystemTime,
    /// The main port, when the system chose it.
    listener: Option<(StdListener, PortGuard)>,
}

/// With the setting on, install the fence before this host starts any other program. Called from `main` while there is one
/// thread, and starts none.
///
/// It cannot fail and changes nothing about when a host refuses to start: a port that was set by hand is only denied here
/// and bound later, after the check for another host. `chosen` is asked before this returns, on this thread.
pub fn start_early(data_dir: &Path, port: u16, chosen: AskChosen) {
    if VAULT_FENCE_OFFERED {
        let place: Place = Arc::new(everywhere);
        let early = start_early_in(&place, FenceConfig::of_this_host(data_dir, chosen), port);
        *EARLY.lock().unwrap_or_else(PoisonError::into_inner) = early;
    }
}

fn start_early_in(place: &Place, config: FenceConfig, port: u16) -> Option<Early> {
    let settings = SettingsStore::open(&config.data_dir);
    if !settings.get().vault_fence_enabled && !is_on_unread(&settings, &config.data_dir) {
        return None;
    }
    let made = SystemTime::now();
    let fence = VaultFence::new(config);
    // Bound now, because the login shell must not reach the port that this host serves on later.
    let listener = (port == 0).then(bind_without_runtime).and_then(|bound| {
        bound
            .inspect_err(|error| tracing::warn!(%error, "the main port is not known yet"))
            .ok()
    });
    let chosen = listener
        .as_ref()
        .and_then(|(listener, _)| listener.local_addr().ok());
    fence.set_port(chosen.map_or(port, |address| address.port()));
    // The login shell comes next. It must not change what the settings name.
    fence.record_settings();
    place(Change::Install(&fence));
    fence.prepare();
    Some(Early {
        fence,
        made,
        listener,
    })
}

/// A port chosen by the system, as [bind_exclusive] binds it. Its runtime starts no thread and ends here.
fn bind_without_runtime() -> Result<(StdListener, PortGuard), String> {
    let failed = |error: std::io::Error| error.to_string();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .map_err(failed)?;
    let _entered = runtime.enter();
    let (listener, guard) = bind_exclusive(0)?;
    Ok((listener.into_std().map_err(failed)?, guard))
}

/// A settings file this build cannot use as a whole reads as the defaults, and there the fence is off. A person's yes in it
/// still counts.
fn is_on_unread(settings: &SettingsStore, data_dir: &Path) -> bool {
    if settings.unknown_mcp_servers().is_some() {
        return false;
    }
    let bytes = std::fs::read(data_dir.join("settings.json")).unwrap_or_default();
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .is_ok_and(|file| file["settings"]["vaultFenceEnabled"] == true)
}

/// Whether a person can turn the fence on here.
pub fn is_offered() -> bool {
    VAULT_FENCE_OFFERED || current().is_some()
}

/// Listen on the main port, deny it to fenced agents, and keep the fence in step with the setting from now on. Without
/// [VAULT_FENCE_OFFERED] this is [bind_exclusive]. Call it once this host holds its data folder.
pub fn serve(
    port: u16,
    data_dir: &Path,
    settings: &SettingsStore,
    chosen: AskChosen,
) -> Result<(TcpListener, PortGuard), String> {
    if !VAULT_FENCE_OFFERED {
        return bind_exclusive(port);
    }
    let early = (EARLY.lock().unwrap_or_else(PoisonError::into_inner))
        .take_if(|early| early.fence.data_dir() == data_dir);
    let config = FenceConfig::of_this_host(data_dir, chosen);
    serve_in(Arc::new(everywhere), config, early, port, settings)
}

/// Private folders of a host that ended without removing them. This one, which holds the data folder, made its own after
/// `started`.
fn remove_left_folders(data_dir: &Path, started: SystemTime) {
    let Ok(entries) = std::fs::read_dir(data_dir.join(PRIVATE_STARTS)) else {
        return;
    };
    // The time of a file can be some milliseconds behind the clock, or whole seconds coarse. What an earlier host made just
    // before stays hidden, and goes the next time.
    let long_enough = std::time::Duration::from_secs(5);
    for entry in entries.flatten() {
        let is_left = (entry.metadata().and_then(|meta| meta.modified()))
            .is_ok_and(|at| at + long_enough < started);
        if is_left && let Err(error) = std::fs::remove_dir_all(entry.path()) {
            tracing::warn!(%error, "a private folder of an earlier run was not removed");
        }
    }
}

fn serve_in(
    place: Place,
    config: FenceConfig,
    early: Option<Early>,
    port: u16,
    settings: &SettingsStore,
) -> Result<(TcpListener, PortGuard), String> {
    let is_on_unread = is_on_unread(settings, &config.data_dir);
    let is_on_now = settings.get().vault_fence_enabled || is_on_unread;
    // Also while it is off, because it can come on later.
    if !hide_left_folders() && is_on_now {
        tracing::warn!(
            "the temporary folder cannot be read, or holds too many folders with names of GOAT's helpers, so GOAT opens no files for fenced agents"
        );
    }
    remove_left_folders(
        &config.data_dir,
        early
            .as_ref()
            .map_or_else(SystemTime::now, |early| early.made),
    );
    let (fence, held) = early.map_or((None, None), |early| (Some(early.fence), early.listener));
    let bound = match held.filter(|_| port == 0) {
        Some((listener, guard)) => {
            let listener = TcpListener::from_std(listener).map_err(|error| error.to_string())?;
            (listener, guard)
        }
        None => bind_exclusive(port)?,
    };
    let mut switch = Switch {
        place,
        port: bound
            .0
            .local_addr()
            .map_err(|error| error.to_string())?
            .port(),
        config,
        fence,
    };
    let mut changes = settings.watch();
    // Before this returns, so that no agent starts in between.
    let is_on = changes.borrow_and_update().vault_fence_enabled || is_on_unread;
    switch.set(is_on);
    tokio::spawn(async move {
        let mut step = tokio::task::spawn_blocking(move || {
            switch.prepare();
            switch
        });
        loop {
            let mut switch = match step.await {
                Ok(switch) => switch,
                Err(error) => {
                    // What is installed stays installed.
                    tracing::error!(%error, "the Vault fence does not follow its setting any more");
                    return;
                }
            };
            if changes.changed().await.is_err() {
                // The host is gone. The list of programs is for its next start.
                return switch.clear();
            }
            let is_on = changes.borrow_and_update().vault_fence_enabled || is_on_unread;
            step = tokio::task::spawn_blocking(move || {
                if switch.set(is_on) {
                    switch.prepare();
                }
                switch
            });
        }
    });
    Ok(bound)
}

/// Keeps what is installed in step with the setting of one host.
struct Switch {
    place: Place,
    config: FenceConfig,
    port: u16,
    fence: Option<Arc<VaultFence>>,
}

impl Switch {
    /// Whether a new fence was installed.
    fn set(&mut self, is_on: bool) -> bool {
        if !is_on {
            // First, so that nobody writes to the list any more.
            if let Some(fence) = &self.fence {
                fence.retire();
            }
            // Whoever turns it on again gets a new list, except for the homes that agents could write to.
            Programs::forget(&self.config.data_dir);
            self.clear();
            return false;
        }
        let is_new = self.fence.is_none();
        let fence = (self.fence).get_or_insert_with(|| VaultFence::new(self.config.clone()));
        fence.set_port(self.port);
        fence.record_programs();
        if is_new {
            (self.place)(Change::Install(fence));
        }
        is_new
    }

    /// After an early start this asks nothing again. It says in the log what is missing, which was not open before.
    fn prepare(&self) {
        if let Some(fence) = &self.fence {
            fence.prepare();
        }
    }

    fn clear(&mut self) {
        if let Some(fence) = self.fence.take() {
            fence.retire();
            (self.place)(Change::Clear(&fence));
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub use thread::{ThreadVaultFence, vault_fence_for_this_thread};

/// A fence for one test, beside the one of `goat2-engine-api`.
#[cfg(any(test, feature = "test-support"))]
mod thread {
    use std::cell::RefCell;
    use std::sync::Arc;

    use goat2_engine_api::vault_fence::{HostFence, ThreadFence, fence_for_this_thread};

    use super::VaultFence;

    type Installed = Option<Arc<VaultFence>>;

    thread_local! {
        /// The outer None means that this thread uses the shared one.
        static FENCE: RefCell<Option<Installed>> = const { RefCell::new(None) };
    }

    pub(super) fn fence() -> Option<Installed> {
        FENCE.with_borrow(Clone::clone)
    }

    /// Gives back what the thread had before when it is dropped.
    #[must_use = "the fence is gone when this is dropped"]
    pub struct ThreadVaultFence {
        before: Option<Installed>,
        _engine_api: ThreadFence,
    }

    impl Drop for ThreadVaultFence {
        fn drop(&mut self) {
            FENCE.replace(self.before.take());
        }
    }

    /// Let this thread see `fence`, or none, here and in `goat2-engine-api`, whatever the product's switch says. The rules of
    /// [fence_for_this_thread] apply.
    pub fn vault_fence_for_this_thread(fence: Installed) -> ThreadVaultFence {
        let shared = fence.clone().map(|fence| fence as Arc<dyn HostFence>);
        ThreadVaultFence {
            before: FENCE.replace(Some(fence)),
            _engine_api: fence_for_this_thread(shared),
        }
    }
}

#[cfg(all(test, unix))]
#[path = "switch_tests.rs"]
mod tests;
