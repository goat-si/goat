//! A fence for tests of the crates that start programs, with a launcher that puts up nothing.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use goat2_engine_api::vault_fence::{
    AccountChange, FenceDecision, FenceFailure, FenceRequest, FenceScope, FenceStartError,
    FolderList, HostFence, InstallHold, PrivateFolder, ProgramRefusal, SignInCheck, ThreadFence,
    UnfencedStart, fence_for_this_thread,
};

/// Set for whatever the launcher starts.
pub const BEHIND: &str = "TEST_BEHIND_THE_FENCE";

/// Writes down its arguments and process id, makes the session that the real one makes, takes the policy and starts the
/// program. `$before` runs before the answer.
#[cfg(unix)]
const LAUNCHER: &str = r#"#!/bin/sh
here='HERE'
if [ "$3" = --new-session ] && [ -z "$IN_SESSION" ]; then
  export IN_SESSION=1
  exec /usr/bin/perl -MPOSIX=setsid -e 'setsid() > 0 or die; exec @ARGV' "$0" "$@"
fi
unset IN_SESSION
echo "$$ $*" >> "$here/starts"
read -r length
dd bs=1 count="$length" of=/dev/null 2>/dev/null
BEFORE
while [ "$1" != -- ]; do shift; done
shift
printf 'exec\n'
export TEST_BEHIND_THE_FENCE=1
exec "$@"
"#;

/// Write a launcher that puts up nothing. It writes down its starts beside itself.
#[cfg(unix)]
pub fn write_launcher(launcher: &Path, before: &str) {
    use std::os::unix::fs::PermissionsExt;
    let folder = launcher.parent().unwrap_or(Path::new("/"));
    let text = LAUNCHER
        .replace("HERE", &folder.to_string_lossy())
        .replace("BEFORE", before);
    // Under the spawn lock: a child started at the same moment would hold the file open for writing, and Linux then
    // refuses to run it.
    goat2_engine_api::spawn_guard::create_locked(|| {
        let written = std::fs::write(launcher, text).and_then(|()| {
            std::fs::set_permissions(launcher, std::fs::Permissions::from_mode(0o755))
        });
        if let Err(error) = written {
            panic!("the launcher: {error}");
        }
    });
}

/// Answers every question as it was told to and remembers what it was asked.
pub struct FakeFence {
    folder: tempfile::TempDir,
    /// A code, when nothing may start.
    refuses: Option<&'static str>,
    /// How many more questions meet an install by GOAT.
    installing: Mutex<usize>,
    /// Agents can change what lies in it.
    writable: Option<PathBuf>,
    asked: Mutex<Vec<String>>,
}

#[cfg(unix)]
impl FakeFence {
    /// Everything starts behind it.
    pub fn working() -> Self {
        Self::with_launcher(":")
    }

    /// GOAT installs something, and is done after `questions` questions.
    pub fn installing(questions: usize) -> Self {
        Self {
            installing: Mutex::new(questions),
            ..Self::working()
        }
    }

    /// The host itself says no.
    pub fn refusing(code: &'static str) -> Self {
        Self {
            refuses: Some(code),
            ..Self::working()
        }
    }

    /// The launcher runs these lines of shell before it answers. `$here` is [Self::folder].
    pub fn with_launcher(before: &str) -> Self {
        let folder =
            tempfile::tempdir().unwrap_or_else(|error| panic!("a scratch folder: {error}"));
        write_launcher(&folder.path().join("launcher"), before);
        Self {
            folder,
            refuses: None,
            installing: Mutex::default(),
            writable: None,
            asked: Mutex::default(),
        }
    }

    /// The launcher says that it could not put the fence up.
    pub fn launcher_refuses() -> Self {
        Self::with_launcher("printf 'fence:kernel_too_old\\n'; exit 1")
    }
}

impl FakeFence {
    pub fn with_writable(mut self, folder: impl Into<PathBuf>) -> Self {
        self.writable = Some(folder.into());
        self
    }

    /// Let this thread see it until the guard is dropped.
    pub fn on_this_thread(self) -> (Arc<Self>, ThreadFence) {
        let fence = Arc::new(self);
        let guard = fence_for_this_thread(Some(fence.clone()));
        (fence, guard)
    }

    pub fn folder(&self) -> &Path {
        self.folder.path()
    }

    /// The scopes it was asked about.
    pub fn asked(&self) -> Vec<String> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The process id and the arguments of every launcher that ran.
    pub fn starts(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.folder().join("starts")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }
}

impl HostFence for FakeFence {
    fn decide(&self, scope: FenceScope<'_>) -> FenceDecision {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("{scope:?}"));
        let mut installing = self
            .installing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *installing > 0 {
            *installing -= 1;
            return FenceDecision::Refuse(FenceFailure::InstallRuns.into());
        }
        match self.refuses {
            Some(code) => FenceDecision::Refuse(FenceStartError::refused(code, "said the test")),
            None => FenceDecision::Fenced(FenceRequest::new(
                self.folder().join("launcher"),
                *b"{\"policy\":1}",
            )),
        }
    }

    fn holds_back(&self) -> bool {
        true
    }

    fn folders(&self) -> FolderList {
        FolderList::default()
    }

    fn denied_ports(&self) -> Vec<u16> {
        Vec::new()
    }

    fn agent_writable(&self, program: &Path) -> bool {
        (self.writable.as_deref()).is_some_and(|folder| program.starts_with(folder))
    }

    fn unfenced_start(
        &self,
        _program: &Path,
        _arguments: &[PathBuf],
    ) -> Result<Option<UnfencedStart>, ProgramRefusal> {
        Ok(None)
    }

    fn sign_in_check(
        &self,
        _program: &Path,
        _arguments: &[PathBuf],
    ) -> Result<Option<SignInCheck>, ProgramRefusal> {
        Ok(None)
    }

    /// In the folder of this fence, so that a test can look for it.
    fn private_folder(&self) -> std::io::Result<Option<PrivateFolder>> {
        let folder = tempfile::Builder::new()
            .prefix("private-")
            .tempdir_in(self.folder())?;
        Ok(Some(PrivateFolder::new(folder.keep())))
    }

    fn claim_account(
        &self,
        _homes: &[PathBuf],
        _settings: &[PathBuf],
    ) -> Result<(), ProgramRefusal> {
        Ok(())
    }

    fn account_refusal(&self, _account: &str) -> Option<ProgramRefusal> {
        None
    }

    fn accounts_changed(&self, _change: &AccountChange) -> Vec<ProgramRefusal> {
        Vec::new()
    }

    /// No test installs anything through this fence.
    fn hold_for_install(&self) -> Option<InstallHold> {
        None
    }

    fn program_updated(&self, _name: &str, _written: &Path) -> Result<(), ProgramRefusal> {
        Ok(())
    }

    fn program_installed(&self, _name: &str, _written: &Path) -> Result<(), ProgramRefusal> {
        Ok(())
    }

    fn is_fenced(&self, _thread: &str) -> bool {
        false
    }
}
