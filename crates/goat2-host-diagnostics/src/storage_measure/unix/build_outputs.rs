//! Bounded, report-only discovery; adapted from GOAT 1
//! apps/server/src/storage/buildOutputs.ts at 916b5ccc1b2.
use super::*;
use std::{
    ffi::CString,
    os::{fd::IntoRawFd, unix::ffi::OsStringExt},
    path::PathBuf,
};

pub(in crate::storage_measure) fn discover(
    root: &File,
    components: &[&OsStr],
    expected: DirectoryIdentity,
    limits: ScanLimits,
    max_outputs: usize,
) -> io::Result<BuildOutputScan> {
    if components.is_empty() || components.len() > 32 {
        return Err(invalid());
    }
    let root_stat = stat(root.as_raw_fd())?;
    if root_stat.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err(invalid());
    }
    let boundary = Boundary {
        device: root_stat.st_dev,
        #[cfg(target_os = "macos")]
        mount: mount_identity(root.as_raw_fd())?,
    };
    let mut dir = open_confined(root.as_raw_fd(), c".", libc::O_RDONLY | libc::O_DIRECTORY)?;
    let mut ancestors = Vec::new();
    for component in std::iter::once(OsStr::new("worktrees")).chain(components.iter().copied()) {
        let bytes = component.as_bytes();
        if bytes.is_empty()
            || bytes == b"."
            || bytes == b".."
            || bytes.contains(&b'/')
            || Instant::now() >= limits.deadline
        {
            return Err(invalid());
        }
        let name = CString::new(bytes).map_err(|_| invalid())?;
        let before = stat_at(dir.as_raw_fd(), &name)?;
        let child = open_confined(dir.as_raw_fd(), &name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let opened = stat(child.as_raw_fd())?;
        if metadata(&before) != metadata(&opened) || !within(&opened, child.as_raw_fd(), &boundary)
        {
            return Err(invalid());
        }
        ancestors.push((dir, name, metadata(&opened)));
        dir = child;
    }
    if identity(&stat(dir.as_raw_fd())?) != expected {
        return Err(invalid());
    }
    let mut scan = BuildOutputScan {
        status: ScanStatus::Complete,
        outputs: Vec::new(),
        visited_entries: 0,
    };
    walk(
        dir,
        PathBuf::new(),
        0,
        &boundary,
        &limits,
        max_outputs,
        &mut scan,
    );
    for (parent, name, before) in ancestors.iter().rev() {
        if metadata(&stat_at(parent.as_raw_fd(), name)?) != *before {
            return Err(invalid());
        }
    }
    Ok(scan)
}

fn walk(
    dir: OwnedFd,
    path: PathBuf,
    depth: usize,
    boundary: &Boundary,
    limits: &ScanLimits,
    max_outputs: usize,
    scan: &mut BuildOutputScan,
) {
    if Instant::now() >= limits.deadline {
        scan.status = ScanStatus::Partial;
        return;
    }
    let raw = dir.into_raw_fd();
    let ptr = unsafe { libc::fdopendir(raw) };
    if ptr.is_null() {
        unsafe {
            libc::close(raw);
        }
        scan.status = ScanStatus::Partial;
        return;
    }
    let stream = Stream(ptr);
    let fd = unsafe { libc::dirfd(stream.0) };
    let mut names = Vec::new();
    loop {
        if Instant::now() >= limits.deadline {
            scan.status = ScanStatus::Partial;
            return;
        }
        errno_clear();
        let ent = unsafe { libc::readdir(stream.0) };
        if ent.is_null() {
            if io::Error::last_os_error().raw_os_error().unwrap_or(0) != 0 {
                scan.status = ScanStatus::Partial;
                return;
            }
            break;
        }
        let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) }.to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        if scan.visited_entries >= limits.max_entries {
            scan.status = ScanStatus::Partial;
            return;
        }
        scan.visited_entries += 1;
        names.push(CString::new(name).expect("directory entry cannot contain NUL"));
    }
    // A nested Git root excludes the whole subtree, regardless of entry order or type.
    if depth > 0 && names.iter().any(|n| n.to_bytes() == b".git") {
        return;
    }
    let cargo = names.iter().any(|n| n.to_bytes() == b"Cargo.toml");
    for name in names {
        if Instant::now() >= limits.deadline {
            scan.status = ScanStatus::Partial;
            return;
        }
        let bytes = name.to_bytes();
        let kind = match bytes {
            b"node_modules" => Some(BuildOutputKind::NodeModules),
            b"target" if cargo => Some(BuildOutputKind::CargoTarget),
            _ => None,
        };
        if kind.is_none()
            && (depth >= limits.max_depth.min(3)
                || bytes.starts_with(b".")
                || bytes == b"target"
                || bytes == b"node_modules")
        {
            continue;
        }
        let s = match stat_at(fd, &name) {
            Ok(s) => s,
            Err(_) => {
                scan.status = ScanStatus::Partial;
                continue;
            }
        };
        if s.st_mode & libc::S_IFMT != libc::S_IFDIR || s.st_dev != boundary.device {
            continue;
        }
        let child = match open_confined(fd, &name, libc::O_RDONLY | libc::O_DIRECTORY) {
            Ok(child) => child,
            Err(e) if matches!(e.raw_os_error(), Some(libc::EXDEV) | Some(libc::ELOOP)) => continue,
            Err(_) => {
                scan.status = ScanStatus::Partial;
                continue;
            }
        };
        let opened = match stat(child.as_raw_fd()) {
            Ok(s) => s,
            Err(_) => {
                scan.status = ScanStatus::Partial;
                continue;
            }
        };
        if metadata(&s) != metadata(&opened) {
            scan.status = ScanStatus::Partial;
            continue;
        }
        if !within(&opened, child.as_raw_fd(), boundary) {
            continue;
        }
        let child_path = path.join(OsString::from_vec(bytes.to_vec()));
        if let Some(kind) = kind {
            if scan.outputs.len() >= max_outputs {
                scan.status = ScanStatus::Partial;
                return;
            }
            scan.outputs.push(BuildOutput {
                relative_path: child_path,
                kind,
                logical_bytes: None,
            });
        } else {
            walk(
                child,
                child_path,
                depth + 1,
                boundary,
                limits,
                max_outputs,
                scan,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{MetadataExt, symlink},
        time::Duration,
    };
    fn limits(entries: usize) -> ScanLimits {
        ScanLimits {
            max_entries: entries,
            max_depth: 3,
            deadline: Instant::now() + Duration::from_secs(10),
        }
    }
    fn fixture() -> (tempfile::TempDir, File, DirectoryIdentity) {
        let temp = tempfile::tempdir().unwrap();
        let wt = temp.path().join("worktrees/project/tree");
        fs::create_dir_all(&wt).unwrap();
        let meta = fs::metadata(&wt).unwrap();
        let id = DirectoryIdentity {
            device: meta.dev(),
            inode: meta.ino(),
        };
        let root = File::open(temp.path()).unwrap();
        (temp, root, id)
    }
    fn run(
        root: &File,
        id: DirectoryIdentity,
        limits: ScanLimits,
        max: usize,
    ) -> io::Result<BuildOutputScan> {
        discover(
            root,
            &[OsStr::new("project"), OsStr::new("tree")],
            id,
            limits,
            max,
        )
    }
    #[test]
    fn discovers_only_confined_outputs_and_skips_nested_checkouts() {
        let (temp, root, id) = fixture();
        let wt = temp.path().join("worktrees/project/tree");
        for dir in [
            "node_modules/hidden/node_modules",
            "rust/target",
            "plain/target",
            "nested/node_modules",
            "a/b/c/node_modules",
            "a/b/c/d/node_modules",
            ".hidden/node_modules",
            "other",
        ] {
            fs::create_dir_all(wt.join(dir)).unwrap();
        }
        fs::write(wt.join("rust/Cargo.toml"), b"").unwrap();
        fs::write(wt.join("nested/.git"), b"gitdir: elsewhere").unwrap();
        symlink(wt.join("other"), wt.join("linked")).unwrap();
        symlink(wt.join("other"), wt.join("rust/node_modules")).unwrap();
        let mut report = run(&root, id, limits(100), 20).unwrap();
        report
            .outputs
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        assert_eq!(report.status, ScanStatus::Complete);
        assert_eq!(
            report
                .outputs
                .iter()
                .map(|o| (o.relative_path.clone(), o.kind, o.logical_bytes))
                .collect::<Vec<_>>(),
            vec![
                (
                    PathBuf::from("a/b/c/node_modules"),
                    BuildOutputKind::NodeModules,
                    None
                ),
                (
                    PathBuf::from("node_modules"),
                    BuildOutputKind::NodeModules,
                    None
                ),
                (
                    PathBuf::from("rust/target"),
                    BuildOutputKind::CargoTarget,
                    None
                ),
            ]
        );
        assert!(
            run(
                &root,
                DirectoryIdentity {
                    inode: id.inode + 1,
                    ..id
                },
                limits(100),
                20
            )
            .is_err()
        );
        assert!(discover(&root, &[OsStr::new("..")], id, limits(100), 20).is_err());
    }
    #[test]
    fn budgets_are_bounded_and_report_partial() {
        let (temp, root, id) = fixture();
        let wt = temp.path().join("worktrees/project/tree");
        for n in 0..20 {
            fs::create_dir_all(wt.join(format!("{n}/node_modules"))).unwrap();
        }
        let report = run(&root, id, limits(3), 20).unwrap();
        assert_eq!(report.status, ScanStatus::Partial);
        assert!(report.visited_entries <= 3);
        let report = run(&root, id, limits(100), 1).unwrap();
        assert_eq!(report.status, ScanStatus::Partial);
        assert_eq!(report.outputs.len(), 1);
        let mut expired = limits(100);
        expired.deadline = Instant::now();
        assert!(run(&root, id, expired, 20).is_err());
    }
}
