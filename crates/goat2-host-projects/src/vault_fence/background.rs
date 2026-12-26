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
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use goat2_sandbox::{FencedProcess, Unanswered, fenced_processes};

    use super::super::reach::Disk;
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
            // One that ends while it is asked about may have left a child, so then look for that too. Those that still run
            // keep their answer.
            let mut answered = BTreeSet::new();
            for _ in 0..TRIES {
                let Ok(mut all) = all() else {
                    return true;
                };
                // Parents first.
                all.sort_by_key(|process| process.identity().1);
                let disk = Disk::default();
                let mut are_all_there = true;
                for process in &all {
                    // A child has the fence of its parent, so one answer is enough for both.
                    let is_known = |other: &FencedProcess| answered.contains(&other.identity());
                    if is_known(process)
                        || (all.iter()).any(|other| process.is_child_of(other) && is_known(other))
                    {
                        answered.insert(process.identity());
                        continue;
                    }
                    if paths.iter().any(|path| could(process, path, &disk)) {
                        return true;
                    }
                    if process.is_there() {
                        answered.insert(process.identity());
                    } else {
                        are_all_there = false;
                    }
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
        let replaced = |step: &PathBuf| disk.can_be_replaced(step) && process.may_replace(step);
        let Ok(found) = disk.look_up(path) else {
            let above = path.ancestors().find(|above| !disk.is_free(above));
            // Something is there that leads nowhere or cannot be looked up, at the name itself or above it.
            let Some(above) = above.and_then(|above| disk.look_up(above).ok()) else {
                return true;
            };
            return above.steps.iter().any(replaced) || process.may_make(path);
        };
        found.steps.iter().any(replaced)
            || (disk.is_changeable(&found.real)
                && (process.may_write(&found.real) || disk.has_second_name(&found.real)))
    }
}
