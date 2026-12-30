//! Persistent PR watches turn reads into wake lines. The host handles storage, locks, reads and
//! delivery. Polling and wording follow GOAT 1 PullRequestWatchReactor.ts and pullRequestWatch.ts
//! @ aff016ec4486.

pub mod changes;
pub mod cursor;
pub mod delivery;
pub mod model;
pub mod plan;
pub mod update;
