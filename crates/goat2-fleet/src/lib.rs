//! goat2-fleet (PRD part4/plan.md, crate table): this device's measurement and its fleet
//! projection. Knows only goat2-contracts; goat2-host wires it (reads with [probe::read] once per
//! pressure sample, keeps its own pressure classification, serves [this_device] on
//! `subscribe_fleet`).

pub mod admission;
pub mod auto_update;
pub mod availability;
pub mod decommission;
pub mod desktop_app;
pub mod identity;
pub mod label;
pub mod linux_pressure;
pub mod memory;
pub mod naming;
pub mod overload_alert;
pub mod placement;
pub mod probe;
pub mod usage;
pub mod work;

use goat2_contracts::{
    FleetMachine, FleetSnapshot, FleetSummary, HostAdmission, HostDiskPressure, HostPressure,
    HostSample, MachineRef, MachineState, MachineStatus,
};

pub use probe::Reading;

/// Project available daily readings for bound devices; warning thresholds do not stop traffic.
pub fn fleet_relay_usage(
    per_machine_bytes: std::collections::BTreeMap<String, u64>,
) -> Option<goat2_contracts::FleetRelayUsage> {
    if per_machine_bytes.len() > 1000 {
        return None;
    }
    let mut total = 0_u64;
    for (id, bytes) in &per_machine_bytes {
        machine_ref(id, "device")?;
        total = total.checked_add(*bytes)?;
        if total > goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER {
            return None;
        }
    }
    Some(goat2_contracts::FleetRelayUsage {
        bytes_today: total,
        cap_bytes: 30_000_000_000,
        device_warning_bytes: 5_000_000_000,
        per_machine_bytes,
    })
}

/// Most bytes one machine's summary may take on the mesh (PRD mesh.md R3, mesh-design.md: "256B
/// 이하 요약(기다리는 수, 도는 수, GOAT 2 켜짐)").
pub const SUMMARY_MAX_BYTES: usize = 256;

/// Longest machine id or name (lane C's MachineRef bound).
const MAX_REF_LEN: usize = 256;

/// This device's MachineRef: `node_id` is the persisted device id ([identity::device_id], never
/// the hostname: hostnames change and repeat; owner decision 2026-11-29), `name` the label people
/// see ([label::machine_label]). None when the id is not one lane C accepts (ASCII alphanumeric
/// first, then alphanumeric, `.`, `_`, `-`, at most 256): a hand-edited file is never rewritten,
/// the fleet feed just stays off.
pub fn machine_ref(device_id: &str, label: &str) -> Option<MachineRef> {
    let valid = !device_id.is_empty()
        && device_id.len() <= MAX_REF_LEN
        && device_id
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-')));
    valid.then(|| MachineRef {
        node_id: device_id.to_owned(),
        name: clean_name(label).unwrap_or_else(|| "GOAT environment".to_owned()),
    })
}

/// ECMAScript `\s` as lane C trims text (goat2-contracts serde_util::is_ecmascript_whitespace, crate
/// private there): includes U+FEFF, excludes U+0085, unlike `char::is_whitespace`.
pub(crate) fn is_ecmascript_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// One line, trimmed as lane C trims, at most 256 UTF-16 units (lane C's MachineRef name rule).
fn clean_name(label: &str) -> Option<String> {
    let mut out = String::new();
    let mut units = 0;
    for c in label
        .trim_matches(is_ecmascript_whitespace)
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}'))
    {
        units += c.len_utf16();
        if units > MAX_REF_LEN {
            break;
        }
        out.push(c);
    }
    let out = out.trim_matches(is_ecmascript_whitespace).to_owned();
    (!out.is_empty()).then_some(out)
}

/// This device's HostSample from one reading and the host's own pressure and admission. None
/// until CPU and memory have both been read (lane C's HostSample needs both): the machine then
/// shows no numbers instead of made-up zeros.
///
/// CPU and memory are percentages as v1 Fleet draws them (fleetTelemetry.ts:73-85: CPU busy x 100;
/// memory used = total - available). `maxThreads` is null: GOAT 2 has no per-machine thread cap
/// (owner decision 2026-11-29, no fixed run cap). `heavySlots` is [heavy_slots] of
/// `active_work`: the host scheduler's live count of heavy work it holds (admitted runs, those
/// parked on a child wait included, plus workspace preparations in flight).
pub fn host_sample(
    reading: &Reading,
    pressure: HostPressure,
    disk: HostDiskPressure,
    admission: HostAdmission,
    active_work: usize,
) -> Option<HostSample> {
    let cpu = reading.cpu_utilization.filter(|c| c.is_finite())?;
    let total = reading.memory_total_bytes.filter(|t| *t > 0)?;
    let available = reading.memory_available_bytes?.min(total);
    Some(HostSample {
        cpu_percent: (cpu * 100.0).round().clamp(0.0, 100.0) as u32,
        memory_used_bytes: total - available,
        memory_total_bytes: total,
        load_per_core: reading
            .load_per_core
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| (v * 100.0).round() / 100.0),
        disk,
        max_threads: None,
        heavy_slots: heavy_slots(active_work, &admission),
        pressure,
        admission,
        folders_not_responding: Vec::new(),
        // Filled by the host from its own availability log (availability.rs).
        availability: None,
        top_agents: Vec::new(),
        offload_plan: None,
    })
}

/// Heavy-work slots a machine holds: the scheduler's active count (admitted runs, parked ones
/// included, plus workspace preparations), never below the runs admission counts as running (the
/// two are read at slightly different moments), saturating at `u32::MAX`.
pub fn heavy_slots(active_work: usize, admission: &HostAdmission) -> u32 {
    u32::try_from(active_work)
        .unwrap_or(u32::MAX)
        .max(admission.running)
}

/// The fleet as this host sees it in stage A: this device alone, online (it answers, since it
/// is the one answering), reached locally (no path), with its host version.
/// `work`: the host's counters ([work::WorkCounter]); None while they are not known yet.
pub fn this_device(
    machine: MachineRef,
    version: &str,
    sample: Option<HostSample>,
    work: Option<goat2_contracts::FleetMachineWork>,
) -> FleetSnapshot {
    FleetSnapshot {
        relay: None,
        machines: vec![FleetMachine {
            status: MachineStatus {
                machine,
                state: MachineState::Online,
                enabled: None,
                hidden: None,
                path: None,
                direct_route: None,
                link: None,
                last_seen_at: None,
                version: clean_name(version),
            },
            sample,
            cached: None,
            work,
            // remote machines only: this machine's own threads reach its clients as cards
            live_heads: None,
            // remote machines only: a join handshake names the machine joined through, never this one
            pen_node_id: None,
        }],
        // host-raised alerts (identity) are added by the host (R-D)
        alerts: Vec::new(),
        // the control record's fields (P4-15) are added by the host while it runs
        control_plane: None,
        home: None,
    }
}

/// This machine's mesh summary: runs waiting, runs running, GOAT 2 on (PRD mesh-design.md "작은
/// 요약"). A host that answers is on, so `goat_running` is true when the host itself builds it.
pub fn summary(admission: &HostAdmission, goat_running: bool) -> FleetSummary {
    FleetSummary {
        waiting: admission.waiting,
        running: admission.running,
        goat_running,
    }
}

/// The summary as it goes on the mesh: lane C's FleetSummary as compact JSON (written field by
/// field, so the crate stays on goat2-contracts + libc; the tests check it equals serde's), at most
/// [SUMMARY_MAX_BYTES].
pub fn summary_bytes(summary: &FleetSummary) -> Vec<u8> {
    let bytes = format!(
        r#"{{"waiting":{},"running":{},"goatRunning":{}}}"#,
        summary.waiting, summary.running, summary.goat_running
    )
    .into_bytes();
    debug_assert!(bytes.len() <= SUMMARY_MAX_BYTES);
    bytes
}

/// Pen relay and direct traffic counters for fleet and host telemetry projection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelayTrafficCounters {
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub relayed_connections: u32,
    pub direct_connections: u32,
    pub active_relay_url: Option<String>,
}

impl RelayTrafficCounters {
    /// Record inbound and outbound bytes transferred over the mesh link.
    pub fn add_bytes(&mut self, in_bytes: u64, out_bytes: u64) {
        self.bytes_in = self.bytes_in.saturating_add(in_bytes);
        self.bytes_out = self.bytes_out.saturating_add(out_bytes);
    }

    /// Total inbound plus outbound bytes recorded.
    pub fn total_bytes(&self) -> u64 {
        self.bytes_in.saturating_add(self.bytes_out)
    }

    /// Merge another counter snapshot into this aggregate.
    pub fn merge(&mut self, other: &Self) {
        self.bytes_in = self.bytes_in.saturating_add(other.bytes_in);
        self.bytes_out = self.bytes_out.saturating_add(other.bytes_out);
        self.relayed_connections = self
            .relayed_connections
            .saturating_add(other.relayed_connections);
        self.direct_connections = self
            .direct_connections
            .saturating_add(other.direct_connections);
        if self.active_relay_url.is_none() {
            self.active_relay_url = other.active_relay_url.clone();
        }
    }

    /// True when any relayed connection or active relay URL is currently recorded.
    pub fn is_relayed(&self) -> bool {
        self.relayed_connections > 0 || self.active_relay_url.is_some()
    }
}

/// Combined host sample telemetry with cordon/drain state and relay traffic counters.
#[derive(Debug, Clone, PartialEq)]
pub struct HostSampleTelemetry {
    pub sample: HostSample,
    pub drain_state: admission::DrainState,
    pub relay: RelayTrafficCounters,
}

/// Combined fleet machine telemetry with cordon/drain state and optional relay counters.
#[derive(Debug, Clone, PartialEq)]
pub struct FleetMachineTelemetry {
    pub machine: FleetMachine,
    pub drain_state: admission::DrainState,
    pub relay: Option<RelayTrafficCounters>,
}

/// Project a [HostSample] together with its current [admission::DrainState] and [RelayTrafficCounters].
pub fn project_host_sample_telemetry(
    sample: &HostSample,
    drain_state: admission::DrainState,
    relay: RelayTrafficCounters,
) -> HostSampleTelemetry {
    HostSampleTelemetry {
        sample: sample.clone(),
        drain_state,
        relay,
    }
}

/// Project a [FleetMachine] together with its current [admission::DrainState] and optional
/// [RelayTrafficCounters].
pub fn project_fleet_machine_telemetry(
    machine: &FleetMachine,
    drain_state: admission::DrainState,
    relay: Option<RelayTrafficCounters>,
) -> FleetMachineTelemetry {
    FleetMachineTelemetry {
        machine: machine.clone(),
        drain_state,
        relay,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::HostPressureLevel;

    fn pressure() -> HostPressure {
        HostPressure {
            level: HostPressureLevel::Ok,
            hard_hold: None,
            since: "2026-11-29T00:00:00.000Z".into(),
            reasons: vec![],
            load_per_core: Some(0.5),
            event_loop_delay_ms: None,
        }
    }
    fn disk() -> HostDiskPressure {
        HostDiskPressure {
            level: HostPressureLevel::Ok,
            since: "2026-11-29T00:00:00.000Z".into(),
            available_bytes: 300,
            total_bytes: 1000,
        }
    }
    fn admission() -> HostAdmission {
        HostAdmission {
            running: 2,
            waiting: 1,
            waiting_thread_ids: vec![],
            max_runs: None,
        }
    }
    fn reading() -> Reading {
        Reading {
            load_per_core: Some(0.625),
            cpu_utilization: Some(0.426),
            memory_available_bytes: Some(6 << 30),
            memory_total_bytes: Some(16 << 30),
            disk_available_bytes: Some(300),
            disk_total_bytes: Some(1000),
            ..Reading::default()
        }
    }

    #[test]
    fn the_sample_uses_v1_percentages_and_used_memory() {
        let s = host_sample(&reading(), pressure(), disk(), admission(), 2).unwrap();
        assert_eq!(s.cpu_percent, 43);
        assert_eq!(s.memory_total_bytes, 16 << 30);
        assert_eq!(s.memory_used_bytes, 10 << 30);
        assert_eq!(s.load_per_core, Some(0.63));
        assert_eq!(s.max_threads, None);
        assert_eq!(s.admission.running, 2);
        // It is a valid lane C frame value.
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<HostSample>(&json).unwrap(), s);
    }

    #[test]
    fn heavy_slots_follow_the_heavy_work_the_host_holds() {
        // Idle host: no heavy slot held.
        let mut idle = admission();
        idle.running = 0;
        let s = host_sample(&reading(), pressure(), disk(), idle.clone(), 0).unwrap();
        assert_eq!(s.heavy_slots, 0);
        // Two running runs, one parked on a child wait and one workspace preparation: four held.
        let s = host_sample(&reading(), pressure(), disk(), admission(), 4).unwrap();
        assert_eq!(s.heavy_slots, 4);
        assert_eq!(s.admission.running, 2);
        // Never below what admission counts as running (the two reads race by a moment).
        assert_eq!(heavy_slots(1, &admission()), 2);
        // Saturates instead of wrapping on a 64-bit count.
        assert_eq!(heavy_slots(usize::MAX, &idle), u32::MAX);
        // The measured value is what goes on the wire.
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["heavySlots"], 4);
    }

    #[test]
    fn a_host_without_a_load_average_is_ranked_by_its_cpu() {
        // Windows reports no load average: placement takes CPU busy instead of a flat 0.5.
        let mut r = reading();
        r.load_per_core = None;
        r.cpu_utilization = Some(0.89);
        let s = host_sample(&r, pressure(), disk(), admission(), 2).unwrap();
        assert_eq!(
            s.load_per_core, None,
            "the Machines card still shows no load"
        );
        assert_eq!(placement::cpu_as_load(&s), 0.89);
    }

    #[test]
    fn no_sample_until_cpu_and_memory_are_read() {
        let mut r = reading();
        r.cpu_utilization = None;
        assert_eq!(host_sample(&r, pressure(), disk(), admission(), 2), None);
        let mut r = reading();
        r.memory_total_bytes = Some(0);
        assert_eq!(host_sample(&r, pressure(), disk(), admission(), 2), None);
        // Available above total (a racing read) counts as nothing used, never an underflow.
        let mut r = reading();
        r.memory_available_bytes = Some(u64::MAX);
        assert_eq!(
            host_sample(&r, pressure(), disk(), admission(), 2)
                .unwrap()
                .memory_used_bytes,
            0
        );
        // Load is optional (Windows has none).
        let mut r = reading();
        r.load_per_core = None;
        assert_eq!(
            host_sample(&r, pressure(), disk(), admission(), 2)
                .unwrap()
                .load_per_core,
            None
        );
    }

    #[test]
    fn this_device_is_one_online_machine() {
        let snap = this_device(
            machine_ref("box-id", "Box").unwrap(),
            "0.0.0+abc",
            None,
            None,
        );
        assert_eq!(snap.machines.len(), 1);
        let status = &snap.machines[0].status;
        assert_eq!(status.state, MachineState::Online);
        assert_eq!(status.version.as_deref(), Some("0.0.0+abc"));
        let json = serde_json::to_string(&snap).unwrap();
        assert_eq!(serde_json::from_str::<FleetSnapshot>(&json).unwrap(), snap);
    }

    #[test]
    fn machine_ref_is_the_device_id_named_by_the_label() {
        let m = machine_ref(
            "0b8f3c1e-5d2a-4c6e-9f10-2a3b4c5d6e7f",
            "김병준의 MacBook Pro (2)",
        )
        .unwrap();
        assert_eq!(m.node_id, "0b8f3c1e-5d2a-4c6e-9f10-2a3b4c5d6e7f");
        assert_eq!(m.name, "김병준의 MacBook Pro (2)");
        assert_eq!(machine_ref("id", "  \n ").unwrap().name, "GOAT environment");
        // Trimmed as lane C trims (U+FEFF is whitespace there), so the name always serializes.
        assert_eq!(
            machine_ref("id", "\u{feff}").unwrap().name,
            "GOAT environment"
        );
        assert_eq!(
            machine_ref("id", "\u{feff} Box \u{feff}").unwrap().name,
            "Box"
        );
        // An id lane C refuses gives no machine (never a rewritten file).
        for bad in ["", "-lead", "has space", "ü", &"x".repeat(257)] {
            assert_eq!(machine_ref(bad, "x"), None, "{bad}");
        }
        let long = "가".repeat(400);
        assert_eq!(machine_ref("a", &long).unwrap().name.chars().count(), 256);
        // Every one serializes and reads back as lane C's MachineRef.
        for m in [
            machine_ref("a", "b").unwrap(),
            machine_ref("a.b_c-d", "line\u{2028}break").unwrap(),
            machine_ref(&"x".repeat(256), &"😀".repeat(200)).unwrap(),
        ] {
            let json = serde_json::to_string(&m).unwrap();
            assert_eq!(serde_json::from_str::<MachineRef>(&json).unwrap(), m);
        }
    }

    #[test]
    fn the_summary_stays_within_256_bytes_at_its_largest() {
        let max = HostAdmission {
            running: u32::MAX,
            waiting: u32::MAX,
            waiting_thread_ids: vec![],
            max_runs: None,
        };
        let bytes = summary_bytes(&summary(&max, false));
        assert!(bytes.len() <= SUMMARY_MAX_BYTES, "{}", bytes.len());
        // Byte for byte what serde writes for lane C's FleetSummary.
        for s in [summary(&max, false), summary(&admission(), true)] {
            assert_eq!(summary_bytes(&s), serde_json::to_vec(&s).unwrap());
        }
        assert_eq!(
            String::from_utf8(summary_bytes(&summary(&admission(), true))).unwrap(),
            r#"{"waiting":1,"running":2,"goatRunning":true}"#
        );
    }

    #[test]
    fn this_machine_reads() {
        let dir = tempfile::tempdir().unwrap();
        let r = probe::read(dir.path());
        if cfg!(any(target_os = "macos", target_os = "linux", windows)) {
            // Windows has no load average (v1 hostCapacity.ts loadAverageForPlatform).
            assert_eq!(r.load_per_core.is_some(), cfg!(unix));
            assert!(r.cpu_utilization.is_some_and(|c| (0.0..=1.0).contains(&c)));
            assert!(
                r.memory_free_ratio()
                    .is_some_and(|m| (0.0..=1.0).contains(&m))
            );
            assert!(r.memory_total_bytes.is_some_and(|t| t > 0));
            assert!(r.memory_available_bytes <= r.memory_total_bytes);
            assert!(r.disk_available_bytes.is_some_and(|d| d > 0));
            assert!(r.disk_total_bytes >= r.disk_available_bytes);
            assert!(probe::hostname().is_some_and(|h| !h.is_empty()));
        }
    }

    #[test]
    fn windows_cpu_ticks_count_idle_inside_kernel_time() {
        assert_eq!(probe::filetime(5, 0), 5);
        assert_eq!(probe::filetime(0, 1), 1 << 32);
        assert_eq!(
            probe::filetime(u32::MAX, 2),
            (2 << 32) | u64::from(u32::MAX)
        );
        // Kernel time includes idle: total is kernel + user, not idle + kernel + user.
        let before = probe::windows_cpu_ticks(100, 300, 100).unwrap();
        assert_eq!(before, (100, 400));
        // Next read: 60 more idle, 80 more kernel (of which 60 idle), 20 more user -> busy 40 of 100.
        let after = probe::windows_cpu_ticks(160, 380, 120).unwrap();
        let busy = probe::utilization(before, after, false).unwrap();
        assert!((busy - 0.4).abs() < 1e-9, "{busy}");
        assert_eq!(probe::windows_cpu_ticks(10, 5, 1), None);
        assert_eq!(probe::windows_cpu_ticks(0, u64::MAX, 1), None);
    }

    #[test]
    fn relay_counters_and_telemetry_projections_preserve_values_and_saturate() {
        let mut a = RelayTrafficCounters::default();
        assert_eq!(a.total_bytes(), 0);
        assert!(!a.is_relayed());
        a.add_bytes(120, 380);
        assert_eq!(a.bytes_in, 120);
        assert_eq!(a.bytes_out, 380);
        assert_eq!(a.total_bytes(), 500);

        let b = RelayTrafficCounters {
            bytes_in: 50,
            bytes_out: 70,
            relayed_connections: 1,
            direct_connections: 2,
            active_relay_url: Some("https://relay.example.invalid".to_owned()),
        };
        a.merge(&b);
        assert_eq!(a.bytes_in, 170);
        assert_eq!(a.bytes_out, 450);
        assert_eq!(a.total_bytes(), 620);
        assert_eq!(a.relayed_connections, 1);
        assert_eq!(a.direct_connections, 2);
        assert_eq!(
            a.active_relay_url.as_deref(),
            Some("https://relay.example.invalid")
        );
        assert!(a.is_relayed());

        // Saturating arithmetic prevents overflow on extreme byte counts.
        let mut sat = RelayTrafficCounters {
            bytes_in: u64::MAX - 5,
            bytes_out: 10,
            ..Default::default()
        };
        sat.add_bytes(100, 20);
        assert_eq!(sat.bytes_in, u64::MAX);
        assert_eq!(sat.total_bytes(), u64::MAX);

        let sample = host_sample(&reading(), pressure(), disk(), admission(), 2).unwrap();
        let projected_sample =
            project_host_sample_telemetry(&sample, admission::DrainState::Cordoned, a.clone());
        assert_eq!(projected_sample.sample, sample);
        assert_eq!(
            projected_sample.drain_state,
            admission::DrainState::Cordoned
        );
        assert_eq!(projected_sample.relay, a);

        let snap = this_device(
            machine_ref("box-id", "Box").unwrap(),
            "0.0.0+abc",
            Some(sample),
            None,
        );
        let projected_machine = project_fleet_machine_telemetry(
            &snap.machines[0],
            admission::DrainState::Draining,
            Some(a.clone()),
        );
        assert_eq!(projected_machine.machine, snap.machines[0]);
        assert_eq!(
            projected_machine.drain_state,
            admission::DrainState::Draining
        );
        assert_eq!(projected_machine.relay, Some(a));
    }
}

#[cfg(test)]
mod relay_tests {
    use super::*;
    use std::collections::BTreeMap;
    #[test]
    fn relay_totals_and_bounds_are_informational() {
        let empty = fleet_relay_usage(BTreeMap::new()).unwrap();
        assert_eq!(empty.bytes_today, 0);
        assert_eq!(
            (empty.cap_bytes, empty.device_warning_bytes),
            (30_000_000_000, 5_000_000_000)
        );
        let readings = BTreeMap::from([("a".into(), 30_000_000_000), ("b".into(), 5_000_000_001)]);
        assert_eq!(
            fleet_relay_usage(readings).unwrap().bytes_today,
            35_000_000_001
        );
        assert!(fleet_relay_usage(BTreeMap::from([("bad/id".into(), 0)])).is_none());
        assert!(
            fleet_relay_usage(BTreeMap::from([
                ("a".into(), goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER),
                ("b".into(), 1)
            ]))
            .is_none()
        );
        assert!(fleet_relay_usage((0..1001).map(|i| (format!("d{i}"), 0)).collect()).is_none());
    }
}
