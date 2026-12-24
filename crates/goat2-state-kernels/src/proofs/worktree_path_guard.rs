//! Every byte string up to a fixed length. The checks below walk the bytes one by one and share no code with the kernel.
use super::*;

const LEN: usize = 6;

fn any_bytes<const N: usize>(buffer: &[u8; N]) -> &[u8] {
    let len: usize = kani::any();
    kani::assume(len <= N);
    buffer.get(..len).unwrap_or_default()
}

#[kani::proof]
#[kani::unwind(8)]
fn an_accepted_path_never_leaves_its_root() {
    let buffer: [u8; LEN] = kani::any();
    let path = any_bytes(&buffer);
    let Ok(names) = check_relative_bytes(path) else {
        return;
    };
    assert!(names >= 1 && names <= path.len());
    assert!(path[0] != b'/' && path[0] != b'~');
    // At any part start: not a drive, not `..`, not `.git`.
    let i: usize = kani::any();
    kani::assume(i < path.len() && (i == 0 || path[i - 1] == b'/'));
    let at = |k: usize| path.get(i + k).copied().unwrap_or(b'/');
    assert!(!(at(0) == b'.' && at(1) == b'.' && at(2) == b'/'));
    assert!(!(at(0).is_ascii_alphabetic() && at(1) == b':'));
    // Not only dots and spaces up to a slash, a colon or the end, but for a single dot.
    let mut k = 0;
    while matches!(at(k), b'.' | b' ') {
        k += 1;
    }
    assert!(at(k) != b':' && (at(k) != b'/' || k == 0 || (k == 1 && at(0) == b'.')));
    // Neither `.git` nor `git~1` before a slash, a colon, the end, or dots and spaces up to one of them.
    let git = at(0) == b'.' && at(1) | 32 == b'g' && at(2) | 32 == b'i' && at(3) | 32 == b't';
    let short = at(0) | 32 == b'g'
        && at(1) | 32 == b'i'
        && at(2) | 32 == b't'
        && at(3) == b'~'
        && at(4) == b'1';
    if git || short {
        let mut k = if git { 4 } else { 5 };
        while matches!(at(k), b'.' | b' ') {
            k += 1;
        }
        assert!(at(k) != b'/' && at(k) != b':');
    }
    let j: usize = kani::any();
    kani::assume(j < path.len());
    assert!(path[j] != 0 && path[j] != b'\\');
    kani::cover!(names == 3);
    kani::cover!(git);
    kani::cover!(short);
}

#[kani::proof]
#[kani::unwind(8)]
fn a_refusal_names_a_real_reason() {
    let buffer: [u8; LEN] = kani::any();
    let path = any_bytes(&buffer);
    let out = check_relative_bytes(path);
    let has = |b: u8| path.contains(&b);
    match out {
        Err(PathRefusal::Traversal) => assert!(has(b'.')),
        Err(PathRefusal::Nul) => assert!(has(0)),
        Err(PathRefusal::Backslash) => assert!(has(b'\\')),
        Err(PathRefusal::DrivePrefix) => assert!(has(b':')),
        Err(PathRefusal::DotsOnly) => assert!(has(b'.') || has(b' ') || has(b':')),
        Err(PathRefusal::GitDirectory) => assert!(path.len() >= 4),
        Err(PathRefusal::HomeRelative) => assert!(path[0] == b'~'),
        Err(PathRefusal::Absolute) => assert!(path[0] == b'/'),
        Err(PathRefusal::Empty) | Ok(_) => {}
        Err(_) => panic!("a relative path got an answer for absolute ones"),
    }
    kani::cover!(out == Err(PathRefusal::GitDirectory));
    kani::cover!(out == Err(PathRefusal::Traversal));
    kani::cover!(out == Err(PathRefusal::Empty) && path.len() == 3);
}

/// One step of the scanner on any path up to 6 bytes: a real name, nothing skipped but `/` and `.`, and progress.
#[kani::proof]
#[kani::unwind(8)]
fn the_scanner_finds_the_next_whole_name() {
    let buffer: [u8; LEN] = kani::any();
    let path = any_bytes(&buffer);
    let mut names = Names(path);
    let found = names.next();
    let i: usize = kani::any();
    kani::assume(i < path.len());
    let left = names.0.len();
    match found {
        Some(name) => {
            assert!(!name.is_empty() && name != b".");
            let ended = left < path.len()
                && path.len() - left > name.len()
                && path[path.len() - left - 1] == b'/';
            // The name ends at the slash before the rest, or at the end of the path.
            let end = path.len() - left - usize::from(ended);
            assert!(ended || left == 0);
            let start = end - name.len();
            assert!(start == 0 || path[start - 1] == b'/');
            if i >= start && i < end {
                assert!(path[i] == name[i - start] && path[i] != b'/');
            }
            assert!(i >= start || matches!(path[i], b'/' | b'.'));
        }
        None => assert!(left == 0 && matches!(path[i], b'/' | b'.')),
    }
    kani::cover!(found.is_some_and(|n| n.len() == 2) && left == 1);
    kani::cover!(found.is_none() && path.len() == LEN);
}

/// Any root of up to 3 names and candidate of up to 6. A number stands for a name, 0 for `..`.
#[kani::proof]
#[kani::unwind(8)]
fn a_managed_location_is_the_root_and_two_names() {
    let (a, b): ([u8; 3], [u8; 6]) = (kani::any(), kani::any());
    let (root, candidate) = (any_bytes(&a), any_bytes(&b));
    let out = two_names_below(root.iter().copied(), candidate.iter().copied(), 0);
    let i: usize = kani::any();
    if let Ok((repository, name)) = out {
        assert!(!root.is_empty() && candidate.len() == root.len() + 2);
        assert!(i >= root.len() || candidate[i] == root[i]);
        assert!(i >= candidate.len() || candidate[i] != 0);
        assert!(candidate[root.len()] == repository && candidate[root.len() + 1] == name);
    } else {
        let below = candidate.len() == root.len() + 2 && candidate.starts_with(root);
        assert!(root.is_empty() || !below || candidate.contains(&0));
    }
    kani::cover!(out.is_ok() && root.len() == 3);
    kani::cover!(out == Err(PathRefusal::OutsideRoot));
    kani::cover!(out == Err(PathRefusal::WrongDepth) && candidate.len() == 6);
}
