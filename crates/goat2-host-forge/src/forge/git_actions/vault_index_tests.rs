use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_engine_api::vault_fence::{
    AccountChange, FenceDecision, FenceScope, FolderList, HostFence, InstallHold, PrivateFolder,
    ProgramRefusal, SignInCheck, UnfencedStart, fence_for_this_thread,
};

pub(crate) struct Fence(pub(crate) PathBuf);

impl HostFence for Fence {
    fn decide(&self, _: FenceScope<'_>) -> FenceDecision {
        panic!("no process starts")
    }
    fn holds_back(&self) -> bool {
        true
    }

    fn folders(&self) -> FolderList {
        FolderList {
            private: vec![self.0.clone()],
            ..Default::default()
        }
    }
    fn denied_ports(&self) -> Vec<u16> {
        vec![]
    }
    fn agent_writable(&self, _: &Path) -> bool {
        false
    }
    fn unfenced_start(
        &self,
        _: &Path,
        _: &[PathBuf],
    ) -> Result<Option<UnfencedStart>, ProgramRefusal> {
        Ok(None)
    }
    fn sign_in_check(
        &self,
        _: &Path,
        _: &[PathBuf],
    ) -> Result<Option<SignInCheck>, ProgramRefusal> {
        Ok(None)
    }
    fn private_folder(&self) -> std::io::Result<Option<PrivateFolder>> {
        Ok(None)
    }
    fn claim_account(
        &self,
        _homes: &[PathBuf],
        _settings: &[PathBuf],
    ) -> Result<(), ProgramRefusal> {
        unreachable!()
    }

    fn account_refusal(&self, _: &str) -> Option<ProgramRefusal> {
        None
    }
    fn accounts_changed(&self, _: &AccountChange) -> Vec<ProgramRefusal> {
        vec![]
    }
    fn hold_for_install(&self) -> Option<InstallHold> {
        None
    }
    fn program_updated(&self, _: &str, _: &Path) -> Result<(), ProgramRefusal> {
        Ok(())
    }
    fn program_installed(&self, _: &str, _: &Path) -> Result<(), ProgramRefusal> {
        Ok(())
    }
    fn is_fenced(&self, _: &str) -> bool {
        true
    }
}

#[test]
fn copied_index_cannot_follow_a_link_into_a_hidden_folder() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let hidden = base.join("hidden");
    std::fs::create_dir(&hidden).unwrap();
    std::fs::write(hidden.join("index"), b"secret").unwrap();
    let index = base.join("index");
    let destination = base.join("copy");
    symlink(hidden.join("index"), &index).unwrap();
    {
        let _off = fence_for_this_thread(None);
        super::text_context::copy_index(&index, &destination).unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"secret");
        std::fs::remove_file(&destination).unwrap();
    }
    let _on = fence_for_this_thread(Some(Arc::new(Fence(hidden))));
    let error = super::text_context::copy_index(&index, &destination).unwrap_err();
    assert!(error.to_string().contains("Vault fence"), "{error}");
    assert!(!destination.exists());
}

#[test]
fn index_lock_cannot_be_created_in_a_hidden_git_directory() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let hidden = base.join("hidden");
    std::fs::create_dir(&hidden).unwrap();
    let gitdir = base.join("linked-gitdir");
    symlink(&hidden, &gitdir).unwrap();
    let lock = gitdir.join("index.lock");
    let _on = fence_for_this_thread(Some(Arc::new(Fence(hidden.clone()))));
    let error = goat2_host_kit::fenced_files::named_by_git::check_place(&lock).unwrap_err();
    assert!(error.to_string().contains("Vault fence"), "{error}");
    assert!(!hidden.join("index.lock").exists());
}

#[test]
fn index_named_by_a_gitdir_file_cannot_be_copied_from_a_hidden_folder() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let hidden = base.join("hidden");
    let work = base.join("work");
    std::fs::create_dir(&work).unwrap();
    let status = goat2_host_testkit::git()
        .args(["init", "--bare"])
        .arg(&hidden)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::write(hidden.join("index"), b"secret").unwrap();
    std::fs::write(work.join(".git"), format!("gitdir: {}\n", hidden.display())).unwrap();
    let output = goat2_host_testkit::git()
        .current_dir(&work)
        .args(["rev-parse", "--git-path", "index"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let index = work.join(String::from_utf8(output.stdout).unwrap().trim());
    let destination = base.join("copy");
    let _on = fence_for_this_thread(Some(Arc::new(Fence(hidden))));
    let error = super::text_context::copy_index(&index, &destination).unwrap_err();
    assert!(error.to_string().contains("Vault fence"), "{error}");
    assert!(!destination.exists());
}
