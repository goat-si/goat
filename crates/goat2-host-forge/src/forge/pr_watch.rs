//! The pure half of the host's persistent pull request watches (goat2-host-core core/pr_watch.rs):
//! the persisted model, the cursor and the change detection that turns a pull request read into
//! wake lines. Polling and wake wording are ported from GOAT 1's PullRequestWatchReactor.ts and
//! pullRequestWatch.ts at aff016ec4486. Moved here in host-core extraction Wave F; the host keeps
//! the file, the locks, the reads and the thread wakes.

pub mod changes;
pub mod cursor;
pub mod delivery;
pub mod model;
pub mod plan;
pub mod update;
