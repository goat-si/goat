//! End-to-end deterministic tests for Linux `/proc/meminfo` + cgroup v2 `inactive_file` and
//! `memory.pressure` / `cpu.pressure` PSI evaluation through [`crate::pressure`].

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{
    CpuPsi, FixtureLinuxPressureReader, Level, Monitor, Psi, SAMPLE_INTERVAL, Sample, Settings,
    Signal, classify,
};

const MOUNTINFO: &str = "29 23 0:26 / /sys/fs/cgroup rw,nosuid,nodev,noexec - cgroup2 cgroup2 rw\n";

const MEMINFO_HEALTHY_16G: &str = "\
MemTotal:       16777216 kB
MemFree:         2097152 kB
MemAvailable:   12582912 kB
Inactive(file):  6291456 kB
SReclaimable:    1048576 kB
";

fn at(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

fn enabled_settings() -> Settings {
    Settings {
        hard_admission_enabled: true,
        ..Settings::default()
    }
}

#[test]
fn container_reclaimable_inactive_file_is_deducted_from_reported_usage_without_false_alarm() {
    // 4 GiB container holding 3.6 GiB current of which 2.6 GiB is reclaimable inactive_file:
    // working set is 1.0 GiB so 3.0 GiB is reported available, and PSI is quiet -> Level::Ok.
    let reader = FixtureLinuxPressureReader::new()
        .with_file("/proc/meminfo", MEMINFO_HEALTHY_16G)
        .with_file(
            "/proc/pressure/memory",
            "some avg10=0.00 avg60=0.00 avg300=0.00 total=0\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
        )
        .with_file(
            "/proc/pressure/cpu",
            "some avg10=1.00 avg60=0.50 avg300=0.20 total=10\n",
        )
        .with_file("/proc/self/cgroup", "0::/container\n")
        .with_file("/proc/self/mountinfo", MOUNTINFO)
        .with_file("/sys/fs/cgroup/container/memory.max", "4294967296\n")
        .with_file("/sys/fs/cgroup/container/memory.current", "3865470566\n")
        .with_file(
            "/sys/fs/cgroup/container/memory.stat",
            "anon 1073741824\ninactive_file 2791728742\n",
        )
        .with_file(
            "/sys/fs/cgroup/container/memory.pressure",
            "some avg10=0.00 avg60=0.00 avg300=0.00 total=0\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
        )
        .with_file(
            "/sys/fs/cgroup/container/cpu.pressure",
            "some avg10=2.00 avg60=1.00 avg300=0.50 total=10\n",
        );

    let sample = Sample::from_linux_reader(&reader).expect("reads container fixture");
    assert_eq!(sample.memory_total_bytes, Some(4_294_967_296));
    assert_eq!(sample.memory_available_bytes, Some(3_221_225_472));
    let (level, reasons) = classify(&sample, &enabled_settings(), 1.0);
    assert_eq!(level, Level::Ok);
    assert!(reasons.is_empty());
}

#[test]
fn cgroup_memory_and_cpu_psi_spikes_escalate_elevated_and_critical() {
    let base = FixtureLinuxPressureReader::new()
        .with_file("/proc/meminfo", MEMINFO_HEALTHY_16G)
        .with_file("/proc/self/cgroup", "0::/kubepods/workload\n")
        .with_file("/proc/self/mountinfo", MOUNTINFO)
        .with_file(
            "/sys/fs/cgroup/kubepods/workload/memory.max",
            "4294967296\n",
        )
        .with_file(
            "/sys/fs/cgroup/kubepods/workload/memory.current",
            "3221225472\n",
        )
        .with_file(
            "/sys/fs/cgroup/kubepods/workload/memory.stat",
            "inactive_file 536870912\n",
        );

    // Elevated CPU PSI (some avg60 >= 25%) rises to Elevated after sustain.
    let cpu_elev = base.clone().with_file(
        "/sys/fs/cgroup/kubepods/workload/cpu.pressure",
        "some avg10=28.00 avg60=30.00 avg300=12.00 total=100\n",
    );
    let sample_elev = Sample::from_linux_reader(&cpu_elev).expect("cpu elevated fixture");
    let s = enabled_settings();
    let (level, reasons) = classify(&sample_elev, &s, 1.0);
    assert_eq!(level, Level::Elevated);
    assert_eq!(reasons.len(), 1);
    assert_eq!(reasons[0].signal, Signal::Cpu);
    assert!(reasons[0].message.contains("30%"));

    // Critical CPU PSI (some avg10 >= 60%) escalates to soft Critical even with hard_admission_enabled.
    let cpu_crit = base.clone().with_file(
        "/sys/fs/cgroup/kubepods/workload/cpu.pressure",
        "some avg10=72.50 avg60=40.00 avg300=15.00 total=500\n",
    );
    let sample_crit = Sample::from_linux_reader(&cpu_crit).expect("cpu critical fixture");
    let monitor = Monitor::new(s.clone(), at(0));
    let snap = monitor.feed_resources(&sample_crit, SAMPLE_INTERVAL, at(0));
    assert_eq!(snap.level, Level::Critical);
    assert!(
        !snap.hard_hold,
        "CPU PSI critical is soft, not a hard memory hold"
    );
    assert!(snap.reasons.iter().any(|r| r.signal == Signal::Cpu
        && r.level == Level::Critical
        && r.message.contains("72.5%")));

    // Memory PSI full avg10 spike escalates to Critical hard hold.
    let mem_crit = base.with_file(
        "/sys/fs/cgroup/kubepods/workload/memory.pressure",
        "some avg10=45.00 avg60=25.00 avg300=5.00 total=100\nfull avg10=28.00 avg60=10.00 avg300=2.00 total=50\n",
    );
    let sample_mem_crit = Sample::from_linux_reader(&mem_crit).expect("memory critical fixture");
    let mem_monitor = Monitor::new(s.clone(), at(0));
    let mem_snap = mem_monitor.feed_resources(&sample_mem_crit, SAMPLE_INTERVAL, at(0));
    assert_eq!(mem_snap.level, Level::Critical);
    assert!(mem_snap.hard_hold);
    assert!(
        mem_snap
            .reasons
            .iter()
            .any(|r| r.signal == Signal::Memory && r.level == Level::Critical)
    );

    // Threshold <= 0 disables CPU PSI check.
    let disabled = Settings {
        elevated_cpu_psi_some_percent: 0.0,
        critical_cpu_psi_some_percent: 0.0,
        ..s
    };
    assert_eq!(classify(&sample_crit, &disabled, 1.0).0, Level::Ok);
}

#[test]
fn absent_cgroup_v2_falls_back_cleanly_to_meminfo_and_system_psi() {
    let low_mem_no_available = "\
MemTotal:       16777216 kB
MemFree:          262144 kB
Inactive(file):   262144 kB
SReclaimable:          0 kB
";
    let reader = FixtureLinuxPressureReader::new()
        .with_file("/proc/meminfo", low_mem_no_available)
        .with_file(
            "/proc/pressure/cpu",
            "some avg10=2.00 avg60=1.00 avg300=0.50 total=10\n",
        );

    let sample = Sample::from_linux_reader(&reader).expect("fallback reads meminfo without cgroup");
    assert_eq!(sample.memory_total_bytes, Some(16_777_216 * 1024));
    assert_eq!(sample.memory_available_bytes, Some(524_288 * 1024));
    assert_eq!(sample.memory_psi, None);
    assert_eq!(
        sample.cpu_psi,
        Some(CpuPsi {
            some_avg10: 2.0,
            some_avg60: 1.0,
            full_avg10: None,
            full_avg60: None,
        })
    );
    // 512 MiB / 16 GiB = 3.125% <= 5% critical threshold.
    let (level, reasons) = classify(&sample, &enabled_settings(), 1.0);
    assert_eq!(level, Level::Critical);
    assert_eq!(reasons[0].signal, Signal::Memory);
    assert_eq!(sample.reading().cpu_psi, sample.cpu_psi);
    assert_eq!(sample.reading().memory_psi, Option::<Psi>::None);
}
