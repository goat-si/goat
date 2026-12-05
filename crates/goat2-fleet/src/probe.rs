//! This machine, read as v1's HostResources does (apps/server/src/resourceTelemetry/HostResources.ts
//! and apps/server/src/fleet/pressure/pressureModel.ts @916b5ccc1b2): one-minute load, whole-host
//! CPU busy over 200 ms (two counter reads 200 ms apart), available and total memory, and free
//! space on a folder's volume. Moved from goat2-host/src/pressure.rs (lane R-E), which now reads
//! through here.
//!
//! Memory differs from v1 (lane goat2_fleet_macos_memory_pressure, [crate::memory]): on macOS
//! available memory is what Activity Monitor leaves out of Memory Used (v1 read free + inactive +
//! speculative pages), and the kernel's pressure level and the VM counters come along so pressure
//! can be judged by them; on Linux MemAvailable capped by the limited cgroups this process runs in
//! (v1 read its own cgroup only), plus PSI (the machine's and every limited cgroup's); on Windows
//! Task Manager's Available (v1 read Node's os.freemem(), the same ullAvailPhys), the commit charge
//! against its limit and Windows' own low-memory event (v1 judged Windows by free memory alone).

use std::path::{Path, PathBuf};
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
    /// Windows: its low-memory event (LowMemoryResourceNotification) is signalled.
    pub low_memory: Option<bool>,
    /// Windows: the commit charge as a share of the commit limit, 0 to 1.
    pub commit_ratio: Option<f64>,
    /// Linux inside a limited cgroup: the whole machine's (MemAvailable, MemTotal), while the
    /// memory fields above are capped by the cgroup (what Docker and the kubelet show). Pressure
    /// reads the machine's figures and the cgroup's own PSI: the estimate counts active file
    /// cache as used, so it is shown, never alarmed on.
    pub machine_memory: Option<(u64, u64)>,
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
    let mut reading = read_resources();
    if let Some((free, total)) = read_disk(disk_path) {
        reading.disk_available_bytes = Some(free);
        reading.disk_total_bytes = Some(total);
    }
    reading
}

/// Read disk capacity alone, without sampling CPU or waiting.
pub fn read_disk(path: &Path) -> Option<(u64, u64)> {
    sys::disk(path)
}

/// Identity of a filesystem volume, or the exact path when identity is unavailable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiskVolumeKey {
    Device(u64),
    Mount(PathBuf),
    Path(PathBuf),
}

fn volume_key_or_path(key: Option<DiskVolumeKey>, path: &Path) -> DiskVolumeKey {
    key.unwrap_or_else(|| DiskVolumeKey::Path(path.to_path_buf()))
}

/// Read capacity and a conservative volume identity. All filesystem I/O runs on the caller.
pub fn read_disk_volume(path: &Path) -> Option<(DiskVolumeKey, u64, u64)> {
    sys::disk_volume(path)
}

/// Read CPU and memory without accessing a disk volume.
pub fn read_resources() -> Reading {
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);
    let cpu_utilization = sys::cpu_ticks().and_then(|before| {
        std::thread::sleep(Duration::from_millis(200));
        utilization(before, sys::cpu_ticks()?, TICKS_WRAP_32)
    });
    let memory = sys::memory();
    Reading {
        load_per_core: sys::load_one()
            .filter(|_| cpus > 0)
            .map(|l| l / cpus as f64),
        cpu_utilization,
        memory_available_bytes: memory.as_ref().map(|m| m.available),
        memory_total_bytes: memory.as_ref().map(|m| m.total),
        disk_available_bytes: None,
        disk_total_bytes: None,
        kernel_memory_pressure: sys::kernel_memory_pressure(),
        mac_vm: memory.as_ref().and_then(|m| m.mac_vm),
        memory_psi: memory.as_ref().and_then(|m| m.psi),
        low_memory: memory.as_ref().and_then(|m| m.low_memory),
        commit_ratio: memory.as_ref().and_then(|m| m.commit_ratio),
        machine_memory: memory.as_ref().and_then(|m| m.machine),
    }
}

/// The memory part of one reading.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MemoryReading {
    pub available: u64,
    pub total: u64,
    pub mac_vm: Option<MacVm>,
    pub psi: Option<Psi>,
    pub low_memory: Option<bool>,
    pub commit_ratio: Option<f64>,
    pub machine: Option<(u64, u64)>,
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

/// A Windows FILETIME (100 ns units, split in two 32-bit halves) as one number.
pub fn filetime(low: u32, high: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

/// (idle, total) ticks from GetSystemTimes, in the shape `utilization` takes. Windows counts idle
/// time inside the kernel time, so the total is kernel + user (v1 reads the same counters through
/// Node's os.cpus(): idle, sys = kernel - idle, user). None when the counters are inconsistent.
pub fn windows_cpu_ticks(idle: u64, kernel: u64, user: u64) -> Option<(u64, u64)> {
    if idle > kernel {
        return None;
    }
    Some((idle, kernel.checked_add(user)?))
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
    use crate::memory::KernelPressure;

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

    pub fn disk_volume(path: &Path) -> Option<(super::DiskVolumeKey, u64, u64)> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

        // Restrict open to directories and avoid blocking on special files. Both metadata and
        // capacity refer to this descriptor even if the path is replaced concurrently.
        let from_fd = || {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(path)
                .ok()?;
            let dev = file.metadata().ok()?.dev();
            let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
            // SAFETY: file holds a valid descriptor and st is a valid output buffer.
            if unsafe { libc::fstatvfs(file.as_raw_fd(), &mut st) } != 0 {
                return None;
            }
            let unit = st.f_frsize as u64;
            let key = (dev != 0).then_some(super::DiskVolumeKey::Device(dev));
            Some((
                super::volume_key_or_path(key, path),
                st.f_bavail as u64 * unit,
                st.f_blocks as u64 * unit,
            ))
        };
        from_fd().or_else(|| {
            disk(path)
                .map(|(free, total)| (super::DiskVolumeKey::Path(path.to_path_buf()), free, total))
        })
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
            ..MemoryReading::default()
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
        let machine = crate::memory::parse_meminfo(&info)?;
        // /proc/pressure/memory is missing on kernels built without PSI or with it switched off.
        let system_psi = std::fs::read_to_string("/proc/pressure/memory")
            .ok()
            .and_then(|t| crate::memory::Psi::parse(&t));
        let (levels, pressure_dirs) = crate::memory::current_cgroup_memory_sources();
        let (available, total) = crate::memory::cgroup_memory(
            &levels.iter().map(|(l, _)| *l).collect::<Vec<_>>(),
            machine.0,
            machine.1,
        );
        // PSI and event registration use the same leaf and constrained ancestors, including
        // memory.high-only levels that do not cap reported capacity.
        let psi = crate::memory::cgroup_psi(&pressure_dirs, system_psi);
        Some(MemoryReading {
            available,
            total,
            psi,
            machine: ((available, total) != machine).then_some(machine),
            ..MemoryReading::default()
        })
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

#[cfg(test)]
mod disk_volume_tests {
    use super::*;

    #[test]
    fn directories_on_same_volume_share_identity() {
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("child");
        std::fs::create_dir(&child).unwrap();
        let (a, free, total) = read_disk_volume(dir.path()).unwrap();
        let (b, _, _) = read_disk_volume(&child).unwrap();
        assert_eq!(a, b);
        assert!(free <= total && total > 0);
    }

    #[test]
    fn missing_identity_uses_exact_distinct_paths() {
        assert_ne!(
            volume_key_or_path(None, Path::new("a")),
            volume_key_or_path(None, Path::new("b"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_directory_paths_keep_valid_disk_values_with_distinct_keys() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, b"").unwrap();
        std::fs::write(&b, b"").unwrap();
        let (ka, _, total) = read_disk_volume(&a).unwrap();
        let (kb, _, _) = read_disk_volume(&b).unwrap();
        assert_eq!(ka, DiskVolumeKey::Path(a));
        assert_eq!(kb, DiskVolumeKey::Path(b));
        assert_ne!(ka, kb);
        assert!(total > 0);
    }
}

/// Windows: free space for this user (GetDiskFreeSpaceExW, as libuv's statfs reports bavail), physical
/// memory (GlobalMemoryStatusEx: ullAvailPhys, Task Manager's Available, which v1's os.freemem() returns,
/// standby included; plus the commit charge against its limit and the low-memory event, lane
/// goat2_fleet_macos_memory_pressure) and whole-host CPU ticks (GetSystemTimes). No load average: v1
/// drops Windows' os.loadavg() [0, 0, 0] (hostCapacity.ts loadAverageForPlatform).
#[cfg(windows)]
mod sys {
    use super::MemoryReading;
    use crate::memory::KernelPressure;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumePathNameW};
    use windows_sys::Win32::System::Memory::{
        CreateMemoryResourceNotification, LowMemoryResourceNotification,
        QueryMemoryResourceNotification,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetSystemTimes;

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

    /// (free bytes for this user, volume size). A volume reporting size 0 could not be read (v1
    /// diskFromStatfs treats zero blocks on Windows as missing data).
    pub fn disk(path: &Path) -> Option<(u64, u64)> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
        // SAFETY: wide is NUL-terminated and the out pointers are valid u64s.
        let ok =
            unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut total_free) };
        (ok != 0 && total > 0).then_some((free.min(total), total))
    }

    fn volume_root(path: &Path) -> Option<std::path::PathBuf> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut root = vec![0u16; 32768];
        // SAFETY: wide is terminated and root provides the declared writable capacity.
        if unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
            return None;
        }
        let end = root.iter().position(|v| *v == 0)?;
        if end == 0 {
            return None;
        }
        use std::os::windows::ffi::OsStringExt;
        let mut value = std::ffi::OsString::from_wide(&root[..end]);
        value.make_ascii_uppercase();
        Some(value.into())
    }

    pub fn disk_volume(path: &Path) -> Option<(super::DiskVolumeKey, u64, u64)> {
        let before = volume_root(path);
        let (free, total) = disk(path)?;
        let after = volume_root(path);
        let key = match (before, after) {
            (Some(a), Some(b)) if a == b => Some(super::DiskVolumeKey::Mount(a)),
            _ => None,
        };
        Some((super::volume_key_or_path(key, path), free, total))
    }

    pub fn cpu_ticks() -> Option<(u64, u64)> {
        let zero = || FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut idle, mut kernel, mut user) = (zero(), zero(), zero());
        // SAFETY: three valid FILETIME out pointers.
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let t = |f: FILETIME| super::filetime(f.dwLowDateTime, f.dwHighDateTime);
        super::windows_cpu_ticks(t(idle), t(kernel), t(user))
    }

    /// Task Manager's Available (ullAvailPhys: standby + free + zeroed), the commit charge against
    /// its limit (ullTotalPageFile is the commit limit, not the paging file), and the low-memory
    /// event.
    pub fn memory() -> Option<MemoryReading> {
        // SAFETY: MEMORYSTATUSEX is plain data; zeroed is a valid value.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: m is a MEMORYSTATUSEX with dwLength set, as the call requires.
        if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 || m.ullTotalPhys == 0 {
            return None;
        }
        let limit = m.ullTotalPageFile;
        let committed = limit.saturating_sub(m.ullAvailPageFile);
        Some(MemoryReading {
            available: m.ullAvailPhys.min(m.ullTotalPhys),
            total: m.ullTotalPhys,
            low_memory: low_memory(),
            commit_ratio: (limit > 0).then(|| committed as f64 / limit as f64),
            ..MemoryReading::default()
        })
    }

    /// Whether Windows' LowMemoryResourceNotification is signalled now. The handle is made once
    /// and kept for the life of the process.
    fn low_memory() -> Option<bool> {
        static HANDLE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        // SAFETY: no preconditions; a null handle means the call failed.
        let handle = *HANDLE.get_or_init(|| unsafe {
            CreateMemoryResourceNotification(LowMemoryResourceNotification) as usize
        });
        if handle == 0 {
            return None;
        }
        let mut state = 0;
        // SAFETY: handle is a live memory resource notification handle; state is a valid BOOL.
        let ok = unsafe { QueryMemoryResourceNotification(handle as _, &mut state) };
        (ok != 0).then_some(state != 0)
    }

    pub fn kernel_memory_pressure() -> Option<KernelPressure> {
        None
    }
}

#[cfg(not(any(unix, windows)))]
mod sys {
    use super::MemoryReading;
    use crate::memory::KernelPressure;
    use std::path::Path;
    pub fn hostname() -> Option<String> {
        None
    }
    pub fn load_one() -> Option<f64> {
        None
    }
    pub fn disk(_: &Path) -> Option<(u64, u64)> {
        None
    }
    pub fn disk_volume(_: &Path) -> Option<(super::DiskVolumeKey, u64, u64)> {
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
}
