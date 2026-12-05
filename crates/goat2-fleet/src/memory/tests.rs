//! Recorded Macs (fixtures/, one 32 GB Mac mini with 16 KB pages, 2026-12-05) and Linux readings.

use super::*;

const IDLE_BIG_CACHE: &str = include_str!("fixtures/macos-idle-big-cache.txt");
const ACTIVE_CACHE: &str = include_str!("fixtures/macos-active-cache.txt");
const WARN: &str = include_str!("fixtures/macos-warn.txt");
const HEAVY_SWAP: &str = include_str!("fixtures/macos-heavy-swap.txt");

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const MIB: f64 = 1024.0 * 1024.0;

fn two(text: &str) -> (MacRecord, MacRecord) {
    let recs = mac_recording(text);
    assert_eq!(recs.len(), 2, "two snapshots 30 s apart");
    (recs[0].clone(), recs[1].clone())
}

fn rate(text: &str) -> f64 {
    let (a, b) = two(text);
    swap_rate(&a.vm, &b.vm, Duration::from_secs(b.at_secs - a.at_secs)).unwrap()
}

#[test]
fn vm_stat_is_read_as_it_prints() {
    let (a, _) = two(ACTIVE_CACHE);
    assert_eq!(a.name, "active_cache");
    assert_eq!(a.kernel, Some(KernelPressure::Normal));
    assert_eq!(a.total_bytes, 34_359_738_368);
    assert_eq!(a.vm.page_size, 16_384);
    assert_eq!(a.vm.free, 6_866);
    assert_eq!(a.vm.active, 846_804);
    assert_eq!(a.vm.inactive, 845_171);
    assert_eq!(a.vm.file_backed, 1_594_559);
    assert_eq!(a.vm.anonymous, 97_476);
    assert_eq!(a.vm.compressor, 52_772);
    assert_eq!(a.vm.swapins, 30_113_060);
    assert_eq!(a.vm.swapouts, 38_750_278);
    assert_eq!(two(WARN).0.kernel, Some(KernelPressure::Warn));
    assert_eq!(two(HEAVY_SWAP).0.kernel, Some(KernelPressure::Critical));
}

#[test]
fn a_mac_holding_its_build_output_in_cache_has_that_cache_available() {
    // 22 GB of mapped build output on the active list: GOAT 1's free + inactive reading called
    // 13 GB of 32 free, Activity Monitor counts the file cache as available: 25 GB.
    let (a, _) = two(ACTIVE_CACHE);
    assert_eq!(a.vm.free_inactive_bytes(), 13_960_757_248);
    assert_eq!(a.vm.used_bytes(), 7_538_950_144);
    assert_eq!(a.vm.available_bytes(a.total_bytes), 26_820_788_224);
    assert!(a.vm.cached_bytes() as f64 / GIB > 24.0);
}

#[test]
fn idle_app_memory_counts_as_used_as_activity_monitor_counts_it() {
    // Inactive anonymous pages are app memory the Mac must compress or swap to reuse; GOAT 1
    // counted them as free (70%), Activity Monitor as used (56% available).
    let (a, _) = two(IDLE_BIG_CACHE);
    assert_eq!(a.vm.free_inactive_bytes(), 24_087_330_816);
    assert_eq!(a.vm.available_bytes(a.total_bytes), 19_203_506_176);
}

#[test]
fn swap_traffic_is_swapped_in_plus_swapped_out_per_second() {
    assert_eq!(rate(IDLE_BIG_CACHE), 0.0);
    assert!(
        (rate(WARN) / MIB - 1.6).abs() < 0.01,
        "{}",
        rate(WARN) / MIB
    );
    assert!(
        (rate(HEAVY_SWAP) / MIB - 223.64).abs() < 0.01,
        "{}",
        rate(HEAVY_SWAP) / MIB
    );
    let (a, b) = two(WARN);
    assert_eq!(
        swap_rate(&b.vm, &a.vm, Duration::from_secs(30)),
        None,
        "counters went back"
    );
    assert_eq!(swap_rate(&a.vm, &b.vm, Duration::ZERO), None);
}

#[test]
fn used_never_exceeds_the_total() {
    let vm = MacVm {
        page_size: 16_384,
        anonymous: 10_000_000,
        ..MacVm::default()
    };
    assert_eq!(vm.available_bytes(1 << 30), 0);
    assert_eq!(MacVm::from_vm_stat("Pages free: 1."), None, "no page size");
}

#[test]
fn kernel_levels_are_the_sysctl_values() {
    assert_eq!(KernelPressure::from_sysctl(1), Some(KernelPressure::Normal));
    assert_eq!(KernelPressure::from_sysctl(2), Some(KernelPressure::Warn));
    assert_eq!(
        KernelPressure::from_sysctl(4),
        Some(KernelPressure::Critical)
    );
    assert_eq!(KernelPressure::from_sysctl(0), None);
    assert_eq!(KernelPressure::from_sysctl(3), None);
}

#[test]
fn linux_psi_and_meminfo_parse() {
    // lidge (Linux 7.0, 32 GB), 2026-12-05, idle.
    let psi = Psi::parse(
        "some avg10=0.00 avg60=0.00 avg300=0.00 total=760282256\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=671874356\n",
    )
    .unwrap();
    assert_eq!(psi, Psi::default());
    let stalled = Psi::parse(
        "some avg10=48.31 avg60=22.05 avg300=6.10 total=1\nfull avg10=31.50 avg60=12.00 avg300=2.00 total=1\n",
    )
    .unwrap();
    assert_eq!(stalled.some_avg60, 22.05);
    assert_eq!(stalled.full_avg10, 31.5);
    assert_eq!(
        Psi::parse("some avg10=1.00 avg60=1.00 avg300=0.00 total=1\n"),
        None
    );
    assert_eq!(
        parse_meminfo(
            "MemTotal:       31881600 kB\nMemFree:         9358960 kB\nMemAvailable:   27110044 kB\n"
        ),
        Some((27_110_044 * 1024, 31_881_600 * 1024))
    );
}

const WIN_IDLE: &str = include_str!("fixtures/windows-idle.txt");
const WIN_COMMIT: &str = include_str!("fixtures/windows-commit.txt");
const WIN_LOW_AVAILABLE: &str = include_str!("fixtures/windows-low-available.txt");
const LINUX_CGROUP: &str = include_str!("fixtures/linux-cgroup-limited.txt");
const LINUX_HOST: &str = include_str!("fixtures/linux-host.txt");

/// The lines under `## <name>` in a Linux recording, up to the next `## `.
fn block(text: &str, name: &str) -> String {
    let start = text.find(&format!("## {name}\n")).expect(name) + name.len() + 4;
    let rest = &text[start..];
    rest[..rest.find("## ").unwrap_or(rest.len())].to_owned()
}

#[test]
fn windows_recordings_read_task_managers_available_and_the_commit_charge() {
    let idle = win_recording(WIN_IDLE);
    assert_eq!(idle.len(), 2);
    let w = idle[1].mem;
    assert_eq!(w.total, 33_346_736_128);
    assert_eq!(w.available, 18_439_544_832, "standby + free + zeroed");
    assert_eq!(w.commit_limit, 43_010_412_544);
    assert_eq!(w.committed, 22_134_562_816);
    assert_eq!(w.low_memory, Some(false));
    assert!((w.commit_ratio().unwrap() - 0.5146).abs() < 0.0001);
    let commit = win_recording(WIN_COMMIT)[0].mem;
    assert!((commit.commit_ratio().unwrap() - 0.9196).abs() < 0.0001);
    assert_eq!(
        commit.available, 18_068_856_832,
        "committed but untouched: RAM untouched"
    );
    let low = &win_recording(WIN_LOW_AVAILABLE)[0];
    assert_eq!(low.mem.available, 2_624_131_072);
    assert_eq!(low.page_reads_per_sec, Some(5_933));
    assert_eq!(low.paging_file_percent, Some(7));
}

#[test]
fn a_limited_cgroup_caps_available_memory_as_docker_and_the_kubelet_count_it() {
    let level = CgroupLevel::parse(
        &block(LINUX_CGROUP, "memory.max"),
        &block(LINUX_CGROUP, "memory.current"),
        LINUX_CGROUP,
    )
    .unwrap();
    assert_eq!(
        level,
        CgroupLevel {
            max: 15_706_882_048,
            current: 12_204_855_296,
            inactive_file: 1_178_443_776,
        }
    );
    // Its limit less what it holds beyond the inactive file cache.
    assert_eq!(level.available(), 4_680_470_528);
    let meminfo = parse_meminfo(LINUX_CGROUP).unwrap();
    assert_eq!(meminfo, (12_443_532 * 1024, 16_387_328 * 1024));
    assert_eq!(
        cgroup_memory(&[level], meminfo.0, meminfo.1),
        (4_680_470_528, 15_706_882_048)
    );
    // No limit at this level (an ssh session scope on lidge): nothing caps the machine.
    assert_eq!(
        CgroupLevel::parse(
            &block(LINUX_HOST, "memory.max"),
            &block(LINUX_HOST, "memory.current"),
            LINUX_HOST
        ),
        None
    );
    let machine = parse_meminfo(LINUX_HOST).unwrap();
    assert_eq!(cgroup_memory(&[], machine.0, machine.1), machine);
    // The cgroup's own PSI and the machine's, the worse of each.
    let cgroup = Psi::parse(&block(LINUX_CGROUP, "memory.pressure")).unwrap();
    let system = Psi::parse(&block(LINUX_CGROUP, "/proc/pressure/memory")).unwrap();
    assert_eq!(cgroup.worst(system).some_avg60, 0.01);
}

#[test]
fn cgroup_levels_are_read_from_the_own_cgroup_up_to_the_mount_root() {
    let write = |dir: &std::path::Path, max: &str, current: &str| {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("memory.max"), max).unwrap();
        std::fs::write(dir.join("memory.current"), current).unwrap();
        std::fs::write(dir.join("memory.stat"), "anon 1\ninactive_file 100\n").unwrap();
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // A container with its own cgroup namespace: /proc/self/cgroup reads 0::/ and its limit is
    // at the mount root (review: the walk used to stop before reading the root).
    write(root, "4000\n", "1100\n");
    let levels = cgroup_levels(root, "/");
    assert_eq!(levels.len(), 1);
    assert_eq!(levels[0].0.available(), 3000);
    // A host: the limit sits on a slice above the own cgroup, nothing at the leaf or the root.
    let host = tempfile::tempdir().unwrap();
    let slice = host.path().join("system.slice/pod");
    write(&slice, "8000\n", "2100\n");
    write(&slice.join("agent/workload"), "max\n", "2000\n");
    std::fs::create_dir_all(host.path().join("system.slice")).unwrap();
    let levels = cgroup_levels(host.path(), "/system.slice/pod/agent/workload\n");
    assert_eq!(levels.len(), 1, "{levels:?}");
    assert_eq!(levels[0].1, slice);
    assert_eq!(levels[0].0.available(), 6000);
    // No cgroup file at all (cgroup v1, or not Linux): no levels.
    assert!(cgroup_levels(&host.path().join("missing"), "/x").is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn cgroup_mount_root_resolves_membership_without_traversal() {
    let mounts = "29 23 0:26 /tenant /sys/fs/cgroup rw - cgroup2 cgroup rw\n";
    assert_eq!(
        resolve_cgroup_mount(mounts, "/tenant/work"),
        Some((std::path::PathBuf::from("/sys/fs/cgroup"), "work".into()))
    );
    assert_eq!(resolve_cgroup_mount(mounts, "/tenant/../escape"), None);
    assert_eq!(resolve_cgroup_mount(mounts, "/other/work"), None);
}

#[cfg(target_os = "linux")]
#[test]
fn high_only_leaf_is_watched_and_sampled_without_a_capacity_limit() {
    let temp = tempfile::tempdir().unwrap();
    let leaf = temp.path().join("parent/leaf");
    std::fs::create_dir_all(&leaf).unwrap();
    std::fs::write(leaf.join("memory.max"), "max\n").unwrap();
    std::fs::write(leaf.join("memory.high"), "1000\n").unwrap();
    std::fs::write(leaf.join("memory.events"), "high 1\n").unwrap();
    std::fs::write(leaf.join("memory.pressure"), "some avg10=0.00 avg60=12.00 avg300=0.00 total=1\nfull avg10=25.00 avg60=0.00 avg300=0.00 total=1\n").unwrap();
    let levels = cgroup_levels(temp.path(), "/parent/leaf");
    assert_eq!(
        cgroup_memory(
            &levels.iter().map(|(level, _)| *level).collect::<Vec<_>>(),
            8000,
            10000
        ),
        (8000, 10000)
    );
    let paths = cgroup_pressure_dirs(temp.path(), "/parent/leaf");
    assert_eq!(paths, vec![leaf.clone()]);
    let psi = cgroup_psi(&paths, None).unwrap();
    assert_eq!(psi.full_avg10, 25.0);
}

#[cfg(target_os = "linux")]
#[test]
fn pressure_discovery_includes_constrained_ancestors_with_missing_stats() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let high = root.join("high");
    let max = high.join("max");
    let leaf = max.join("leaf");
    std::fs::create_dir_all(&leaf).unwrap();
    std::fs::write(high.join("memory.high"), "2000\n").unwrap();
    std::fs::write(max.join("memory.max"), "4000\n").unwrap();
    std::fs::write(leaf.join("memory.max"), "max\n").unwrap();
    assert_eq!(
        cgroup_pressure_dirs(root, "/high/max/leaf"),
        vec![leaf, max, high]
    );
    assert!(cgroup_pressure_dirs(root, "/high/../escape").is_empty());
    std::fs::write(root.join("memory.high"), "1000\n").unwrap();
    assert_eq!(cgroup_pressure_dirs(root, "/"), vec![root.to_path_buf()]);
}
