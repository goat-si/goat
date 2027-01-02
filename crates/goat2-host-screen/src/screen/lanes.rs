//! Who may send input to which surface. The desktop, the phones and each browser tab take one cell at
//! a time: a cell takes a surface at its first input there and keeps it to its end, so one cell's
//! clicks never mix with another's. A cell gives up a tab when a call there is refused because the
//! person has it. Looking takes nothing, and a wait is never longer than [SCREEN_WAIT].

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use goat2_host_kit::locked::Locked as _;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::app_port::AppMethod;
use super::engines::app_pages;
use super::engines::chrome::parse_external_tab_id;
use super::phone_port::PhoneMethod;
use super::tabs::TabMethod;

/// The longest a cell waits for a surface, or for one of the host's cell slots.
pub const SCREEN_WAIT: Duration = Duration::from_secs(10);

/// One browser tab, whichever thread uses it. A claim may name a Chrome tab by its number alone, so
/// the number is what counts; equal numbers in two profiles only cost a wait.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum TabLane {
    Chrome(i64),
    Other(String),
}

impl TabLane {
    /// Each thread has a page of its own of an app, under the same id. Agents of two threads work in theirs at once.
    pub(super) fn in_thread(tab_id: &str, thread: &str) -> Self {
        app_pages::app_named(tab_id).map_or_else(
            || Self::of(tab_id),
            |app| Self::Other(format!("{thread}/{app}")),
        )
    }

    pub(super) fn of(tab_id: &str) -> Self {
        parse_external_tab_id(tab_id).map_or_else(|| Self::Other(tab_id.to_owned()), Self::Chrome)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Surface {
    Desktop,
    Tab(TabLane),
    Phone,
}

impl Surface {
    fn name(&self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Tab(_) => "browser tab",
            Self::Phone => "phone",
        }
    }
}

/// The surface a call sends input to; `tab` finds the tab it names. None for a look, for a call
/// without a tab yet (an open), and for the calls that stop or hand back control, which must never
/// wait for anyone.
pub(super) fn input_surface(
    method: &str,
    tab_target: bool,
    tab: impl FnOnce() -> Option<TabLane>,
) -> Option<Surface> {
    if let Some(method) = TabMethod::route(method, tab_target) {
        return method.effecting().then(tab).flatten().map(Surface::Tab);
    }
    if tab_target {
        return None;
    }
    if let Some(method) = PhoneMethod::from_wire(method) {
        return (method.is_effecting()
            && !matches!(
                method,
                PhoneMethod::PhoneEmergencyStop
                    | PhoneMethod::PhoneReleaseControl
                    | PhoneMethod::PhoneReleaseHid
            ))
        .then_some(Surface::Phone);
    }
    AppMethod::from_wire(method)
        .filter(|method| takes_desktop(*method))
        .map(|_| Surface::Desktop)
}

pub(super) fn takes_desktop(method: AppMethod) -> bool {
    method.is_effecting() && method != AppMethod::EndForeground
}

/// The host's surfaces.
#[derive(Debug)]
pub(super) struct ScreenLanes {
    desktop: Arc<Semaphore>,
    phone: Arc<Semaphore>,
    /// Kept alive by the cells that hold or wait for the tab, so a tab nobody uses leaves nothing.
    tabs: Mutex<HashMap<TabLane, Weak<Semaphore>>>,
}

impl Default for ScreenLanes {
    fn default() -> Self {
        let one = || Arc::new(Semaphore::new(1));
        Self {
            desktop: one(),
            phone: one(),
            tabs: Mutex::default(),
        }
    }
}

impl ScreenLanes {
    fn of(&self, surface: &Surface) -> Arc<Semaphore> {
        match surface {
            Surface::Desktop => self.desktop.clone(),
            Surface::Phone => self.phone.clone(),
            Surface::Tab(tab) => {
                let mut tabs = self.tabs.locked();
                tabs.retain(|_, lane| lane.strong_count() > 0);
                if let Some(lane) = tabs.get(tab).and_then(Weak::upgrade) {
                    return lane;
                }
                let lane = Arc::new(Semaphore::new(1));
                tabs.insert(tab.clone(), Arc::downgrade(&lane));
                lane
            }
        }
    }
}

/// The surfaces one cell holds. They are free again when it is dropped.
#[derive(Debug)]
pub(super) struct CellLanes {
    lanes: Arc<ScreenLanes>,
    wait: Duration,
    held: Mutex<Vec<(Surface, OwnedSemaphorePermit)>>,
    waited_ms: AtomicU64,
}

impl CellLanes {
    pub(super) fn new(lanes: Arc<ScreenLanes>, wait: Duration) -> Self {
        Self {
            lanes,
            wait,
            held: Mutex::new(Vec::new()),
            waited_ms: AtomicU64::new(0),
        }
    }

    /// Takes the surface for the rest of the cell. False when another cell kept it for the whole
    /// wait, which ends at `deadline` at the latest.
    pub(super) async fn enter(&self, surface: Surface, deadline: tokio::time::Instant) -> bool {
        if self.held.locked().iter().any(|(held, _)| *held == surface) {
            return true;
        }
        let lane = self.lanes.of(&surface);
        let began = tokio::time::Instant::now();
        let until = deadline.min(began + self.wait);
        let permit = tokio::time::timeout_at(until, lane.acquire_owned()).await;
        let waited = began.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        self.waited_ms.fetch_add(waited, Ordering::Relaxed);
        let Ok(Ok(permit)) = permit else {
            return false;
        };
        self.held.locked().push((surface, permit));
        true
    }

    /// Gives a surface back before the cell ends. The cell's next input there takes it again.
    pub(super) fn leave(&self, surface: &Surface) {
        self.held.locked().retain(|(held, _)| held != surface);
    }

    pub(super) fn waited_ms(&self) -> u64 {
        self.waited_ms.load(Ordering::Relaxed)
    }
}

/// The answer to an input that did not get its surface.
pub(super) fn busy_response(surface: &Surface) -> Value {
    let name = surface.name();
    json!({"error": {
        "code": "screen_busy",
        "message": format!("Another cell is using the {name}. Nothing was sent."),
        "nextStep": format!("Try again in a new cell once the {name} is free. Looking at it works meanwhile."),
        "effectStarted": false,
        "nothingSent": true,
        "retryable": true,
        "safety": {"possibleCommit": false},
    }})
}

/// Where a cell's time went, in milliseconds. The parts add up to the cell's time in the supervisor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellTiming {
    /// Waiting for one of the host's cell slots.
    pub slot_ms: u64,
    /// Starting the cell's process, or picking up its running one.
    pub start_ms: u64,
    /// Waiting for a surface another cell was using.
    pub lane_ms: u64,
    /// Running the cell's own code and calls.
    pub run_ms: u64,
    /// Cleaning up after it.
    pub finish_ms: u64,
}

impl CellTiming {
    /// The time the cell spent waiting for other cells.
    pub fn waited_ms(&self) -> u64 {
        self.slot_ms.saturating_add(self.lane_ms)
    }
}

#[cfg(test)]
#[path = "lanes_tests.rs"]
mod tests;
