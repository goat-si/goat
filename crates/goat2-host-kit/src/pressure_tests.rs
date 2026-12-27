use super::*;
use goat2_fleet::probe::utilization;
use std::path::{Path, PathBuf};

fn enabled_settings() -> Settings {
    Settings {
        hard_admission_enabled: true,
        ..Settings::default()
    }
}

#[test]
fn default_mode_preserves_sustained_memory_critical() {
    let m = Monitor::new(Settings::default(), at(0));
    let bad = Sample {
        memory_free_ratio: Some(0.01),
        ..Sample::default()
    };
    let first = m.feed_resources(&bad, SAMPLE_INTERVAL, at(0));
    assert_eq!(first.level, Level::Ok);
    assert!(!first.hard_hold);
    for t in (30..180).step_by(30) {
        assert_eq!(
            m.feed_resources(&bad, SAMPLE_INTERVAL, at(t)).level,
            Level::Ok
        );
    }
    let sustained = m.feed_resources(&bad, SAMPLE_INTERVAL, at(180));
    assert_eq!(sustained.level, Level::Critical);
    assert!(!sustained.hard_hold);
    let thermal = Monitor::new(Settings::default(), at(0));
    let hot = Sample {
        thermal_critical: Some(true),
        ..Sample::default()
    };
    for t in (0..=210).step_by(30) {
        let snap = thermal.feed_resources(&hot, SAMPLE_INTERVAL, at(t));
        assert_eq!(snap.level, Level::Ok);
        assert!(!snap.hard_hold);
    }
}

#[test]
fn contract_marks_only_hard_holds() {
    let off = Monitor::new(Settings::default(), at(0));
    let on = Monitor::new(enabled_settings(), at(0));
    let bad = Sample {
        memory_free_ratio: Some(0.01),
        ..Sample::default()
    };
    for t in (0..180).step_by(30) {
        off.feed_resources(&bad, SAMPLE_INTERVAL, at(t));
    }
    let soft = off.feed_resources(&bad, SAMPLE_INTERVAL, at(180));
    assert_eq!(soft.level, Level::Critical);
    let hard = on.feed_resources(&bad, SAMPLE_INTERVAL, at(0));
    for snapshot in [Snapshot::quiet(at(0)), soft] {
        let value = serde_json::to_value(snapshot.to_contract().0).unwrap();
        assert!(value.get("hardHold").is_none());
    }
    let value = serde_json::to_value(hard.to_contract().0).unwrap();
    assert_eq!(value["hardHold"], true);
    assert!(
        value["reasons"][0]["message"]
            .as_str()
            .unwrap()
            .contains("healthy for")
    );
}

#[test]
fn enabled_hold_reports_cause_and_configured_recovery_first() {
    let settings = Settings {
        critical_recover: Duration::from_secs(42),
        ..enabled_settings()
    };
    let m = Monitor::new(settings, at(0));
    let bad = Sample {
        load_per_core: Some(4.0),
        memory_free_ratio: Some(0.01),
        ..Sample::default()
    };
    let snapshot = m.feed_resources(&bad, SAMPLE_INTERVAL, at(0));
    assert!(snapshot.hard_hold);
    assert_eq!(snapshot.level, Level::Critical);
    assert_eq!(snapshot.reasons[0].signal, Signal::Memory);
    assert!(snapshot.reasons[0].message.contains("memory 1% free"));
    assert!(snapshot.busy_message().contains("healthy for 42 seconds"));
    assert!(
        snapshot.to_contract().0.reasons[0]
            .message
            .contains("healthy for 42 seconds")
    );
}

#[test]
fn default_load_and_disk_keep_legacy_sustain_and_recovery() {
    for bad in [
        loaded(4.0),
        Sample {
            disk_available_bytes: Some(10 << 30),
            ..Sample::default()
        },
    ] {
        let m = Monitor::new(Settings::default(), at(0));
        for t in (0..180).step_by(30) {
            let snap = m.feed(&bad, SAMPLE_INTERVAL, at(t));
            assert_eq!(snap.level, Level::Ok);
            assert!(!snap.hard_hold);
        }
        assert_eq!(
            m.feed(&bad, SAMPLE_INTERVAL, at(180)).level,
            Level::Critical
        );
        let good = Sample {
            load_per_core: Some(0.1),
            disk_available_bytes: Some(100 << 30),
            ..Sample::default()
        };
        for t in (210..510).step_by(30) {
            assert_eq!(m.feed(&good, SAMPLE_INTERVAL, at(t)).level, Level::Critical);
        }
        assert_eq!(m.feed(&good, SAMPLE_INTERVAL, at(510)).level, Level::Ok);
    }
}

#[test]
fn missed_recovery_window_does_not_release_on_first_returning_sample() {
    let m = Monitor::new(enabled_settings(), at(0));
    let bad = Sample {
        memory_free_ratio: Some(0.01),
        ..Sample::default()
    };
    let good = Sample {
        memory_free_ratio: Some(0.5),
        ..Sample::default()
    };
    assert!(m.feed_resources(&bad, SAMPLE_INTERVAL, at(0)).hard_hold);
    assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(30)).hard_hold);
    assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(120)).hard_hold);
    for t in [150, 180] {
        assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(t)).hard_hold);
    }
    assert!(!m.feed_resources(&good, SAMPLE_INTERVAL, at(210)).hard_hold);
}

#[test]
fn short_recovery_and_unrelated_unknown_source() {
    let settings = Settings {
        critical_recover: Duration::from_secs(5),
        ..enabled_settings()
    };
    let m = Monitor::new(settings, at(0));
    let bad = Sample {
        memory_free_ratio: Some(0.01),
        ..Sample::default()
    };
    let good = Sample {
        memory_free_ratio: Some(0.5),
        ..Sample::default()
    };
    m.feed_resources(&bad, SAMPLE_INTERVAL, at(0));
    assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(30)).hard_hold);
    assert!(!m.feed_resources(&good, SAMPLE_INTERVAL, at(60)).hard_hold);
}

#[test]
fn missed_disk_sample_resets_hard_recovery() {
    let m = Monitor::new(enabled_settings(), at(0));
    let disk = |free: u64| Sample {
        disk_available_bytes: Some(free << 30),
        disk_total_bytes: Some(1_000_000_000_000),
        ..Sample::default()
    };
    m.feed_disk_at(&disk(10), Path::new("/a"), SAMPLE_INTERVAL, at(0));
    m.feed_disk_at(&disk(100), Path::new("/a"), SAMPLE_INTERVAL, at(30));
    assert!(
        m.feed_disk_at(&disk(100), Path::new("/a"), SAMPLE_INTERVAL, at(120))
            .hard_hold
    );
}

#[test]
fn hard_sources_hold_until_their_own_continuous_recovery() {
    let cases = [
        (
            Sample {
                macos: true,
                kernel_memory_pressure: Some(KernelPressure::Critical),
                ..Sample::default()
            },
            Sample {
                macos: true,
                kernel_memory_pressure: Some(KernelPressure::Normal),
                ..Sample::default()
            },
        ),
        (
            Sample {
                macos: true,
                swap_bytes_per_sec: Some(200.0 * MIB),
                ..Sample::default()
            },
            Sample {
                macos: true,
                swap_bytes_per_sec: Some(0.0),
                ..Sample::default()
            },
        ),
        (
            Sample {
                memory_free_ratio: Some(0.01),
                ..Sample::default()
            },
            Sample {
                memory_free_ratio: Some(0.5),
                ..Sample::default()
            },
        ),
        (
            Sample {
                low_memory: Some(true),
                ..Sample::default()
            },
            Sample {
                low_memory: Some(false),
                ..Sample::default()
            },
        ),
        (
            Sample {
                commit_ratio: Some(0.99),
                ..Sample::default()
            },
            Sample {
                commit_ratio: Some(0.5),
                ..Sample::default()
            },
        ),
        (
            Sample {
                thermal_critical: Some(true),
                ..Sample::default()
            },
            Sample {
                thermal_critical: Some(false),
                ..Sample::default()
            },
        ),
    ];
    for (bad, good) in cases {
        let m = Monitor::new(enabled_settings(), at(0));
        let first = m.feed_resources(&bad, SAMPLE_INTERVAL, at(0));
        assert!(first.hard_hold);
        assert_eq!(first.level, Level::Critical);
        assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(30)).hard_hold);
        assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(60)).hard_hold);
        assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(90)).hard_hold);
        assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(119)).hard_hold);
        assert!(!m.feed_resources(&good, SAMPLE_INTERVAL, at(120)).hard_hold);
        assert_eq!(m.snapshot().level, Level::Ok);
    }
}

#[test]
fn unknown_and_other_sources_cannot_clear_a_hold() {
    let m = Monitor::new(enabled_settings(), at(0));
    let bad = Sample {
        low_memory: Some(true),
        commit_ratio: Some(0.99),
        ..Sample::default()
    };
    assert!(m.feed_resources(&bad, SAMPLE_INTERVAL, at(0)).hard_hold);
    let one = Sample {
        low_memory: Some(false),
        ..Sample::default()
    };
    for t in (30..=180).step_by(30) {
        assert!(m.feed_resources(&one, SAMPLE_INTERVAL, at(t)).hard_hold);
    }
    let both = Sample {
        low_memory: Some(false),
        commit_ratio: Some(0.5),
        ..Sample::default()
    };
    m.feed_resources(&both, SAMPLE_INTERVAL, at(210));
    m.feed_resources(&Sample::default(), SAMPLE_INTERVAL, at(240));
    for t in [270, 300, 330] {
        assert!(m.feed_resources(&both, SAMPLE_INTERVAL, at(t)).hard_hold);
    }
    assert!(!m.feed_resources(&both, SAMPLE_INTERVAL, at(360)).hard_hold);
}

#[test]
fn psi_disk_and_clock_gaps_preserve_independent_holds() {
    let m = Monitor::new(enabled_settings(), at(0));
    let bad = Sample {
        memory_psi: Some(Psi {
            full_avg10: 25.0,
            ..Psi::default()
        }),
        ..Sample::default()
    };
    let good = Sample {
        memory_psi: Some(Psi::default()),
        ..Sample::default()
    };
    let disk = |free: u64| Sample {
        disk_available_bytes: Some(free << 30),
        disk_total_bytes: Some(1_000_000_000_000),
        ..Sample::default()
    };
    assert!(m.feed_resources(&bad, SAMPLE_INTERVAL, at(0)).hard_hold);
    assert!(
        m.feed_disk_at(&disk(10), Path::new("/a"), SAMPLE_INTERVAL, at(0))
            .hard_hold
    );
    m.feed_disk_at(&disk(100), Path::new("/b"), SAMPLE_INTERVAL, at(30));
    m.feed_resources(&good, SAMPLE_INTERVAL, at(30));
    m.feed_resources(&good, SAMPLE_INTERVAL, at(60));
    m.feed_resources(&good, SAMPLE_INTERVAL, at(30)); // clock moved backwards
    m.feed_resources(&good, SAMPLE_INTERVAL, at(150)); // gap
    for t in [180, 210, 240] {
        m.feed_resources(&good, SAMPLE_INTERVAL, at(t));
    }
    assert!(m.snapshot().hard_hold); // disk A still held
    for t in [240, 270, 300] {
        assert!(
            m.feed_disk_at(&disk(100), Path::new("/a"), SAMPLE_INTERVAL, at(t))
                .hard_hold
        );
    }
    assert!(
        !m.feed_disk_at(&disk(100), Path::new("/a"), SAMPLE_INTERVAL, at(330))
            .hard_hold
    );
}

#[test]
fn load_is_soft_and_warning_requires_sustain() {
    let m = Monitor::new(enabled_settings(), at(0));
    let snap = m.feed_resources(&loaded(3.5), SAMPLE_INTERVAL, at(0));
    assert_eq!(snap.level, Level::Critical);
    assert!(!snap.hard_hold);
    let m = Monitor::new(enabled_settings(), at(0));
    for t in (0..180).step_by(30) {
        assert_eq!(
            m.feed_resources(&loaded(1.6), SAMPLE_INTERVAL, at(t)).level,
            Level::Ok
        );
    }
    assert_eq!(
        m.feed_resources(&loaded(1.6), SAMPLE_INTERVAL, at(180))
            .level,
        Level::Elevated
    );
}

fn at(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + secs)
}

fn loaded(load: f64) -> Sample {
    Sample {
        load_per_core: Some(load),
        ..Sample::default()
    }
}

#[test]
fn independent_feeds_preserve_state_and_do_not_recover_on_unknown_disk() {
    let m = Monitor::new(enabled_settings(), at(0));
    let disk = Sample {
        disk_available_bytes: Some(10 << 30),
        disk_total_bytes: Some(1_000_000_000_000),
        ..Sample::default()
    };
    for t in (0..=180).step_by(30) {
        m.feed_disk_at(&disk, Path::new("/a"), SAMPLE_INTERVAL, at(t));
        m.feed_resources(&loaded(3.5), SAMPLE_INTERVAL, at(t));
    }
    assert_eq!(m.snapshot().level, Level::Critical);
    for t in (210..=600).step_by(30) {
        m.feed_resources(&loaded(3.5), SAMPLE_INTERVAL, at(t));
        m.feed_disk_at(&Sample::default(), Path::new("/a"), SAMPLE_INTERVAL, at(t));
    }
    let snap = m.snapshot();
    assert_eq!(snap.disk_level, Level::Critical);
    assert_eq!(snap.disk_available_bytes, disk.disk_available_bytes);
    let snap = m.feed_disk_at(
        &Sample::default(),
        Path::new("/b"),
        SAMPLE_INTERVAL,
        at(630),
    );
    assert_eq!(snap.level, Level::Critical);
    // An unknown reading from another volume cannot erase A's held pressure.
    assert_eq!(snap.disk_level, Level::Critical);
    assert_eq!(snap.load_per_core, Some(3.5));
    assert_eq!(snap.disk_available_bytes, disk.disk_available_bytes);
}

#[test]
fn resource_sampler_does_not_read_disk() {
    let sampler = SystemSampler::new(PathBuf::from("/missing/goat-volume"), None);
    let sample = sampler.sample_resources();
    assert_eq!(sample.disk_available_bytes, None);
    assert!(sample.memory_total_bytes.is_some());
    assert!(goat2_fleet::probe::read_disk(Path::new("/missing/goat-volume")).is_none());
}

#[test]
fn independent_volumes_keep_holds_and_recover_only_on_own_readings() {
    let m = Monitor::new(enabled_settings(), at(0));
    let disk = |free: u64| Sample {
        disk_available_bytes: Some(free << 30),
        disk_total_bytes: Some(1_000_000_000_000),
        ..Sample::default()
    };
    for t in (0..=180).step_by(30) {
        m.feed_disk_at(&disk(10), Path::new("/a"), SAMPLE_INTERVAL, at(t));
        m.feed_disk_at(&disk(12), Path::new("/b"), SAMPLE_INTERVAL, at(t));
    }
    assert_eq!(m.snapshot().disk_level, Level::Critical);
    assert_eq!(m.snapshot().disk_available_bytes, Some(10 << 30));
    assert!(
        m.snapshot()
            .reasons
            .iter()
            .any(|r| r.message.contains("disk 10 GiB"))
    );
    for t in (210..=540).step_by(30) {
        m.feed_disk_at(&disk(100), Path::new("/b"), SAMPLE_INTERVAL, at(t));
    }
    let snap = m.feed_disk_at(
        &Sample::default(),
        Path::new("/b"),
        SAMPLE_INTERVAL,
        at(570),
    );
    assert_eq!(snap.disk_level, Level::Critical);
    assert_eq!(snap.disk_available_bytes, Some(10 << 30));
    assert!(!m.forget_disk_volume(Path::new("/a")));
    assert!(!m.forget_disk_volume(Path::new("/b")));
    m.feed_disk_at(&disk(100), Path::new("/b"), SAMPLE_INTERVAL, at(570));
    assert!(m.forget_disk_volume(Path::new("/b")));
    for t in (600..=900).step_by(30) {
        m.feed_disk_at(&disk(100), Path::new("/a"), SAMPLE_INTERVAL, at(t));
    }
    assert_eq!(m.snapshot().disk_level, Level::Ok);
}

#[test]
fn disk_updates_do_not_keep_resource_evidence_fresh() {
    let m = Monitor::new(enabled_settings(), at(0));
    let disk = Sample {
        disk_available_bytes: Some(10 << 30),
        disk_total_bytes: Some(1_000_000_000_000),
        ..Sample::default()
    };
    m.feed_resources(&loaded(3.5), SAMPLE_INTERVAL, at(0));
    for t in (0..=180).step_by(30) {
        m.feed_disk_at(&disk, Path::new("/a"), SAMPLE_INTERVAL, at(t));
    }
    let snap = m.feed_resources(&loaded(3.5), SAMPLE_INTERVAL, at(180));
    assert_eq!(snap.disk_level, Level::Critical);
    assert_eq!(snap.load_per_core, Some(3.5));
    assert_eq!(m.inner.lock().unwrap().non_disk.level, Level::Critical);
}

#[test]
fn disk_free_without_total_is_judged_by_absolute_thresholds() {
    for combined in [false, true] {
        let m = Monitor::new(enabled_settings(), at(0));
        let low = Sample {
            disk_available_bytes: Some(10 << 30),
            ..Sample::default()
        };
        for t in (0..=180).step_by(30) {
            if combined {
                m.feed(&low, SAMPLE_INTERVAL, at(t));
            } else {
                m.feed_disk_at(&low, Path::new("/a"), SAMPLE_INTERVAL, at(t));
            }
        }
        let snap = m.snapshot();
        assert_eq!(snap.disk_level, Level::Critical);
        assert_eq!(snap.disk_total_bytes, None);
        assert_eq!(snap.disk_available_bytes, low.disk_available_bytes);
    }
}

#[test]
fn pending_stalls_use_settings_and_expire() {
    let settings = Settings {
        critical_event_loop_delay_ms: 8000,
        ..enabled_settings()
    };
    let monitor = Monitor::new(settings, at(0));
    monitor.feed(
        &Sample {
            event_loop_delay_ms: Some(3999),
            ..Sample::default()
        },
        SAMPLE_INTERVAL,
        at(0),
    );
    assert!(!monitor.has_pending_stalls(at(1)));
    monitor.feed(
        &Sample {
            event_loop_delay_ms: Some(4000),
            ..Sample::default()
        },
        SAMPLE_INTERVAL,
        at(2),
    );
    assert!(monitor.has_pending_stalls(at(601)));
    assert!(!monitor.has_pending_stalls(at(602)));
}

#[test]
fn classify_uses_v1_thresholds_and_messages() {
    let s = enabled_settings();
    let (level, reasons) = classify(&loaded(3.2), &s, 1.0);
    assert_eq!(level, Level::Critical);
    assert_eq!(reasons[0].message, "load 3.2 per core (threshold 3)");
    assert_eq!(classify(&loaded(1.5), &s, 1.0).0, Level::Elevated);
    assert_eq!(classify(&loaded(1.4), &s, 1.0).0, Level::Ok);
    let mem = Sample {
        memory_free_ratio: Some(0.04),
        ..Sample::default()
    };
    let (level, reasons) = classify(&mem, &s, 1.0);
    assert_eq!(level, Level::Critical);
    assert_eq!(reasons[0].message, "memory 4% free (threshold 5%)");
    let cpu = Sample {
        cpu_utilization: Some(0.95),
        ..Sample::default()
    };
    assert_eq!(
        classify(&cpu, &s, 1.0).0,
        Level::Elevated,
        "CPU is never critical in v1"
    );
}

#[test]
fn disk_floor_is_15_gib_on_a_large_volume_and_5_percent_on_a_small_one() {
    let s = enabled_settings();
    let tb = 1_000_000_000_000u64;
    let disk = |free_gib: f64, total: u64| Sample {
        disk_available_bytes: Some((free_gib * GIB) as u64),
        disk_total_bytes: Some(total),
        ..Sample::default()
    };
    let (level, reasons) = classify(&disk(14.0, tb), &s, 1.0);
    assert_eq!(level, Level::Critical);
    assert_eq!(
        reasons[0].message,
        "disk 14 GiB free (2%), under 15 GiB and 5%"
    );
    assert_eq!(classify(&disk(16.0, tb), &s, 1.0).0, Level::Elevated);
    assert_eq!(classify(&disk(60.0, tb), &s, 1.0).0, Level::Ok);
    // A 64 GiB volume: critical under 5% (3.2 GiB), elevated under 15% (9.6 GiB).
    let small = (64.0 * GIB) as u64;
    assert_eq!(classify(&disk(10.0, small), &s, 1.0).0, Level::Ok);
    assert_eq!(classify(&disk(9.0, small), &s, 1.0).0, Level::Elevated);
    assert_eq!(classify(&disk(3.0, small), &s, 1.0).0, Level::Critical);
}

#[test]
fn a_level_rises_after_sustain_and_falls_after_recovery_with_hysteresis() {
    let s = enabled_settings();
    let mut st = State::new(at(0));
    st.step(&loaded(3.5), &s, at(0));
    assert_eq!(st.level, Level::Critical);
    st.step(&loaded(3.5), &s, at(179));
    assert_eq!(st.level, Level::Critical);
    st.step(&loaded(3.5), &s, at(180));
    assert_eq!(st.level, Level::Critical);
    assert_eq!(st.since, at(0));
    // 2.5 is under 3 but above 3 * 0.8: still inside the critical band, no recovery.
    st.step(&loaded(2.5), &s, at(200));
    st.step(&loaded(2.5), &s, at(600));
    assert_eq!(st.level, Level::Critical);
    // Clear of every loosened threshold for five minutes: back to ok.
    st.step(&loaded(0.5), &s, at(700));
    st.step(&loaded(0.5), &s, at(999));
    assert_eq!(st.level, Level::Critical);
    st.step(&loaded(0.5), &s, at(1000));
    assert_eq!(st.level, Level::Ok);
    assert!(st.reasons.is_empty());
}

#[test]
fn critical_steps_down_to_elevated_while_readings_stay_in_the_elevated_band() {
    let s = enabled_settings();
    let mut st = State::new(at(0));
    st.step(&loaded(3.5), &s, at(0));
    st.step(&loaded(3.5), &s, at(180));
    assert_eq!(st.level, Level::Critical);
    st.step(&loaded(1.6), &s, at(200));
    st.step(&loaded(1.6), &s, at(500));
    assert_eq!(st.level, Level::Elevated);
}

#[test]
fn repeated_stalls_raise_the_level_at_once_and_one_alone_does_not() {
    let s = enabled_settings();
    let stall = |ms| Sample {
        event_loop_delay_ms: Some(ms),
        ..Sample::default()
    };
    let mut st = State::new(at(0));
    st.step(&stall(6_000), &s, at(0));
    assert_eq!(st.level, Level::Ok);
    st.step(&stall(6_000), &s, at(30));
    assert_eq!(st.level, Level::Critical);
    assert_eq!(
        st.reasons[0].message,
        "GOAT server stalled 2 times over 5 s in 10 min (longest 6 s)"
    );
    let mut severe = State::new(at(0));
    severe.step(&stall(15_000), &s, at(0));
    assert_eq!(severe.level, Level::Critical);
}

#[test]
fn the_monitor_combines_disk_and_other_signals_and_a_gap_restarts_evidence() {
    let m = Monitor::new(enabled_settings(), at(0));
    let low_disk = Sample {
        disk_available_bytes: Some((10.0 * GIB) as u64),
        disk_total_bytes: Some(1_000_000_000_000),
        ..Sample::default()
    };
    m.feed(&low_disk, SAMPLE_INTERVAL, at(0));
    // A gap never clears an active hard hold.
    m.feed(&low_disk, SAMPLE_INTERVAL, at(100));
    assert_eq!(
        m.feed(&low_disk, SAMPLE_INTERVAL, at(200)).level,
        Level::Critical
    );
    for t in (230..=380).step_by(30) {
        m.feed(&low_disk, SAMPLE_INTERVAL, at(t));
    }
    let snap = m.snapshot();
    assert_eq!(snap.level, Level::Critical);
    assert_eq!(snap.disk_level, Level::Critical);
    assert!(
        snap.busy_message().starts_with(&format!(
            "{}: disk 10 GiB free",
            Snapshot::host_busy_label()
        )),
        "{}",
        snap.busy_message()
    );
}

#[test]
fn a_backward_clock_jump_restarts_pressure_evidence() {
    let m = Monitor::new(enabled_settings(), at(1000));
    m.feed(&loaded(3.5), SAMPLE_INTERVAL, at(1000));
    m.feed(&loaded(3.5), SAMPLE_INTERVAL * 2, at(1150));
    m.feed(&loaded(3.5), SAMPLE_INTERVAL, at(1100));
    assert_eq!(
        m.feed(&loaded(3.5), SAMPLE_INTERVAL, at(1180)).level,
        Level::Critical
    );
}

#[test]
fn a_sampling_gap_discards_stale_stall_evidence() {
    let m = Monitor::new(enabled_settings(), at(0));
    let stall = Sample {
        event_loop_delay_ms: Some(6_000),
        ..Sample::default()
    };
    m.feed(&stall, SAMPLE_INTERVAL, at(0));
    assert_eq!(m.feed(&stall, SAMPLE_INTERVAL, at(100)).level, Level::Ok);
}

#[test]
fn cpu_utilization_takes_32_bit_wrapping_differences() {
    // Counters that did not move give no reading.
    assert_eq!(utilization((10, 100), (10, 100), false), None);
    assert_eq!(utilization((10, 100), (10, 100), true), None);
    // 30 idle of 120 ticks: 75% busy.
    assert_eq!(utilization((10, 100), (40, 220), false), Some(0.75));
    // macOS: idle and total both wrapped past 2^32 between the readings.
    let (idle0, total0) = (u64::from(u32::MAX - 9), u64::from(u32::MAX - 99));
    assert_eq!(utilization((idle0, total0), (20, 20), true), Some(0.75));
    // Without wrapping arithmetic the same readings are refused (counter reset).
    assert_eq!(utilization((idle0, total0), (20, 20), false), None);
    // Idle cannot outgrow the total.
    assert_eq!(utilization((0, 0), (50, 40), false), None);
}

#[test]
fn the_system_sampler_reads_this_machine() {
    let dir = tempfile::tempdir().unwrap();
    let sampler = SystemSampler::new(dir.path().to_path_buf(), None);
    let sample = sampler.sample();
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        assert!(sample.load_per_core.is_some());
        assert!(
            sample
                .cpu_utilization
                .is_some_and(|c| (0.0..=1.0).contains(&c))
        );
        assert!(
            sample
                .memory_free_ratio
                .is_some_and(|m| (0.0..=1.0).contains(&m))
        );
        assert!(sample.disk_available_bytes.is_some_and(|d| d > 0));
        assert!(sample.disk_total_bytes >= sample.disk_available_bytes);
    }
    if cfg!(target_os = "macos") {
        assert!(sample.kernel_memory_pressure.is_some());
        assert_eq!(sample.swap_bytes_per_sec, None, "no earlier reading yet");
        assert!(
            sampler
                .sample()
                .swap_bytes_per_sec
                .is_some_and(|r| r >= 0.0)
        );
    } else {
        assert_eq!(sample.kernel_memory_pressure, None);
    }
}

// Recorded Macs: goat2-fleet's memory fixtures (a 32 GB Mac mini, 2026-12-05), each two
// readings 30 s apart.
const MAC_IDLE_BIG_CACHE: &str =
    include_str!("../../goat2-fleet/src/memory/fixtures/macos-idle-big-cache.txt");
const MAC_ACTIVE_CACHE: &str =
    include_str!("../../goat2-fleet/src/memory/fixtures/macos-active-cache.txt");
const MAC_WARN: &str = include_str!("../../goat2-fleet/src/memory/fixtures/macos-warn.txt");
const MAC_HEAVY_SWAP: &str =
    include_str!("../../goat2-fleet/src/memory/fixtures/macos-heavy-swap.txt");

/// The second of a recording's two readings as the Mac's sampler sees it, swap traffic taken
/// from the first.
fn mac_sample(recording: &str) -> Sample {
    let recs = goat2_fleet::memory::mac_recording(recording);
    let (a, b) = (&recs[0], &recs[1]);
    let available = b.vm.available_bytes(b.total_bytes);
    let reading = goat2_fleet::Reading {
        load_per_core: Some(0.2),
        memory_available_bytes: Some(available),
        memory_total_bytes: Some(b.total_bytes),
        kernel_memory_pressure: b.kernel,
        mac_vm: Some(b.vm),
        ..goat2_fleet::Reading::default()
    };
    let swap =
        goat2_fleet::memory::swap_rate(&a.vm, &b.vm, Duration::from_secs(b.at_secs - a.at_secs));
    Sample::from_reading(&reading, swap)
}

/// The host's level once a reading has held for the sustain time (three minutes).
fn held(sample: &Sample) -> Snapshot {
    let m = Monitor::new(enabled_settings(), at(0));
    for t in (0..=180).step_by(30) {
        m.feed(sample, SAMPLE_INTERVAL, at(t));
    }
    m.snapshot()
}

fn messages(snap: &Snapshot) -> Vec<&str> {
    snap.reasons.iter().map(|r| r.message.as_str()).collect()
}

#[test]
fn a_mac_that_is_only_caching_stays_ok() {
    for recording in [MAC_IDLE_BIG_CACHE, MAC_ACTIVE_CACHE] {
        let snap = held(&mac_sample(recording));
        assert_eq!(snap.level, Level::Ok, "{:?}", messages(&snap));
    }
    // A Mac whose free + inactive pages are down to 3% while the kernel says normal (its
    // memory full of app memory and active file cache, nothing compressed yet): GOAT 1's
    // reading made this critical, and admission held new runs.
    let full_but_fine = Sample {
        memory_free_ratio: Some(0.03),
        kernel_memory_pressure: Some(KernelPressure::Normal),
        swap_bytes_per_sec: Some(0.0),
        ..Sample::default()
    };
    assert_eq!(held(&full_but_fine).level, Level::Ok);
}

#[test]
fn the_kernel_warn_level_is_elevated() {
    let sample = mac_sample(MAC_WARN);
    // Activity Monitor would show 3.2 GB of 32 available; GOAT 1 read 20% free.
    assert_eq!(sample.memory_available_bytes, Some(3_441_655_808));
    let snap = held(&sample);
    assert_eq!(snap.level, Level::Elevated);
    assert_eq!(messages(&snap), ["macOS memory pressure warn"]);
}

#[test]
fn heavy_swap_is_critical() {
    let snap = held(&mac_sample(MAC_HEAVY_SWAP));
    assert_eq!(snap.level, Level::Critical);
    assert_eq!(
        messages(&snap),
        [
            "macOS memory pressure critical; runs resume after triggering resources are observed healthy for 90 seconds",
            "swapping 223.6 MiB/s (threshold 128 MiB/s); runs resume after triggering resources are observed healthy for 90 seconds"
        ]
    );
    assert_eq!(
        snap.busy_message(),
        format!(
            "{}: macOS memory pressure critical; runs resume after triggering resources are observed healthy for 90 seconds; swapping 223.6 MiB/s (threshold 128 MiB/s); runs resume after triggering resources are observed healthy for 90 seconds",
            Snapshot::host_busy_label()
        )
    );
    assert_eq!(
        snap.busy_message_for_os("macos"),
        "This Mac is busy: macOS memory pressure critical; runs resume after triggering resources are observed healthy for 90 seconds; swapping 223.6 MiB/s (threshold 128 MiB/s); runs resume after triggering resources are observed healthy for 90 seconds"
    );
}

#[test]
fn swap_traffic_raises_the_level_by_itself_and_zero_turns_it_off() {
    let s = enabled_settings();
    let swapping = |mib: f64| Sample {
        kernel_memory_pressure: Some(KernelPressure::Normal),
        swap_bytes_per_sec: Some(mib * MIB),
        ..Sample::default()
    };
    assert_eq!(classify(&swapping(15.0), &s, 1.0).0, Level::Ok);
    let (level, reasons) = classify(&swapping(16.0), &s, 1.0);
    assert_eq!(level, Level::Elevated);
    assert_eq!(reasons[0].message, "swapping 16 MiB/s (threshold 16 MiB/s)");
    assert_eq!(classify(&swapping(128.0), &s, 1.0).0, Level::Critical);
    let off = Settings {
        elevated_swap_mib_per_sec: 0.0,
        critical_swap_mib_per_sec: 0.0,
        ..enabled_settings()
    };
    assert_eq!(classify(&swapping(500.0), &off, 1.0).0, Level::Ok);
    assert_eq!(classify(&swapping(0.0), &off, 1.0).0, Level::Ok);
}

#[test]
fn a_mac_whose_kernel_level_cannot_be_read_is_still_judged_by_swap_not_free_memory() {
    let s = enabled_settings();
    // The VM counters were read, the sysctl was not (review r1 P2).
    let mut reading = goat2_fleet::Reading {
        memory_available_bytes: Some(1 << 30),
        memory_total_bytes: Some(32 << 30),
        mac_vm: Some(goat2_fleet::memory::MacVm::default()),
        ..goat2_fleet::Reading::default()
    };
    let quiet = Sample::from_reading(&reading, Some(0.0));
    assert!(quiet.macos);
    assert_eq!(
        classify(&quiet, &s, 1.0).0,
        Level::Ok,
        "3% available is no signal on a Mac"
    );
    let thrashing = Sample::from_reading(&reading, Some(200.0 * MIB));
    assert_eq!(classify(&thrashing, &s, 1.0).0, Level::Critical);
    // Without the counters the reading is not known to be a Mac: v1's thresholds apply.
    reading.mac_vm = None;
    assert_eq!(
        classify(&Sample::from_reading(&reading, None), &s, 1.0).0,
        Level::Critical
    );
}

#[test]
fn linux_keeps_mem_available_and_adds_psi() {
    let s = enabled_settings();
    let linux = |psi: Psi| Sample {
        memory_free_ratio: Some(0.4),
        memory_psi: Some(psi),
        ..Sample::default()
    };
    assert_eq!(classify(&linux(Psi::default()), &s, 1.0).0, Level::Ok);
    let (level, reasons) = classify(
        &linux(Psi {
            some_avg60: 12.0,
            ..Psi::default()
        }),
        &s,
        1.0,
    );
    assert_eq!(level, Level::Elevated);
    assert_eq!(
        reasons[0].message,
        "memory stalls work 12% of the last minute (threshold 10%)"
    );
    let (level, reasons) = classify(
        &linux(Psi {
            some_avg60: 40.0,
            full_avg10: 25.0,
            ..Psi::default()
        }),
        &s,
        1.0,
    );
    assert_eq!(level, Level::Critical);
    assert_eq!(
        reasons[0].message,
        "memory stalls all work 25% of the last 10 s (threshold 20%)"
    );
    // Without a kernel level, MemAvailable keeps v1's thresholds.
    let low = Sample {
        memory_free_ratio: Some(0.04),
        memory_psi: Some(Psi::default()),
        ..Sample::default()
    };
    assert_eq!(classify(&low, &s, 1.0).0, Level::Critical);
}

// Recorded Windows PC and Linux VM: goat2-fleet's memory fixtures.
const WIN_IDLE: &str = include_str!("../../goat2-fleet/src/memory/fixtures/windows-idle.txt");
const WIN_COMMIT: &str = include_str!("../../goat2-fleet/src/memory/fixtures/windows-commit.txt");
const WIN_LOW_AVAILABLE: &str =
    include_str!("../../goat2-fleet/src/memory/fixtures/windows-low-available.txt");

/// The first reading of a Windows recording as the host's sampler sees it.
fn win_sample(recording: &str) -> Sample {
    let w = goat2_fleet::memory::win_recording(recording)[0].mem;
    Sample::from_reading(
        &goat2_fleet::Reading {
            memory_available_bytes: Some(w.available),
            memory_total_bytes: Some(w.total),
            low_memory: w.low_memory,
            commit_ratio: w.commit_ratio(),
            ..goat2_fleet::Reading::default()
        },
        None,
    )
}

#[test]
fn windows_is_judged_by_available_memory_the_commit_charge_and_its_low_memory_event() {
    assert_eq!(held(&win_sample(WIN_IDLE)).level, Level::Ok);
    // 16 GiB committed but never touched: RAM is fine, the commit limit is not.
    let snap = held(&win_sample(WIN_COMMIT));
    assert_eq!(snap.level, Level::Elevated);
    assert_eq!(
        messages(&snap),
        ["memory commit 92% of its limit (threshold 90%)"]
    );
    // 16 GiB written: Task Manager's Available down to 8%.
    let snap = held(&win_sample(WIN_LOW_AVAILABLE));
    assert_eq!(snap.level, Level::Elevated);
    assert_eq!(messages(&snap), ["memory 8% free (threshold 10%)"]);
    // Windows' own low-memory event is critical by itself.
    let low = Sample {
        low_memory: Some(true),
        ..win_sample(WIN_IDLE)
    };
    let snap = held(&low);
    assert_eq!(snap.level, Level::Critical);
    assert_eq!(
        messages(&snap),
        [
            "Windows reports low memory; runs resume after triggering resources are observed healthy for 90 seconds"
        ]
    );
    let s = enabled_settings();
    let commit = |r: f64| Sample {
        commit_ratio: Some(r),
        ..Sample::default()
    };
    assert_eq!(classify(&commit(0.97), &s, 1.0).0, Level::Critical);
    let off = Settings {
        elevated_commit_percent: 0.0,
        critical_commit_percent: 0.0,
        ..enabled_settings()
    };
    assert_eq!(classify(&commit(0.99), &off, 1.0).0, Level::Ok);
}

#[test]
fn inside_a_limited_cgroup_the_capped_memory_is_shown_and_the_machine_and_cgroup_psi_judge() {
    // pen-cc-03 (fixtures/linux-cgroup-limited.txt): the cgroup estimate leaves 4.7 GB of its
    // 15.7 GB limit (7.4 GB of active file cache counts as used), MemAvailable says 12.4 GB.
    let reading = goat2_fleet::Reading {
        memory_available_bytes: Some(4_680_470_528),
        memory_total_bytes: Some(15_706_882_048),
        machine_memory: Some((12_443_532 * 1024, 16_387_328 * 1024)),
        memory_psi: Some(Psi::default()),
        ..goat2_fleet::Reading::default()
    };
    let sample = Sample::from_reading(&reading, None);
    assert_eq!(sample.memory_available_bytes, Some(4_680_470_528));
    assert!((sample.memory_free_ratio.unwrap() - 0.7593).abs() < 0.0001);
    // A cache-full cgroup: the estimate would say 3% free; the machine and PSI say fine.
    let cache_full = Sample::from_reading(
        &goat2_fleet::Reading {
            memory_available_bytes: Some(500 << 20),
            ..reading.clone()
        },
        None,
    );
    assert_eq!(held(&cache_full).level, Level::Ok);
    // The cgroup stalling on its own limit is what raises the level.
    let stalled = Sample {
        memory_psi: Some(Psi {
            full_avg10: 30.0,
            ..Psi::default()
        }),
        ..cache_full
    };
    assert_eq!(held(&stalled).level, Level::Critical);
}

#[test]
fn busy_message_is_os_aware() {
    let empty = Snapshot::quiet(at(0));
    assert_eq!(empty.busy_message_for_os("macos"), "This Mac is busy");
    assert_eq!(empty.busy_message_for_os("linux"), "This machine is busy");
    assert_eq!(empty.busy_message_for_os("windows"), "This machine is busy");
    assert_eq!(empty.busy_message(), Snapshot::host_busy_label());

    let mut snap = Snapshot::quiet(at(0));
    snap.reasons.push(Reason {
        signal: Signal::Load,
        level: Level::Critical,
        message: "load 4 per core (threshold 3)".to_owned(),
    });
    assert_eq!(
        snap.busy_message_for_os("macos"),
        "This Mac is busy: load 4 per core (threshold 3)"
    );
    assert_eq!(
        snap.busy_message_for_os("linux"),
        "This machine is busy: load 4 per core (threshold 3)"
    );
    assert_eq!(
        snap.busy_message_for_os("windows"),
        "This machine is busy: load 4 per core (threshold 3)"
    );
    if cfg!(target_os = "macos") {
        assert_eq!(
            snap.busy_message(),
            "This Mac is busy: load 4 per core (threshold 3)"
        );
    } else {
        assert_eq!(
            snap.busy_message(),
            "This machine is busy: load 4 per core (threshold 3)"
        );
    }
}
