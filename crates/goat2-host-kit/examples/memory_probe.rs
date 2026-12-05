//! This machine's memory read the old way (GOAT 1's free + inactive + speculative pages, judged by
//! its free-memory thresholds) and the new way (Activity Monitor's available memory, the kernel's
//! pressure level and swap traffic on macOS; MemAvailable and PSI on Linux), two readings apart.
//! Lane goat2_fleet_macos_memory_pressure uses it for before and after numbers on real machines.
//!
//! cargo run -p goat2-host-kit --example memory_probe -- [seconds between readings, default 30]

use std::time::{Duration, Instant};

use goat2_host_kit::pressure::{Sample, Settings, classify};

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

fn main() {
    let secs: u64 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(30);
    let dir = std::env::temp_dir();
    let first = goat2_fleet::probe::read(&dir);
    let started = Instant::now();
    std::thread::sleep(Duration::from_secs(secs));
    let second = goat2_fleet::probe::read(&dir);
    let swap = match (first.mac_vm, second.mac_vm) {
        (Some(a), Some(b)) => goat2_fleet::memory::swap_rate(&a, &b, started.elapsed()),
        _ => None,
    };
    let settings = Settings::default();
    let total = second.memory_total_bytes.unwrap_or(0);
    let gib = |b: u64| format!("{:.1} GiB", b as f64 / GIB);

    let new = Sample::from_reading(&second, swap);
    let (new_level, new_reasons) = classify(&memory_only(&new), &settings, 1.0);
    println!("total memory      {}", gib(total));
    if let Some(vm) = second.mac_vm {
        let old_free = vm.free_inactive_bytes().min(total);
        let old = Sample {
            memory_free_ratio: Some(old_free as f64 / total.max(1) as f64),
            ..Sample::default()
        };
        let (old_level, old_reasons) = classify(&old, &settings, 1.0);
        println!(
            "before: free      {} ({:.0}%), memory level {} {:?}",
            gib(old_free),
            old_free as f64 / total.max(1) as f64 * 100.0,
            old_level.as_str(),
            old_reasons.iter().map(|r| &r.message).collect::<Vec<_>>()
        );
        println!(
            "after:  available {} ({:.0}%), used {} (app {} + wired {} + compressed {}), cached files {}",
            gib(vm.available_bytes(total)),
            vm.available_bytes(total) as f64 / total.max(1) as f64 * 100.0,
            gib(vm.used_bytes()),
            gib(vm.anonymous.saturating_sub(vm.purgeable) * vm.page_size),
            gib(vm.wired * vm.page_size),
            gib(vm.compressor * vm.page_size),
            gib(vm.cached_bytes())
        );
    } else if let Some(available) = second.memory_available_bytes {
        // Windows: Task Manager's Available; Linux: MemAvailable, capped by a limited cgroup.
        println!(
            "after:  available {} ({:.0}%)",
            gib(available),
            available as f64 / total.max(1) as f64 * 100.0
        );
        if let Some((machine_available, machine_total)) = second.machine_memory {
            println!(
                "        cgroup-capped; the machine has {} of {} (MemAvailable)",
                gib(machine_available),
                gib(machine_total)
            );
        }
        if second.commit_ratio.is_some() || second.low_memory.is_some() {
            println!(
                "after:  commit {}, low-memory event {:?}",
                second
                    .commit_ratio
                    .map_or("unknown".to_owned(), |r| format!(
                        "{:.0}% of its limit",
                        r * 100.0
                    )),
                second.low_memory
            );
        }
    }
    println!(
        "after:  kernel level {}, swap traffic {}, PSI {:?}",
        second.kernel_memory_pressure.map_or("none", |k| k.as_str()),
        swap.map_or("unknown".to_owned(), |r| format!(
            "{:.2} MiB/s over {secs} s",
            r / 1024.0 / 1024.0
        )),
        second.memory_psi
    );
    println!(
        "after:  memory level {} {:?}",
        new_level.as_str(),
        new_reasons.iter().map(|r| &r.message).collect::<Vec<_>>()
    );
}

/// The memory part of a sample alone, so load, CPU and disk do not mix into the level printed.
fn memory_only(sample: &Sample) -> Sample {
    Sample {
        memory_free_ratio: sample.memory_free_ratio,
        macos: sample.macos,
        kernel_memory_pressure: sample.kernel_memory_pressure,
        swap_bytes_per_sec: sample.swap_bytes_per_sec,
        memory_psi: sample.memory_psi,
        low_memory: sample.low_memory,
        commit_ratio: sample.commit_ratio,
        ..Sample::default()
    }
}
