//! GOAT's own copies of repositories, which managed worktrees belong to.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_engine_api::vault_fence::{FenceDecision, FenceScope, HostFence};
use goat2_host_kit::data_folders::{DataFolderGuard, FolderRefusal, GuardedFolders};
use goat2_sandbox::VaultFencePolicy;

use super::super::VaultFence;
use super::super::fence::Able;
use super::{Host, link};

const REPOSITORY: &str = "repos/github.com/owner/tool--0123456789ab.git";
const OTHER: &str = "repos/github.com/owner/other--0123456789ab.git";
const WORKTREE: &str = "worktrees/p/tool-1";

fn host() -> Host {
    let host = Host::new();
    for name in [REPOSITORY, OTHER, WORKTREE, "worktrees/p/tool-2"] {
        std::fs::create_dir_all(host.data.join(name)).unwrap();
    }
    std::fs::create_dir_all(host.home.join(".goat2-dev").join(OTHER)).unwrap();
    host
}

fn scope<'a>(folder: &'a Path, private_folders: &'a [&'a Path]) -> FenceScope<'a> {
    FenceScope::Work {
        folder,
        private_folders,
    }
}

fn policy(fence: &Arc<VaultFence>, scope: FenceScope<'_>) -> VaultFencePolicy {
    let Able::Ready { records, .. } = fence.able() else {
        panic!("the fence is ready");
    };
    fence.policy_for(&records, scope, &[], &[]).unwrap()
}

#[test]
fn a_git_start_in_a_managed_repository_may_write_to_that_one_only() {
    let host = host();
    let fence = host.fence();
    let own = host.data.join(REPOSITORY);
    let worktree = host.data.join(WORKTREE);
    // For a worktree of it, for the repository itself, and when the caller names only the folder.
    let named: &[&Path] = &[&own];
    for (folder, repository) in [(&worktree, named), (&own, named), (&own, &[])] {
        let plan = policy(&fence, scope(folder, repository)).plan().unwrap();
        assert!(!plan.protects(&own) && !plan.protects(&own.join("worktrees/tool-1/index")));
        assert!(!plan.protects(&worktree.join("file")));
        let dev = host.home.join(".goat2-dev");
        for hidden in [
            host.data.join(OTHER),
            host.data.join("repos/github.com/owner/new.git"),
            host.data.join("repos/github.com"),
            host.data.join("repos"),
            dev.join(OTHER),
        ] {
            assert!(plan.protects(&hidden), "{folder:?} {hidden:?}");
        }
    }
    // Other starts keep what they had.
    let work = host.home.join("work");
    std::fs::create_dir(&work).unwrap();
    let checkpoints = host.data.join("checkpoints/a.git");
    std::fs::create_dir_all(&checkpoints).unwrap();
    let private: &[&Path] = &[&checkpoints];
    for repository in [&[], private] {
        let plan = policy(&fence, scope(&work, repository)).plan().unwrap();
        assert!(!plan.protects(&own) && !plan.protects(&host.data.join(OTHER)));
    }
}

#[test]
fn a_folder_that_is_no_repository_of_goat_is_not_opened() {
    let host = host();
    let elsewhere = host.home.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    link(
        &host.data.join("repos/github.com/owner/linked.git"),
        &elsewhere,
    );
    link(
        &host.data.join("repos/linked.com"),
        &host.data.join("repos/github.com"),
    );
    let fence = host.fence();
    let worktree = host.data.join(WORKTREE);
    for name in [
        "repos",
        "repos/github.com",
        "repos/github.com/owner",
        "repos/github.com/owner/linked.git",
        "repos/linked.com/owner/tool--0123456789ab.git",
        "repos/github.com/owner/../../../secrets/a/b",
        "repos/github.com/owner/missing.git",
    ] {
        let decision = fence.decide(scope(&worktree, &[&host.data.join(name)]));
        let FenceDecision::Refuse(error) = decision else {
            panic!("{name}: {decision:?}");
        };
        assert_eq!(error.failure.code(), "unsupported", "{name}");
    }
}

/// The two crates name the work folders on their own, and the guard opens none that the fence does not list.
#[test]
fn the_guard_opens_what_the_fence_lists() {
    let host = host();
    let folders = host.fence().folders();
    let guard = DataFolderGuard::new(GuardedFolders::from(folders.clone())).unwrap();
    for (listed, depth) in [
        (&folders.worktrees, 2),
        (&folders.projects, 1),
        (&folders.repositories, 3),
    ] {
        // One in each of the three data folders.
        assert_eq!(listed.len(), 3);
        for folder in listed {
            let names = ["a", "b", "c"];
            for levels in 0..=depth {
                let path = folder.join(names[..levels].iter().collect::<PathBuf>());
                std::fs::create_dir_all(&path).unwrap();
                match guard.check_root(&path) {
                    Ok(_) => assert_eq!(levels, depth, "{path:?}"),
                    Err(FolderRefusal::InDataFolder) => assert!(levels < depth, "{path:?}"),
                    Err(other) => panic!("{path:?}: {other:?}"),
                }
            }
        }
    }
}
