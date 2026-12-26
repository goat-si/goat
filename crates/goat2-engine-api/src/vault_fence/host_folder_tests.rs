use std::collections::BTreeSet;
use std::path::PathBuf;

use super::super::test_support::FixedFence;
use super::super::{FenceDecision, fence_for_this_thread};
use super::{
    HostFolder, MAX_LEFT, MAX_LEFT_IN_POLICY, hide_from_agents, hide_left_in,
    host_folders_for_policy, open_host_folders, own_host_folders,
};

fn is_listed(path: &std::path::Path) -> bool {
    open_host_folders().iter().any(|open| open == path)
}

#[test]
fn without_a_fence_it_lies_in_the_temporary_folder_and_is_on_the_list_until_it_goes() {
    let folder = HostFolder::new("goat2-up-").unwrap();
    let path = folder.path().to_path_buf();
    assert_eq!(path.parent(), Some(&*std::env::temp_dir()));
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("goat2-up-"), "{name}");
    assert!(path.is_dir() && is_listed(&path));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }

    std::fs::write(path.join("file"), "x").unwrap();
    drop(folder);
    assert!(!path.exists() && !is_listed(&path));
}

#[test]
fn a_reserved_name_is_on_the_list_before_the_folder_is_there() {
    let root = tempfile::tempdir().unwrap();
    let folder = HostFolder::reserve_in(root.path(), "g2p-").unwrap();
    let path = folder.path().to_path_buf();
    assert!(!path.exists() && is_listed(&path));
    drop(folder);
    assert!(!is_listed(&path));
}

#[test]
fn with_a_fence_it_lies_where_agents_see_nothing() {
    let data = tempfile::tempdir().unwrap();
    let mut fence = FixedFence::new(FenceDecision::Plain);
    fence.private = Some(data.path().to_path_buf());
    let _fence = fence_for_this_thread(fence.shared());

    let made = HostFolder::new("goat2-up-").unwrap();
    let reserved = HostFolder::reserve_in(&PathBuf::from("/tmp"), "g2p-").unwrap();
    for folder in [&made, &reserved] {
        assert_eq!(folder.path().parent(), Some(data.path()));
        assert!(folder.path().is_dir() && !is_listed(folder.path()));
    }
    let path = made.path().to_path_buf();
    drop(made);
    assert!(!path.exists());
}

#[test]
fn a_known_name_is_hidden_from_later_agents_and_not_used_once_a_fence_is_there() {
    let path = std::env::temp_dir().join(format!("goat2-known-{}", std::process::id()));
    hide_from_agents(&path).unwrap();
    assert!(is_listed(&path));

    let _fence = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let error = hide_from_agents(&path).unwrap_err();
    assert!(error.to_string().contains("Vault fence"), "{error}");
}

#[test]
fn when_the_hidden_folder_cannot_be_made_there_is_none() {
    let mut fence = FixedFence::new(FenceDecision::Plain);
    fence.private = Some("/nonexistent/data".into());
    let _fence = fence_for_this_thread(fence.shared());
    HostFolder::new("goat2-up-").unwrap_err();
    HostFolder::reserve_in(&std::env::temp_dir(), "g2p-").unwrap_err();
}

/// Whatever is left of it must not be shown to an agent because GOAT gave up on it.
#[cfg(unix)]
#[test]
fn a_folder_that_could_not_be_removed_stays_hidden() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let folder = HostFolder::new_in(root.path(), "goat2-cdp-").unwrap();
    let path = folder.path().to_path_buf();
    let locked = path.join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::write(locked.join("file"), "x").unwrap();
    let mode = |mode| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode));
    mode(0o500).unwrap();
    drop(folder);
    mode(0o700).unwrap();
    assert!(path.exists() && is_listed(&path));
}

#[test]
fn what_an_earlier_host_left_is_hidden_and_not_touched() {
    let root = tempfile::tempdir().unwrap();
    let left = root.path().join("g2p-0011223344556677");
    let other = root.path().join("project");
    for folder in [&left, &other] {
        std::fs::create_dir(folder).unwrap();
    }
    let parents = BTreeSet::from([root.path().to_path_buf()]);
    assert!(hide_left_in(&parents, 1));
    assert!(is_listed(&left) && left.is_dir());
    assert!(!is_listed(&other));
    // Nobody makes it again when it goes.
    assert!(!own_host_folders().contains(&left));
}

#[test]
fn a_policy_names_few_of_the_left_folders_and_the_list_says_when_it_is_not_all() {
    let root = tempfile::tempdir().unwrap();
    let own = HostFolder::new_in(root.path(), "goat2-up-").unwrap();
    for number in 0..MAX_LEFT_IN_POLICY + 9 {
        std::fs::create_dir(root.path().join(format!("g2p-{number:016}"))).unwrap();
    }
    // A name that is always the same does not compete with them.
    let known = root.path().join("zz-known");
    hide_from_agents(&known).unwrap();
    let parents = BTreeSet::from([root.path().to_path_buf()]);
    assert!(!hide_left_in(&parents, 9));
    assert!(hide_left_in(&parents, MAX_LEFT));
    let here = |list: Vec<PathBuf>| {
        let here = list.iter().filter(|path| path.starts_with(root.path()));
        here.count()
    };
    assert_eq!(here(open_host_folders()), MAX_LEFT_IN_POLICY + 11);
    let in_policy = host_folders_for_policy();
    for ours in [own.path(), &known] {
        assert!(in_policy.iter().any(|path| path == ours), "{ours:?}");
    }
    assert!(
        !own_host_folders().contains(&known),
        "what uses it makes it"
    );
    assert!(here(in_policy) <= MAX_LEFT_IN_POLICY + 2);
}

/// An agent owns the temporary folder too, and can close it until the host starts again.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_listed_does_not_count_as_empty() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("g2p-8899aabbccddeeff")).unwrap();
    let parents = BTreeSet::from([root.path().to_path_buf(), root.path().join("missing")]);
    let mode = |mode| std::fs::set_permissions(root.path(), PermissionsExt::from_mode(mode));
    mode(0o300).unwrap();
    let knows_all = hide_left_in(&parents, MAX_LEFT);
    mode(0o700).unwrap();
    assert!(!knows_all);
    assert!(hide_left_in(&parents, MAX_LEFT));
}

#[test]
fn a_temporary_folder_counts_once() {
    let mut names = super::host_folder_names();
    let all = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), all);
}
