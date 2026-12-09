//! Folding UI interest, opened machines, host holds and launched children into link priorities.

use super::*;

#[derive(Default)]
pub(super) struct InterestState {
    /// Per UI connection explicit interest (`Focus` or `Visible`; `Summary` clears the entry).
    pub(super) by_conn: HashMap<u64, HashMap<String, MachineInterest>>,
    /// Per UI connection up to [MAX_OPENED_PER_CONN] most recently opened device ids (newest last).
    pub(super) opened_by_conn: HashMap<u64, Vec<String>>,
    /// Host-owned pins survive UI disconnects; each device is held idempotently.
    pub(super) host_holds: HashSet<String>,
    /// Machines that threads a person has open (a live thread subscription on this host) launched
    /// children on, newest launch first, set as a whole by the host ([PenLinks::set_child_machines]).
    pub(super) child_machines: Vec<String>,
}

pub(super) fn interest_rank(level: &MachineInterest) -> u8 {
    match level {
        MachineInterest::Focus => 3,
        MachineInterest::Visible => 2,
        MachineInterest::Summary => 1,
        MachineInterest::Unknown(_) => 0,
    }
}

/// Which wanted machines keep a card link first when more are wanted than `max_active_links`:
/// `Focus`, then a machine a person's UI shows (`Visible` or recently opened), then a machine an open
/// thread launched children on, then one only a host hold keeps (an idle link: evicted first).
pub(super) const PRIORITY_FOCUS: u8 = 5;
pub(super) const PRIORITY_UI: u8 = 4;
pub(super) const PRIORITY_CHILD: u8 = 3;
/// A machine with running or waiting threads that nothing else wants (fleet scale F1): above idle host holds.
pub(super) const PRIORITY_WORK: u8 = 2;
pub(super) const PRIORITY_HOLD: u8 = 1;

/// Whether a host status shows threads running or waiting on a person: host-maintained work counts, the sample's or
/// status's admission, or the thread counts.
pub(super) fn status_busy(status: &PeerHostStatus) -> bool {
    status
        .work
        .as_ref()
        .is_some_and(|w| w.running.saturating_add(w.attention) > 0)
        || status
            .admission
            .as_ref()
            .is_some_and(|a| a.running.saturating_add(a.waiting) > 0)
        || status
            .threads
            .running
            .saturating_add(status.threads.waiting)
            .saturating_add(status.threads.subagents_running)
            > 0
}

impl InterestState {
    pub(super) fn has_any_interest(&self) -> bool {
        !self.by_conn.is_empty()
            || !self.opened_by_conn.is_empty()
            || !self.host_holds.is_empty()
            || !self.child_machines.is_empty()
    }

    /// Record an `open_machine` call for `conn_id` on `device_id`.
    pub(super) fn record_open(&mut self, conn_id: u64, device_id: &str) {
        let opened = self.opened_by_conn.entry(conn_id).or_default();
        opened.retain(|d| d != device_id);
        opened.push(device_id.to_owned());
        if opened.len() > MAX_OPENED_PER_CONN {
            let excess = opened.len() - MAX_OPENED_PER_CONN;
            opened.drain(0..excess);
        }
    }

    /// Record a `set_machine_interest` call for `conn_id` on `device_id`.
    /// Setting `Summary` removes elevated interest and clears any open pin for that device on this connection.
    pub(super) fn set_interest(&mut self, conn_id: u64, device_id: &str, level: MachineInterest) {
        match level {
            MachineInterest::Focus | MachineInterest::Visible => {
                self.by_conn
                    .entry(conn_id)
                    .or_default()
                    .insert(device_id.to_owned(), level);
            }
            MachineInterest::Summary | MachineInterest::Unknown(_) => {
                if let Some(map) = self.by_conn.get_mut(&conn_id) {
                    map.remove(device_id);
                    if map.is_empty() {
                        self.by_conn.remove(&conn_id);
                    }
                }
                if let Some(opened) = self.opened_by_conn.get_mut(&conn_id) {
                    opened.retain(|d| d != device_id);
                    if opened.is_empty() {
                        self.opened_by_conn.remove(&conn_id);
                    }
                }
            }
        }
    }

    /// Remove all interests and opened pins held by a disconnected UI connection.
    pub(super) fn disconnect(&mut self, conn_id: u64) -> bool {
        let a = self.by_conn.remove(&conn_id).is_some();
        let b = self.opened_by_conn.remove(&conn_id).is_some();
        a || b
    }

    /// Fold all active UI connections by maximum level (`Focus > Visible > Summary`), including the
    /// two most recently opened machines per connection and host holds at least at `Visible`.
    pub(super) fn folded(&self) -> BTreeMap<String, MachineInterest> {
        let mut out: BTreeMap<String, MachineInterest> = BTreeMap::new();
        for map in self.by_conn.values() {
            for (device, level) in map {
                let replace = out
                    .get(device)
                    .is_none_or(|cur| interest_rank(level) > interest_rank(cur));
                if replace {
                    out.insert(device.clone(), level.clone());
                }
            }
        }
        for opened in self.opened_by_conn.values() {
            for device in opened {
                let replace = out.get(device).is_none_or(|cur| {
                    interest_rank(&MachineInterest::Visible) > interest_rank(cur)
                });
                if replace {
                    out.insert(device.clone(), MachineInterest::Visible);
                }
            }
        }
        for device in &self.host_holds {
            out.entry(device.clone())
                .or_insert(MachineInterest::Visible);
        }
        for device in &self.child_machines {
            out.entry(device.clone())
                .or_insert(MachineInterest::Visible);
        }
        out
    }

    /// Each launched-child machine's place in launch order (0 = the newest launch).
    pub(super) fn child_ranks(&self) -> HashMap<String, usize> {
        self.child_machines
            .iter()
            .enumerate()
            .map(|(rank, device)| (device.clone(), rank))
            .collect()
    }

    /// Link priority of each wanted (`Focus` / `Visible`) device, see [PRIORITY_FOCUS].
    pub(super) fn priorities(&self) -> HashMap<String, u8> {
        let mut out: HashMap<String, u8> = HashMap::new();
        let mut raise = |device: &String, priority: u8| {
            let cur = out.entry(device.clone()).or_insert(priority);
            *cur = (*cur).max(priority);
        };
        for map in self.by_conn.values() {
            for (device, level) in map {
                match level {
                    MachineInterest::Focus => raise(device, PRIORITY_FOCUS),
                    MachineInterest::Visible => raise(device, PRIORITY_UI),
                    MachineInterest::Summary | MachineInterest::Unknown(_) => {}
                }
            }
        }
        for device in self.opened_by_conn.values().flatten() {
            raise(device, PRIORITY_UI);
        }
        for device in &self.child_machines {
            raise(device, PRIORITY_CHILD);
        }
        for device in &self.host_holds {
            raise(device, PRIORITY_HOLD);
        }
        out
    }
}
