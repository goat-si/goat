//! This machine, read as v1's HostResources does (apps/server/src/resourceTelemetry/HostResources.ts
//! and apps/server/src/fleet/pressure/pressureModel.ts @916b5ccc1b2): one-minute load, whole-host
//! CPU busy over 200 ms (two counter reads 200 ms apart), available and total memory, and free
//! space on a folder's volume. Moved from goat2-host/src/pressure.rs (lane R-E), which now reads
//! through here.
//!
//! Memory differs from v1 (lane goat2_fleet_macos_memory_pressure, [crate::memory]): on macOS
//! available memory is what Activity Monitor leaves out of Memory Used (v1 read free + inactive +
//! speculative pages), and the kernel's pressure level and the VM counters come along so pressure
//! can be judged by them; on Linux MemAvailable as before, plus PSI.

use std::path::Path;
use std::time::Duration;

use crate::memory::{KernelPressure, MacVm, Psi};

/// One reading of this machine. None: the platform did not report it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    /// One-minute load average per logical core (v1 pressureModel.ts:94-97).
    pub load_per_core: Option<f64>,
    /// Whole-host CPU busy, 0 to 1.
    pub cpu_utilization: Option<f64>,
    pub memory_available_bytes: Option<u64>,
    pub memory_total_bytes: Option<u64>,
    pub disk_available_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
    /// macOS: the kernel's memory pressure level.
    pub kernel_memory_pressure: Option<KernelPressure>,
    /// macOS: the VM counters behind the available memory (swap rates come from two of them).
    pub mac_vm: Option<MacVm>,
    /// Linux: memory pressure stall information.
    pub memory_psi: Option<Psi>,
}

impl Reading {
    /// Available memory as a share of the total, 0 to 1.
    pub fn memory_free_ratio(&self) -> Option<f64> {
        match (self.memory_available_bytes, self.memory_total_bytes) {
            (Some(available), Some(total)) if total > 0 => {
                Some(available.min(total) as f64 / total as f64)
            }
            _ => None,
        }
    }
}

/// Read this machine. Blocking: the CPU reading waits 200 ms between its two counter reads
/// (skipped when the platform has no counters). `disk_path` picks the volume.
pub fn read(disk_path: &Path) -> Reading {
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);
    let cpu_utilization = sys::cpu_ticks().and_then(|before| {
        std::thread::sleep(Duration::from_millis(200));
        utilization(before, sys::cpu_ticks()?, TICKS_WRAP_32)
    });
    let (disk_available_bytes, disk_total_bytes) = match sys::disk(disk_path) {
        Some((free, total)) => (Some(free), Some(total)),
        None => (None, None),
    };
    let memory = sys::memory();
    Reading {
        load_per_core: sys::load_one()
            .filter(|_| cpus > 0)
            .map(|l| l / cpus as f64),
        cpu_utilization,
        memory_available_bytes: memory.as_ref().map(|m| m.available),
        memory_total_bytes: memory.as_ref().map(|m| m.total),
        disk_available_bytes,
        disk_total_bytes,
        kernel_memory_pressure: sys::kernel_memory_pressure(),
        mac_vm: memory.as_ref().and_then(|m| m.mac_vm),
        memory_psi: sys::memory_psi(),
    }
}

/// The memory part of one reading.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MemoryReading {
    pub available: u64,
    pub total: u64,
    pub mac_vm: Option<MacVm>,
}

/// macOS keeps each CPU tick counter as a 32-bit value, which wraps after weeks of uptime (days
/// on machines with 100+ cores).
const TICKS_WRAP_32: bool = cfg!(target_os = "macos");

/// This machine's hostname (v1 HostProcess.Hostname = Node os.hostname()); a display name only.
pub fn hostname() -> Option<String> {
    sys::hostname()
}

/// CPU busy between two (idle, total) tick readings, or None when the counters did not move.
/// `wrap32`: the counters are 32-bit and the difference is taken modulo 2^32.
pub fn utilization(prev: (u64, u64), now: (u64, u64), wrap32: bool) -> Option<f64> {
    let delta = |a: u64, b: u64| {
        if wrap32 {
            Some(u64::from((b as u32).wrapping_sub(a as u32)))
        } else {
            b.checked_sub(a)
        }
    };
    let idle = delta(prev.0, now.0)?;
    let total = delta(prev.1, now.1)?;
    if total == 0 || idle > total {
        return None;
    }
    Some((1.0 - idle as f64 / total as f64).clamp(0.0, 1.0))
}

// libc marks the mach host calls deprecated in favour of the mach2 crate; they are the same
// symbols, and docs/structure/40_deps.md keeps these reads on libc alone.
#[allow(deprecated)]
#[cfg(unix)]
mod sys {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use super::MemoryReading;
    use crate::memory::{KernelPressure, Psi};

    /// gethostname(2), as Node's os.hostname() reads it.
    pub fn hostname() -> Option<String> {
        let mut buf = [0u8; 256];
        // SAFETY: gethostname writes at most len bytes into buf.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
            return None;
        }
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        let name = String::from_utf8_lossy(&buf[..end]).trim().to_owned();
        (!name.is_empty()).then_some(name)
    }

    pub fn load_one() -> Option<f64> {
        let mut loads = [0f64; 3];
        // SAFETY: getloadavg writes at most nelem doubles into the buffer.
        let n = unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) };
        (n >= 1).then_some(loads[0])
    }

    /// (free bytes for an unprivileged user, volume size).
    pub fn disk(path: &Path) -> Option<(u64, u64)> {
        let c = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: statvfs is plain data; zeroed is a valid value.
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: c is a valid NUL-terminated path and st a valid out pointer.
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            return None;
        }
        let unit = st.f_frsize as u64;
        Some((st.f_bavail as u64 * unit, st.f_blocks as u64 * unit))
    }

    #[cfg(target_os = "macos")]
    pub fn cpu_ticks() -> Option<(u64, u64)> {
        // Per-CPU counters from host_processor_info, summed, as v1 reads them through Node's
        // os.cpus(). host_statistics(HOST_CPU_LOAD_INFO) is rate limited machine-wide: within
        // about a second, later calls from any process get cached counters back, so two reads
        // 200 ms apart were often identical and the reading came back empty.
        let mut cpus: libc::natural_t = 0;
        let mut info: libc::processor_info_array_t = std::ptr::null_mut();
        let mut count: libc::mach_msg_type_number_t = 0;
        // SAFETY: plain out pointers; on success the kernel allocates info (count integers).
        let kr = unsafe {
            libc::host_processor_info(
                host_port(),
                libc::PROCESSOR_CPU_LOAD_INFO,
                &mut cpus,
                &mut info,
                &mut count,
            )
        };
        if kr != libc::KERN_SUCCESS || info.is_null() {
            return None;
        }
        let states = libc::CPU_STATE_MAX as usize;
        let len = (cpus as usize) * states;
        let mut idle = 0u32;
        let mut total = 0u32;
        if len <= count as usize {
            // SAFETY: the kernel returned count integers at info; len <= count.
            let ticks = unsafe { std::slice::from_raw_parts(info as *const u32, len) };
            // Each counter is 32-bit and wraps; the sums are kept modulo 2^32 too, and the
            // sampler takes differences modulo 2^32 (TICKS_WRAP_32).
            for cpu in ticks.chunks_exact(states) {
                idle = idle.wrapping_add(cpu[libc::CPU_STATE_IDLE as usize]);
                total = cpu.iter().fold(total, |sum, v| sum.wrapping_add(*v));
            }
        }
        // SAFETY: info was allocated by the kernel in this task with count integers.
        unsafe {
            libc::vm_deallocate(
                libc::mach_task_self(),
                info as libc::vm_address_t,
                (count as usize * std::mem::size_of::<libc::integer_t>()) as libc::vm_size_t,
            );
        }
        (len <= count as usize && cpus > 0).then(|| (u64::from(idle), u64::from(total)))
    }

    #[cfg(target_os = "macos")]
    pub fn memory() -> Option<MemoryReading> {
        let mut total: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        // SAFETY: hw.memsize is a u64 and len holds its size.
        let rc = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                &mut total as *mut u64 as *mut libc::c_void,
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return None;
        }
        // SAFETY: vm_statistics64 is plain data; zeroed is a valid value.
        let mut vm: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: vm is a vm_statistics64 and count its size in integer_t units.
        let kr = unsafe {
            libc::host_statistics64(
                host_port(),
                libc::HOST_VM_INFO64,
                &mut vm as *mut _ as libc::host_info64_t,
                &mut count,
            )
        };
        if kr != libc::KERN_SUCCESS {
            return None;
        }
        // SAFETY: sysconf has no preconditions.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if page <= 0 {
            return None;
        }
        // The fields as vm_stat prints them (system_cmds vm_stat.c:127-153): its "Pages free"
        // leaves out the speculative pages Mach's free_count includes.
        let mac_vm = crate::memory::MacVm {
            page_size: page as u64,
            free: (vm.free_count as u64).saturating_sub(vm.speculative_count as u64),
            active: vm.active_count as u64,
            inactive: vm.inactive_count as u64,
            speculative: vm.speculative_count as u64,
            wired: vm.wire_count as u64,
            purgeable: vm.purgeable_count as u64,
            file_backed: vm.external_page_count as u64,
            anonymous: vm.internal_page_count as u64,
            compressor: vm.compressor_page_count as u64,
            swapins: vm.swapins,
            swapouts: vm.swapouts,
        };
        Some(MemoryReading {
            available: mac_vm.available_bytes(total),
            total,
            mac_vm: Some(mac_vm),
        })
    }

    /// kern.memorystatus_vm_pressure_level (an int: 1 normal, 2 warn, 4 critical).
    #[cfg(target_os = "macos")]
    pub fn kernel_memory_pressure() -> Option<KernelPressure> {
        let mut level: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>();
        // SAFETY: the sysctl is an int and len holds its size.
        let rc = unsafe {
            libc::sysctlbyname(
                c"kern.memorystatus_vm_pressure_level".as_ptr(),
                &mut level as *mut libc::c_int as *mut libc::c_void,
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        (rc == 0).then(|| KernelPressure::from_sysctl(i64::from(level)))?
    }

    #[cfg(not(target_os = "macos"))]
    pub fn kernel_memory_pressure() -> Option<KernelPressure> {
        None
    }

    #[cfg(target_os = "linux")]
    pub fn cpu_ticks() -> Option<(u64, u64)> {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        let line = stat.lines().find(|l| l.starts_with("cpu "))?;
        let v: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|x| x.parse().ok())
            .collect();
        if v.len() < 7 {
            return None;
        }
        // user nice system idle iowait irq softirq; v1 (Node os.cpus) sums user, nice, sys,
        // idle and irq.
        Some((v[3], v[0] + v[1] + v[2] + v[3] + v[5]))
    }

    /// The host port, taken once: every mach_host_self() call adds a send right.
    #[cfg(target_os = "macos")]
    fn host_port() -> libc::mach_port_t {
        static PORT: std::sync::OnceLock<libc::mach_port_t> = std::sync::OnceLock::new();
        // SAFETY: mach_host_self has no preconditions.
        *PORT.get_or_init(|| unsafe { libc::mach_host_self() })
    }

    #[cfg(target_os = "linux")]
    pub fn memory() -> Option<MemoryReading> {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let (available, total) = crate::memory::parse_meminfo(&info)?;
        Some(MemoryReading {
            available,
            total,
            mac_vm: None,
        })
    }

    /// /proc/pressure/memory; None on kernels built without PSI or with it switched off.
    #[cfg(target_os = "linux")]
    pub fn memory_psi() -> Option<Psi> {
        Psi::parse(&std::fs::read_to_string("/proc/pressure/memory").ok()?)
    }

    #[cfg(not(target_os = "linux"))]
    pub fn memory_psi() -> Option<Psi> {
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn cpu_ticks() -> Option<(u64, u64)> {
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn memory() -> Option<MemoryReading> {
        None
    }
}

#[cfg(not(unix))]
mod sys {
    use super::MemoryReading;
    use crate::memory::{KernelPressure, Psi};
    use std::path::Path;
    /// Windows sets COMPUTERNAME for every process (Node's os.hostname() reads the same name).
    pub fn hostname() -> Option<String> {
        std::env::var("COMPUTERNAME")
            .ok()
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
    }
    pub fn load_one() -> Option<f64> {
        None
    }
    pub fn disk(_: &Path) -> Option<(u64, u64)> {
        None
    }
    pub fn cpu_ticks() -> Option<(u64, u64)> {
        None
    }
    pub fn memory() -> Option<MemoryReading> {
        None
    }
    pub fn kernel_memory_pressure() -> Option<KernelPressure> {
        None
    }
    pub fn memory_psi() -> Option<Psi> {
        None
    }
}
