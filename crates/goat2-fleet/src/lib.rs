//! goat2-fleet (PRD part4/plan.md, crate table): this device's measurement and its fleet
//! projection. Knows only goat2-contracts; goat2-host wires it (reads with [probe::read] once per
//! pressure sample, keeps its own pressure classification, serves [this_device] on
//! `subscribe_fleet`).

pub mod admission;
pub mod identity;
pub mod label;
pub mod placement;
pub mod probe;
pub mod work;

use goat2_contracts::{
    FleetMachine, FleetSnapshot, FleetSummary, HostAdmission, HostDiskPressure, HostPressure,
    HostSample, MachineRef, MachineState, MachineStatus,
};

pub use probe::Reading;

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
/// (owner decision 2026-11-29, no fixed run cap). `heavySlots` is 0: the heavy-work slots are a
/// proposal not built yet (PRD part4/plan.md, goat2-fleet row).
pub fn host_sample(
    reading: &Reading,
    pressure: HostPressure,
    disk: HostDiskPressure,
    admission: HostAdmission,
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
        heavy_slots: 0,
        pressure,
        admission,
    })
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
        machines: vec![FleetMachine {
            status: MachineStatus {
                machine,
                state: MachineState::Online,
                path: None,
                direct_route: None,
                last_seen_at: None,
                version: clean_name(version),
            },
            sample,
            cached: None,
            work,
        }],
        // host-raised alerts (identity) are added by the host (R-D)
        alerts: Vec::new(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::HostPressureLevel;

    fn pressure() -> HostPressure {
        HostPressure {
            level: HostPressureLevel::Ok,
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
        }
    }

    #[test]
    fn the_sample_uses_v1_percentages_and_used_memory() {
        let s = host_sample(&reading(), pressure(), disk(), admission()).unwrap();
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
    fn no_sample_until_cpu_and_memory_are_read() {
        let mut r = reading();
        r.cpu_utilization = None;
        assert_eq!(host_sample(&r, pressure(), disk(), admission()), None);
        let mut r = reading();
        r.memory_total_bytes = Some(0);
        assert_eq!(host_sample(&r, pressure(), disk(), admission()), None);
        // Available above total (a racing read) counts as nothing used, never an underflow.
        let mut r = reading();
        r.memory_available_bytes = Some(u64::MAX);
        assert_eq!(
            host_sample(&r, pressure(), disk(), admission())
                .unwrap()
                .memory_used_bytes,
            0
        );
        // Load is optional (Windows has none).
        let mut r = reading();
        r.load_per_core = None;
        assert_eq!(
            host_sample(&r, pressure(), disk(), admission())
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
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            assert!(r.load_per_core.is_some());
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
}
