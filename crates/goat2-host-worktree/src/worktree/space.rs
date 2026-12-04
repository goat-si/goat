//! Free disk space before a new worktree.
//!
//! Thresholds and wording from v1 `packages/contracts/src/hostPressure.ts:110-127` and
//! `apps/server/src/fleet/pressure/pressureModel.ts:165-170,243-269`: a level is reached when free space is
//! at or under both its GiB limit and its percent of the disk (`min(GiB, total × percent)`), so a
//! large disk stays quiet while hundreds of GiB remain and a small one does not warn while half
//! empty. Owner decision 2026-11-29 (PRD part5/parallel-worktrees, decisions): a new worktree is
//! refused at v1's critical level (15 GiB / 5%) and warned at v1's elevated level (50 GiB / 15%).
//! Only new worktrees are refused; continuing an existing checkout never is.

use std::path::Path;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// v1 `criticalDiskFreeGiB` / `criticalDiskFreePercent`.
pub const REFUSE_GIB: f64 = 15.0;
pub const REFUSE_PERCENT: f64 = 5.0;
/// v1 `elevatedDiskFreeGiB` / `elevatedDiskFreePercent`.
pub const WARN_GIB: f64 = 50.0;
pub const WARN_PERCENT: f64 = 15.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskSpace {
    /// Bytes an unprivileged process can still write (`f_bavail`).
    pub available: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpaceLevel {
    Ok,
    /// v1 elevated: warn once in the preparation log.
    Low(String),
    /// v1 critical: no new worktree.
    Critical(String),
}

/// The free space of the volume holding `path` (its nearest existing ancestor).
pub fn disk_space(path: &Path) -> Option<DiskSpace> {
    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(probe.as_os_str().as_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: a valid NUL-terminated path and an out-pointer to a zeroed struct.
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return None;
        }
        let frsize = s.f_frsize as u64;
        let total = (s.f_blocks as u64).saturating_mul(frsize);
        Some(DiskSpace {
            available: (s.f_bavail as u64).saturating_mul(frsize),
            total: (total > 0).then_some(total),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = probe;
        None
    }
}

fn threshold(total: Option<u64>, gib: f64, percent: f64) -> f64 {
    let absolute = gib * GIB;
    match total {
        Some(t) => absolute.min(t as f64 * percent / 100.0),
        None => absolute,
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// v1 `describe` (`pressureModel.ts:249-257`).
fn describe(space: DiskSpace, gib: f64, percent: f64) -> String {
    let free = space.available as f64;
    match space.total {
        Some(t) => format!(
            "disk {} GiB free ({}%), under {gib} GiB and {percent}%",
            round1(free / GIB),
            (free / t as f64 * 100.0).round()
        ),
        None => format!("disk {} GiB free, under {gib} GiB", round1(free / GIB)),
    }
}

pub fn level(space: DiskSpace) -> SpaceLevel {
    let free = space.available as f64;
    if free <= threshold(space.total, REFUSE_GIB, REFUSE_PERCENT) {
        SpaceLevel::Critical(describe(space, REFUSE_GIB, REFUSE_PERCENT))
    } else if free <= threshold(space.total, WARN_GIB, WARN_PERCENT) {
        SpaceLevel::Low(describe(space, WARN_GIB, WARN_PERCENT))
    } else {
        SpaceLevel::Ok
    }
}
