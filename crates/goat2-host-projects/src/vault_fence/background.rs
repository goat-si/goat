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
pub(super) use self::Nowhere as OnThisMachine;

#[cfg(target_os = "macos")]
pub(super) use macos::OnThisMachine;

#[cfg(target_os = "macos")]
mod macos {
    use std::path::{Path, PathBuf};

    use goat2_sandbox::{FencedProcess, Unanswered, fenced_processes};

    use super::super::reach::{Disk, resolved};
    use super::Background;

    /// Looks at the processes before the answer is that one of them could.
    const TRIES: usize = 20;

    /// The processes of this user that run behind the fence of a GOAT, of this host or another one.
    pub(in super::super) struct OnThisMachine;

    fn all() -> Result<Vec<FencedProcess>, Unanswered> {
        fenced_processes().inspect_err(|error| tracing::warn!(%error, "GOAT takes it that some do"))
    }

    impl Background for OnThisMachine {
        fn is_running(&self) -> bool {
            all().map_or(true, |all| !all.is_empty())
        }

        fn lets_change(&self, paths: &[PathBuf]) -> bool {
            // One that ends while it is asked about may have left a child, so then look for that too.
            for _ in 0..TRIES {
                let Ok(all) = all() else {
                    return true;
                };
                let disk = Disk::default();
                let mut are_all_there = true;
                for process in &all {
                    if paths.iter().any(|path| could(process, path, &disk)) {
                        return true;
                    }
                    are_all_there &= process.is_there();
                }
                if are_all_there {
                    return false;
                }
            }
            true
        }
    }

    /// The question of [super::super::reach::Fixed::lets_change], answered by the fence that the process really has.
    fn could(process: &FencedProcess, path: &Path, disk: &Disk) -> bool {
        let Ok(found) = disk.look_up(path) else {
            return !disk.is_free(path) || process.may_make(&resolved(path));
        };
        let replaced = |step: &PathBuf| disk.can_be_replaced(step) && process.may_replace(step);
        found.steps.iter().any(replaced)
            || (disk.is_changeable(&found.real)
                && (process.may_write(&found.real) || disk.has_second_name(&found.real)))
    }
}
