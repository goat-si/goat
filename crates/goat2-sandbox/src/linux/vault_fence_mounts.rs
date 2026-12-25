//! Other names of what the fence closes that come from mounts: one disk can be mounted at several places, and a bind
//! mount shows a folder a second time. The covers lie over one name only, so each other name gets a cover too.
//!
//! The kernel lists the mounts of this namespace in /proc/self/mountinfo. A mount belongs to the same disk when its
//! device number is the same, and its root says which folder of that disk it shows.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::vault_fence::{
    FenceMount, FencePlan, FenceRefusal, FenceUnavailable, HiddenKind, HiddenPath, step_path,
};

const MOUNT_TABLE: &str = "/proc/self/mountinfo";

/// One line of the mount table.
struct Mount {
    /// Major and minor number of the disk.
    device: Vec<u8>,
    /// The folder of the disk that is shown. Some kinds of mount have a text here that is no path.
    root: PathBuf,
    point: PathBuf,
}

impl Mount {
    /// Paths in the table are bytes, not text. None for a line that does not have the documented form.
    fn parse(line: &[u8]) -> Option<Self> {
        let fields: Vec<&[u8]> = line.split(|byte| *byte == b' ').collect();
        let [_, _, device, root, point, _, rest @ ..] = &fields[..] else {
            return None;
        };
        let end = rest.iter().position(|field| *field == b"-")?;
        let mut numbers = device.split(|byte| *byte == b':');
        let is_number = |text: &[u8]| !text.is_empty() && text.iter().all(u8::is_ascii_digit);
        let is_device = numbers.next().is_some_and(is_number)
            && numbers.next().is_some_and(is_number)
            && numbers.next().is_none();
        let point = unescaped(point)?;
        // The type and the source follow the dash.
        if !is_device || rest.len() < end + 3 || !point.has_root() {
            return None;
        }
        Some(Self {
            device: device.to_vec(),
            root: unescaped(root)?,
            point,
        })
    }
}

/// The kernel writes a space, tab, newline and backslash as a backslash and three octal digits.
fn unescaped(field: &[u8]) -> Option<PathBuf> {
    let mut out = Vec::with_capacity(field.len());
    let mut bytes = field.iter();
    while let Some(byte) = bytes.next() {
        if *byte != b'\\' {
            out.push(*byte);
            continue;
        }
        let mut value = 0u32;
        for _ in 0..3 {
            let digit = bytes.next().filter(|digit| (b'0'..=b'7').contains(digit))?;
            value = value * 8 + u32::from(digit - b'0');
        }
        out.push(u8::try_from(value).ok()?);
    }
    (!out.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(&out)))
}

/// What a path leads to, without following a link at its end.
#[derive(Clone, Copy)]
struct Entry {
    id: (u64, u64),
    kind: HiddenKind,
}

/// Add every other name of what plan hides or makes read-only. needed are resolved folders the session works in,
/// which no cover may take away. Call it in the mount namespace of the session, where no mount can be added from outside.
pub(super) fn cover_second_names(
    plan: &mut FencePlan,
    needed: &[PathBuf],
) -> Result<(), FenceRefusal> {
    let mountinfo = std::fs::read(MOUNT_TABLE)
        .map_err(|err| refused(format!("cannot read {MOUNT_TABLE}: {err}")))?;
    add_second_names(plan, &mountinfo, needed, look_up)
}

fn add_second_names(
    plan: &mut FencePlan,
    mountinfo: &[u8],
    needed: &[PathBuf],
    look_up: impl Fn(&Path) -> io::Result<Option<Entry>>,
) -> Result<(), FenceRefusal> {
    let mounts = (mountinfo.split(|byte| *byte == b'\n'))
        .filter(|line| !line.is_empty())
        .map(|line| {
            Mount::parse(line).ok_or_else(|| {
                let line = String::from_utf8_lossy(line);
                refused(format!("cannot read this line of {MOUNT_TABLE}: {line}"))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut found: BTreeMap<PathBuf, Entry> = BTreeMap::new();
    let closed = (plan.mounts.iter())
        .filter(|step| !matches!(step, FenceMount::Pin { .. }))
        .map(step_path)
        // A disk mounted somewhere in a closed folder can have another name as well.
        .chain(mounts.iter().map(|mount| &*mount.point))
        .filter(|path| plan.protects(path));
    for path in closed {
        // Later lines lie over earlier ones at the same place.
        let holder = (mounts.iter())
            .filter(|mount| path.starts_with(&mount.point))
            .max_by_key(|mount| mount.point.components().count())
            .ok_or_else(|| refused(format!("no mount holds {path:?}")))?;
        let rest = path.strip_prefix(&holder.point).unwrap_or(Path::new(""));
        let on_disk = below(&holder.root, rest);
        for mount in mounts.iter().filter(|mount| mount.device == holder.device) {
            let (name, original) = if let Ok(rest) = on_disk.strip_prefix(&mount.root) {
                (below(&mount.point, rest), path.to_path_buf())
            } else if let Ok(rest) = mount.root.strip_prefix(&on_disk) {
                (mount.point.clone(), below(path, rest))
            } else {
                continue;
            };
            let is_closed = if plan.hides(&original) {
                plan.hides(&name)
            } else {
                plan.protects(&name) || !plan.protects(&original)
            };
            if name == original || is_closed {
                continue;
            }
            let look = |path: &Path| {
                look_up(path).map_err(|err| {
                    refused(format!("cannot tell what {path:?} is, where {original:?} may be mounted again: {err}"))
                })
            };
            // Something else can lie over that place, or over the original.
            if let Some(entry) = look(&name)?
                && look(&original)?.is_some_and(|original| original.id == entry.id)
            {
                found.insert(name, entry);
            }
        }
    }

    let mut found: Vec<(PathBuf, Entry)> = found.into_iter().collect();
    found.sort_by_key(|(path, _)| path.components().count());
    for (path, entry) in found {
        if plan.hides(&path) {
            continue;
        }
        let steps = (plan.mounts.iter()).filter(|step| {
            matches!(
                step,
                FenceMount::Show { .. } | FenceMount::Link { .. } | FenceMount::Protect { .. }
            )
        });
        if let Some(needed) = (steps.map(step_path))
            .chain(needed.iter().map(PathBuf::as_path))
            .find(|needed| needed.starts_with(&path))
        {
            return Err(refused(format!(
                "{path:?} is a second name of a hidden folder and holds {needed:?}, which the session needs"
            )));
        }
        plan.hidden.push(HiddenPath {
            path: path.clone(),
            dev: entry.id.0,
            ino: entry.id.1,
        });
        plan.mounts.push(FenceMount::Hide {
            path,
            kind: entry.kind,
        });
    }
    Ok(())
}

/// Without the slash that joining an empty path adds, which would make a file look like a folder.
fn below(folder: &Path, rest: &Path) -> PathBuf {
    if rest.as_os_str().is_empty() {
        folder.to_path_buf()
    } else {
        folder.join(rest)
    }
}

fn refused(detail: String) -> FenceRefusal {
    FenceRefusal::new(FenceUnavailable::SecondMount, detail)
}

fn look_up(path: &Path) -> io::Result<Option<Entry>> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(Some(Entry {
            id: (meta.dev(), meta.ino()),
            kind: if meta.is_symlink() {
                HiddenKind::Link
            } else if meta.is_dir() {
                HiddenKind::Folder
            } else {
                HiddenKind::File
            },
        })),
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(err)
            if err.kind() == io::ErrorKind::PermissionDenied && closed_by_another_user(path) =>
        {
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

/// Whether the folder that stops the lookup belongs to someone else, for example to root around the mounts of a
/// container service. The agent cannot get past it either. It could open a folder of its own user again.
fn closed_by_another_user(path: &Path) -> bool {
    (path.ancestors().skip(1))
        .find_map(|dir| dir.symlink_metadata().ok())
        // SAFETY: infallible query.
        .is_some_and(|meta| meta.uid() != unsafe { libc::geteuid() })
}

#[cfg(test)]
#[path = "vault_fence_mounts_tests.rs"]
mod tests;
