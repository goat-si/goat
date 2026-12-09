use super::*;

/// #4763: the old point() made the folder, then set the reparse point; a crash between the two left
/// an empty plain folder at the link that read, point and remove refused forever. It holds nothing,
/// so it counts as absent and is removed; a folder with anything in it is still refused untouched.
#[test]
fn an_empty_folder_left_at_the_link_counts_as_absent() {
    let tmp = tempfile::tempdir().unwrap();
    let link = tmp.path().join("goat2-host-1234abcd");
    std::fs::create_dir(&link).unwrap();
    assert_eq!(read(&link).unwrap(), None);
    remove(&link).unwrap();
    assert!(!link.exists());

    std::fs::create_dir(&link).unwrap();
    std::fs::write(link.join("keep"), b"x").unwrap();
    assert!(read(&link).is_err());
    assert!(remove(&link).is_err());
    assert!(link.join("keep").is_file());
}

/// A failed point() leaves no temporary sibling behind (on Unix setting a junction always fails).
#[cfg(not(windows))]
#[test]
fn a_failed_point_leaves_no_temporary_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let link = tmp.path().join("goat2-host");
    assert!(point(&link, &tmp.path().join("versions").join("v1")).is_err());
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[test]
fn a_mount_point_buffer_carries_both_names_and_reads_back() {
    let target = r"C:\Users\한글 u\AppData\Local\goat2-host\versions\goat2-v0.1.0";
    let buffer = mount_point_buffer(target).unwrap();
    let u16_at = |at: usize| usize::from(u16::from_le_bytes([buffer[at], buffer[at + 1]]));
    assert_eq!(&buffer[..4], &0xA000_0003u32.to_le_bytes());
    assert_eq!(u16_at(4), buffer.len() - 8, "ReparseDataLength");
    let substitute = format!(r"\??\{target}").encode_utf16().count() * 2;
    assert_eq!((u16_at(8), u16_at(10)), (0, substitute));
    // fuck-powershell junction-empty-print-name: the print name must not be empty.
    assert_eq!(u16_at(12), substitute + 2);
    assert_eq!(u16_at(14), target.encode_utf16().count() * 2);
    let print: Vec<u16> = buffer[16 + u16_at(12)..16 + u16_at(12) + u16_at(14)]
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    assert_eq!(String::from_utf16(&print).unwrap(), target);
    assert_eq!(parse_mount_point(&buffer).unwrap(), PathBuf::from(target));
}

#[test]
fn only_a_mount_point_with_an_nt_path_parses() {
    let good = mount_point_buffer(r"C:\a").unwrap();
    let mut symlink = good.clone();
    symlink[..4].copy_from_slice(&0xA000_000Cu32.to_le_bytes());
    assert!(parse_mount_point(&symlink).is_err());
    assert!(parse_mount_point(&good[..12]).is_err());
    assert!(parse_mount_point(&[]).is_err());
    // A substitute name without the \??\ prefix (a volume GUID path, say) is not ours.
    let mut plain = mount_point_buffer(r"C:\a").unwrap();
    plain[16..24].copy_from_slice(&[b'X', 0, b'X', 0, b'X', 0, b'X', 0]);
    assert!(parse_mount_point(&plain).is_err());
    assert!(mount_point_buffer(&"a".repeat(9000)).is_err());
}

#[test]
fn managed_parts_names_the_prefix_and_version_folder() {
    let prefix = super::super::tests::abs("/u/goat2-host");
    let version = prefix.join("versions").join("goat2-v1");
    assert_eq!(
        managed_parts(&version.join(HOST_EXE)),
        Some((prefix.clone(), version.clone()))
    );
    for other in [
        version.join("goat2.exe"),
        prefix.join("bin").join("v").join(HOST_EXE),
        prefix.join(CURRENT_DIR).join("goat2-host").join(HOST_EXE),
        prefix.join(HOST_EXE),
    ] {
        assert_eq!(managed_parts(&other), None, "{}", other.display());
    }
    let stable = Stable::new(&prefix, &super::super::tests::abs("/u/data"));
    assert_eq!(
        stable.link,
        prefix
            .join(CURRENT_DIR)
            .join(super::super::unit_base(&super::super::tests::abs(
                "/u/data"
            )))
    );
    assert_eq!(stable.exe, stable.link.join(HOST_EXE));
}

/// On Windows: a junction is created with both names, so Win32 lookups through it find the
/// version's files; it is repointed in place while a file of the old version stays open (a process
/// that outlived the host); anything else at the link is refused; removing it keeps the target.
#[cfg(windows)]
#[test]
fn a_junction_points_repoints_in_place_and_is_removed_alone() {
    use std::io::Write as _;
    let root = tempfile::tempdir().unwrap();
    let root_path =
        super::super::task::plain_windows_path(&std::fs::canonicalize(root.path()).unwrap());
    let (one, two) = (
        root_path.join("versions").join("1"),
        root_path.join("versions").join("2"),
    );
    for (dir, body) in [(&one, "one"), (&two, "two")] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::File::create(dir.join(HOST_EXE))
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
    }
    std::fs::create_dir_all(root_path.join(CURRENT_DIR)).unwrap();
    let link = root_path.join(CURRENT_DIR).join("goat2-host");
    assert_eq!(read(&link).unwrap(), None);
    point(&link, &one).unwrap();
    assert_eq!(read(&link).unwrap(), Some(one.clone()));
    assert_eq!(std::fs::read_to_string(link.join(HOST_EXE)).unwrap(), "one");
    let listed: Vec<_> = std::fs::read_dir(&link)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(listed, [std::ffi::OsString::from(HOST_EXE)]);

    let held = std::fs::File::open(link.join(HOST_EXE)).unwrap();
    point(&link, &two).unwrap();
    assert_eq!(read(&link).unwrap(), Some(two.clone()));
    assert_eq!(std::fs::read_to_string(link.join(HOST_EXE)).unwrap(), "two");
    assert_eq!(
        super::super::task::plain_windows_path(
            &std::fs::canonicalize(link.join(HOST_EXE)).unwrap()
        ),
        two.join(HOST_EXE)
    );
    drop(held);

    // An empty plain folder is an older build's leftover: it reads as nothing and point replaces it
    // with the junction (#4763).
    let leftover = root_path.join(CURRENT_DIR).join("leftover");
    std::fs::create_dir(&leftover).unwrap();
    assert_eq!(read(&leftover).unwrap(), None);
    point(&leftover, &one).unwrap();
    assert_eq!(read(&leftover).unwrap(), Some(one.clone()));
    remove(&leftover).unwrap();
    assert_eq!(read(&leftover).unwrap(), None);

    // A plain folder with anything in it is refused.
    let folder = root_path.join(CURRENT_DIR).join("real");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("keep"), "").unwrap();
    assert!(read(&folder).is_err());
    assert!(point(&folder, &one).is_err());
    assert!(remove(&folder).is_err());
    assert!(folder.is_dir());

    remove(&link).unwrap();
    assert_eq!(read(&link).unwrap(), None);
    assert_eq!(std::fs::read_to_string(two.join(HOST_EXE)).unwrap(), "two");
    assert!(point(&link, Path::new("relative")).is_err());
    assert_eq!(read(&link).unwrap(), None);
}
