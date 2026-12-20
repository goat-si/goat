//! Deterministic unit tests for pure Linux `/proc/meminfo` and cgroup v2 PSI/memory parsing.

use super::*;

const SAMPLE_MOUNTINFO: &str = "\
25 1 0:22 / /proc rw,nosuid,nodev,noexec - proc proc rw
29 23 0:26 / /sys/fs/cgroup rw,nosuid,nodev,noexec - cgroup2 cgroup2 rw
";

const SAMPLE_MEMINFO_16G: &str = "\
MemTotal:       16777216 kB
MemFree:         2097152 kB
MemAvailable:   12582912 kB
Buffers:          524288 kB
Cached:          8388608 kB
Inactive(file):  6291456 kB
SReclaimable:    1048576 kB
";

#[test]
fn meminfo_uses_mem_available_when_present_and_falls_back_to_inactive_file_when_absent() {
    let direct = parse_meminfo_detailed(SAMPLE_MEMINFO_16G).expect("parses with MemAvailable");
    assert!(!direct.used_fallback);
    assert_eq!(direct.total_bytes, 16_777_216 * 1024);
    assert_eq!(direct.available_bytes, 12_582_912 * 1024);
    assert_eq!(direct.inactive_file_bytes, Some(6_291_456 * 1024));

    let without_available = "\
MemTotal:       16777216 kB
MemFree:         2097152 kB
Inactive(file):  6291456 kB
SReclaimable:    1048576 kB
";
    let fallback = parse_meminfo_detailed(without_available).expect("parses via fallback");
    assert!(fallback.used_fallback);
    assert_eq!(
        fallback.available_bytes,
        (2_097_152 + 6_291_456 + 1_048_576) * 1024
    );

    let buffers_cached_fallback = "\
MemTotal:       8388608 kB
MemFree:        1048576 kB
Buffers:         524288 kB
Cached:         2097152 kB
";
    let bc = parse_meminfo_detailed(buffers_cached_fallback).expect("buffers+cached fallback");
    assert!(bc.used_fallback);
    assert_eq!(bc.available_bytes, (1_048_576 + 524_288 + 2_097_152) * 1024);

    // Clamped to MemTotal and saturating on huge values; None when MemTotal or both MemAvailable
    // and MemFree are missing.
    let overflow = "\
MemTotal:       1024 kB
MemFree:        18446744073709551615 kB
Inactive(file): 18446744073709551615 kB
";
    let clamped = parse_meminfo_detailed(overflow).expect("saturates and clamps");
    assert_eq!(clamped.available_bytes, 1024 * 1024);

    assert_eq!(parse_meminfo_detailed("MemFree: 1024 kB\n"), None);
    assert_eq!(parse_meminfo_detailed("MemTotal: 1024 kB\n"), None);
}

#[test]
fn cpu_psi_parses_some_only_and_optional_full_and_merges_worst() {
    let sys_cpu = CpuPsi::parse("some avg10=14.25 avg60=8.50 avg300=2.10 total=999\n")
        .expect("system /proc/pressure/cpu has some only");
    assert_eq!(sys_cpu.some_avg10, 14.25);
    assert_eq!(sys_cpu.some_avg60, 8.50);
    assert_eq!(sys_cpu.full_avg10, None);
    assert_eq!(sys_cpu.full_avg60, None);

    let cg_cpu = CpuPsi::parse(
        "some avg10=42.00 avg60=28.75 avg300=10.00 total=1\nfull avg10=12.50 avg60=6.25 avg300=1.00 total=1\n",
    )
    .expect("cgroup v2 cpu.pressure with full");
    assert_eq!(cg_cpu.full_avg10, Some(12.50));
    assert_eq!(cg_cpu.full_avg60, Some(6.25));

    let worst = sys_cpu.worst(cg_cpu);
    assert_eq!(worst.some_avg10, 42.00);
    assert_eq!(worst.some_avg60, 28.75);
    assert_eq!(worst.full_avg10, Some(12.50));
    assert_eq!(worst.full_avg60, Some(6.25));

    // Malformed or negative values fail closed.
    assert_eq!(CpuPsi::parse("some avg10=-1.00 avg60=0.00\n"), None);
    assert_eq!(CpuPsi::parse("some avg10=NaN avg60=0.00\n"), None);
    assert_eq!(
        CpuPsi::parse("some avg10=1.00 avg60=1.00\nfull avg10=bad\n"),
        None
    );
    assert_eq!(CpuPsi::parse("full avg10=1.00 avg60=1.00\n"), None);
}

#[test]
fn cpu_max_two_field_parser_handles_constrained_and_unlimited_values() {
    assert!(is_cpu_max_constrained("200000 100000\n"));
    assert!(is_cpu_max_constrained("50000 100000"));
    assert!(!is_cpu_max_constrained("max 100000\n"));
    assert!(!is_cpu_max_constrained("0 100000\n"));
    assert!(!is_cpu_max_constrained("200000 0\n"));
    assert!(!is_cpu_max_constrained("200000\n"));
    assert!(!is_cpu_max_constrained("200000 100000 extra\n"));
    assert!(!is_cpu_max_constrained(""));
}

#[test]
fn mount_resolution_enforces_segment_boundaries_and_rejects_traversal() {
    let mounts = "\
29 23 0:26 /tenant /sys/fs/cgroup rw - cgroup2 cgroup rw
30 23 0:27 /tenant/sub /sys/fs/cgroup/sub rw - cgroup2 cgroup rw
";
    assert_eq!(
        resolve_cgroup_v2_mount(mounts, "/tenant/work"),
        Some(("/sys/fs/cgroup".to_owned(), "work".to_owned()))
    );
    assert_eq!(
        resolve_cgroup_v2_mount(mounts, "/tenant/sub/leaf"),
        Some(("/sys/fs/cgroup/sub".to_owned(), "leaf".to_owned()))
    );
    // Prefix boundary: /tenant must not match /tenant2.
    assert_eq!(resolve_cgroup_v2_mount(mounts, "/tenant2/work"), None);
    // Traversal / Windows separator escapes are rejected.
    assert_eq!(resolve_cgroup_v2_mount(mounts, "/tenant/../escape"), None);
    assert_eq!(resolve_cgroup_v2_mount(mounts, "/tenant\\escape"), None);
}

#[test]
fn container_memory_cap_deducts_reclaimable_inactive_file_and_merges_memory_and_cpu_psi() {
    let reader = FixtureLinuxPressureReader::new()
        .with_file("/proc/meminfo", SAMPLE_MEMINFO_16G)
        .with_file(
            "/proc/pressure/memory",
            "some avg10=1.00 avg60=0.50 avg300=0.10 total=10\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
        )
        .with_file(
            "/proc/pressure/cpu",
            "some avg10=5.00 avg60=3.00 avg300=1.00 total=10\n",
        )
        .with_file("/proc/self/cgroup", "0::/kubepods/pod1/workload\n")
        .with_file("/proc/self/mountinfo", SAMPLE_MOUNTINFO)
        // Ancestor pod has a 4 GiB cap and CPU quota + elevated CPU PSI.
        .with_file("/sys/fs/cgroup/kubepods/pod1/memory.max", "4294967296\n")
        .with_file("/sys/fs/cgroup/kubepods/pod1/memory.current", "3758096384\n")
        .with_file(
            "/sys/fs/cgroup/kubepods/pod1/memory.stat",
            "anon 1610612736\nfile 2147483648\ninactive_file 1610612736\n",
        )
        .with_file("/sys/fs/cgroup/kubepods/pod1/cpu.max", "200000 100000\n")
        .with_file(
            "/sys/fs/cgroup/kubepods/pod1/cpu.pressure",
            "some avg10=65.00 avg60=32.50 avg300=12.00 total=500\nfull avg10=18.00 avg60=9.00 avg300=2.00 total=100\n",
        )
        // Leaf has no cap of its own, but reports a memory PSI spike.
        .with_file("/sys/fs/cgroup/kubepods/pod1/workload/memory.max", "max\n")
        .with_file(
            "/sys/fs/cgroup/kubepods/pod1/workload/memory.pressure",
            "some avg10=30.00 avg60=18.50 avg300=5.00 total=200\nfull avg10=24.00 avg60=7.50 avg300=1.00 total=80\n",
        );

    let reading = read_linux_pressure(&reader).expect("reads fixture");
    // 4 GiB limit - (3.5 GiB current - 1.5 GiB inactive_file) = 2.0 GiB available.
    assert_eq!(reading.memory_total_bytes, 4_294_967_296);
    assert_eq!(reading.memory_available_bytes, 2_147_483_648);
    assert_eq!(reading.cgroup_inactive_file_bytes, Some(1_610_612_736));
    assert_eq!(
        reading.machine_memory,
        Some((12_582_912 * 1024, 16_777_216 * 1024))
    );

    let mem_psi = reading.memory_psi.expect("memory psi merged");
    assert_eq!(mem_psi.some_avg60, 18.50);
    assert_eq!(mem_psi.full_avg10, 24.00);

    let cpu_psi = reading
        .cpu_psi
        .expect("cpu psi merged from constrained ancestor");
    assert_eq!(cpu_psi.some_avg10, 65.00);
    assert_eq!(cpu_psi.some_avg60, 32.50);
    assert_eq!(cpu_psi.full_avg10, Some(18.00));
}

#[test]
fn absent_cgroup_v2_files_fall_back_cleanly_to_host_meminfo_and_system_psi() {
    let reader = FixtureLinuxPressureReader::new()
        .with_file("/proc/meminfo", SAMPLE_MEMINFO_16G)
        .with_file(
            "/proc/pressure/cpu",
            "some avg10=4.00 avg60=2.50 avg300=1.00 total=10\n",
        );

    let reading = read_linux_pressure(&reader).expect("falls back without cgroup v2");
    assert_eq!(reading.memory_available_bytes, 12_582_912 * 1024);
    assert_eq!(reading.memory_total_bytes, 16_777_216 * 1024);
    assert_eq!(reading.machine_memory, None);
    assert_eq!(reading.cgroup_inactive_file_bytes, None);
    assert_eq!(reading.memory_psi, None);
    assert_eq!(
        reading.cpu_psi,
        Some(CpuPsi {
            some_avg10: 4.00,
            some_avg60: 2.50,
            full_avg10: None,
            full_avg60: None,
        })
    );
}
