//! Helper version comparison and the managed helper's version floor (downgrade refusal).

use super::*;

pub const HELPER_VERSION_FLOOR_FILE: &str = "version-floor.json";
pub const ALLOW_HELPER_DOWNGRADE_ENV: &str = "GOAT2_CUA_ALLOW_HELPER_DOWNGRADE";

pub(super) fn version_parts(v: &str) -> Option<([u64; 3], Vec<&str>)> {
    let (core, pre) = v.split_once('-').map_or((v, None), |(a, b)| (a, Some(b)));
    let mut nums = core.split('.');
    let parse = |n: &str| -> Option<u64> {
        if n.is_empty()
            || !n.bytes().all(|b| b.is_ascii_digit())
            || (n.len() > 1 && n.starts_with('0'))
        {
            None
        } else {
            n.parse().ok()
        }
    };
    let core = [
        parse(nums.next()?)?,
        parse(nums.next()?)?,
        parse(nums.next()?)?,
    ];
    if nums.next().is_some() {
        return None;
    }
    let pre = match pre {
        None => Vec::new(),
        Some(p) => {
            let ids: Vec<_> = p.split('.').collect();
            if ids.iter().any(|id| {
                id.is_empty()
                    || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || (id.bytes().all(|b| b.is_ascii_digit())
                        && id.len() > 1
                        && id.starts_with('0'))
            }) {
                return None;
            }
            ids
        }
    };
    Some((core, pre))
}
pub fn compare_helper_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let (ac, ap) = version_parts(a)?;
    let (bc, bp) = version_parts(b)?;
    let core = ac.cmp(&bc);
    if core != Ordering::Equal {
        return Some(core);
    }
    if ap.is_empty() || bp.is_empty() {
        return Some(ap.is_empty().cmp(&bp.is_empty()));
    }
    for (x, y) in ap.iter().zip(&bp) {
        let xn = x.bytes().all(|b| b.is_ascii_digit());
        let yn = y.bytes().all(|b| b.is_ascii_digit());
        let order = match (xn, yn) {
            (true, true) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => x.cmp(y),
        };
        if order != Ordering::Equal {
            return Some(order);
        }
    }
    Some(ap.len().cmp(&bp.len()))
}
pub fn read_version_floor(root: &Path) -> Option<String> {
    use std::io::Read;
    let path = root.join(HELPER_VERSION_FLOOR_FILE);
    if !std::fs::symlink_metadata(&path).ok()?.file_type().is_file() {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path).ok()?;
    let mut data = String::new();
    file.by_ref().take(4096).read_to_string(&mut data).ok()?;
    let value: serde_json::Value = serde_json::from_str(&data).ok()?;
    let version = value.get("minVersion")?.as_str()?;
    version_parts(version)?;
    Some(version.to_owned())
}
pub fn write_version_floor(root: &Path, version: &str) -> Result<(), String> {
    use std::io::Write;
    if version_parts(version).is_none() {
        return Err("invalid helper version".into());
    }
    if !is_real_directory(root) {
        return Err("helper root is not a real directory".into());
    }
    // Serialize readers/writers that advance the floor, so concurrent installers cannot lower it.
    let mut lock_options = std::fs::OpenOptions::new();
    lock_options.write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = lock_options
        .open(root.join(".version-floor.lock"))
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    let destination = root.join(HELPER_VERSION_FLOOR_FILE);
    if let Ok(meta) = std::fs::symlink_metadata(&destination) {
        if !meta.file_type().is_file() {
            return Err("version floor is not a regular file".into());
        }
        let existing = read_version_floor(root).ok_or("invalid existing version floor")?;
        if compare_helper_versions(version, &existing) != Some(std::cmp::Ordering::Greater) {
            return Ok(());
        }
    }
    let temp = root.join(format!(
        ".version-floor-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let result = (|| -> Result<(), String> {
        let mut f = options.open(&temp).map_err(|e| e.to_string())?;
        write!(f, "{}", json!({"minVersion": version})).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        std::fs::rename(&temp, &destination).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    drop(lock);
    result
}
