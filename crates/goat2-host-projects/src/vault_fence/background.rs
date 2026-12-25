//! Programs that agents left running behind the fence. No list of GOAT has them after their session or their start has ended.

use std::path::PathBuf;

/// Where a list of what runs ([super::running::Running]) looks for more than it knows.
pub(super) trait Background: Send + Sync {
    /// Whether any program runs behind a fence. True as well when that cannot be found out.
    fn is_running(&self) -> bool;
    /// Whether one of them could change what is at one of `paths`, or make something there. True as well when that cannot
    /// be found out.
    fn lets_change(&self, paths: &[PathBuf]) -> bool;
}

/// Nothing is looked for: in tests, and on systems where GOAT cannot find such a program.
pub(super) struct Nowhere;

impl Background for Nowhere {
    fn is_running(&self) -> bool {
        false
    }

    fn lets_change(&self, _paths: &[PathBuf]) -> bool {
        false
    }
}

/// The processes of this user. On Linux nothing tells GOAT yet which of them are behind its fence.
#[cfg(not(target_os = "macos"))]
pub(super) type OnThisMachine = Nowhere;

#[cfg(target_os = "macos")]
pub(super) use macos::OnThisMachine;

#[cfg(target_os = "macos")]
mod macos {
    use std::path::{Path, PathBuf};

    use goat2_sandbox::{FencedProcess, Unanswered, fenced_processes};

    use super::super::reach::Disk;
    use super::Background;

    /// The processes of this user that run behind the fence of a GOAT, of this host or another one.
    #[derive(Default)]
    pub(in super::super) struct OnThisMachine;

    fn all() -> Result<Vec<FencedProcess>, Unanswered> {
        fenced_processes().inspect_err(|error| tracing::warn!(%error, "GOAT takes it that some do"))
    }

    impl Background for OnThisMachine {
        fn is_running(&self) -> bool {
            all().map_or(true, |all| !all.is_empty())
        }

        fn lets_change(&self, paths: &[PathBuf]) -> bool {
            let Ok(all) = all() else {
                return true;
            };
            let disk = Disk::default();
            (all.iter()).any(|process| paths.iter().any(|path| could(process, path, &disk)))
        }
    }

    /// Whether macOS lets nobody take this name away, as with `~/Library` and the temporary folder. Only the system can set
    /// such a mark. The kernel denies it to every process then, which would look as if nothing were there.
    fn is_held_by_system(path: &Path) -> bool {
        use std::os::macos::fs::MetadataExt;
        /// SF_IMMUTABLE, SF_RESTRICTED and SF_NOUNLINK from <sys/stat.h>.
        const HELD: u32 = 0x0002_0000 | 0x0008_0000 | 0x0010_0000;
        path.symlink_metadata()
            .is_ok_and(|meta| meta.st_flags() & HELD != 0)
    }

    /// The question of [super::super::reach::Fixed::lets_change], answered by the fence that the process really has.
    fn could(process: &FencedProcess, path: &Path, disk: &Disk) -> bool {
        let Ok(found) = disk.look_up(path) else {
            // The kernel says nothing about a name at which nothing is. The list knows what this host started, and nobody
            // knows the others.
            return !process.is_from_here();
        };
        let replaced = |step: &PathBuf| {
            disk.can_be_replaced(step) && !is_held_by_system(step) && process.may_replace(step)
        };
        found.steps.iter().any(replaced)
            || (disk.is_changeable(&found.real)
                && (process.may_write(&found.real) || disk.has_second_name(&found.real)))
    }

    #[test]
    fn folders_that_macos_holds_in_place_are_known() {
        let made = tempfile::tempdir().unwrap();
        assert!(!is_held_by_system(made.path()));
        assert!(!is_held_by_system(&made.path().join("missing")));
        assert!(is_held_by_system(Path::new("/usr")));
    }
}
