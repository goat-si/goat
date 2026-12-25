//! The folder of a pull request for an agent behind the Vault fence.

use std::os::unix::fs::symlink;

use goat2_host_kit::fenced_files::{FenceRule, FencedCaller, FolderList};

use super::{PrCwdError, resolve_bounded_pr_cwd_for};

#[test]
fn a_pull_request_is_not_made_from_a_hidden_folder() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let data = home.join(".goat2");
    for folder in [".goat2", ".goat2-release/repo", "ws/repo"] {
        std::fs::create_dir_all(home.join(folder)).unwrap();
    }
    symlink(".goat2-release/repo", home.join("link")).unwrap();
    let caller = FencedCaller::hiding(FolderList {
        private: vec![data.clone(), home.join(".goat2-release")],
        ..FolderList::default()
    });
    let resolve = |raw: &str, fenced: Option<&FencedCaller>| {
        resolve_bounded_pr_cwd_for(&data, Some(&home), &home, None, raw, fenced)
    };
    let hidden = home.join(".goat2-release/repo");
    for path in [".goat2-release/repo", "link"] {
        assert_eq!(resolve(path, None), Ok(hidden.clone()), "{path}");
    }
    let refused = Err(PrCwdError::Fence(FenceRule::DataFolder));
    for path in [".goat2-release/repo", ".goat2-release/none", "link"] {
        assert_eq!(resolve(path, Some(&caller)), refused, "{path}");
    }
    for path in ["ws/repo", "ws/none", "../elsewhere"] {
        assert_eq!(resolve(path, Some(&caller)), resolve(path, None), "{path}");
    }
    assert_eq!(resolve("ws/repo", None), Ok(home.join("ws/repo")));
}
