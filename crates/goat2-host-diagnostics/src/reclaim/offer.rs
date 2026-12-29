//! What a person can have removed now, and its removal.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use super::pass::Pass;
use super::{Area, AreaReport, Context, DAY, Found, Reclaimer, areas, lock, tree, unix};

/// What a person can have removed now.
#[derive(Debug, Clone, Default)]
pub(crate) struct Offer {
    pub bytes: u64,
    pub files: u64,
    pub entries: u64,
    /// The exact entries, their identity and size; the same for as long as they are unused.
    pub token: String,
}

impl Reclaimer {
    /// What of `area` has been unused for its limit, to the day, so that the answer stays the same
    /// while a person looks at it. None when nothing is, when the host cannot say what is in
    /// use, or when `stop` ended the look early.
    pub(crate) fn offer(
        &self,
        area: Area,
        now: SystemTime,
        stop: &dyn Fn() -> bool,
    ) -> Option<Offer> {
        let ctx = self.request_context(area)?;
        let (found, complete) = self.find(area, &ctx, &mut BTreeMap::new(), stop);
        let cutoff = cutoff(now, (self.rules)(area).max_idle);
        let mut offer = Offer::default();
        let mut hash = Sha256::new();
        hash.update(b"storage-reclaim:v1\0");
        let mut entries: Vec<&Found> = found
            .iter()
            .filter(|f| {
                !matches!(f.candidate.kind, areas::CandidateKind::BrainEphemera { .. })
                    && f.last_used < cutoff
            })
            .collect();
        entries.sort_by(|a, b| a.candidate.parts.cmp(&b.candidate.parts));
        if !complete || entries.is_empty() {
            return None;
        }
        for entry in entries {
            offer.entries += 1;
            offer.bytes += entry.bytes;
            for ((path, _), tree) in entry.candidate.parts.iter().zip(&entry.trees) {
                offer.files += tree.files;
                let path = path.as_os_str().as_encoded_bytes();
                hash.update((path.len() as u64).to_le_bytes());
                hash.update(path);
                for part in [tree.id.0, tree.id.1, tree.bytes, tree.files] {
                    hash.update(part.to_le_bytes());
                }
            }
        }
        offer.token = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Some(offer)
    }

    fn request_context(&self, area: Area) -> Option<Context> {
        match (self.context.get(), area) {
            (Some(context), _) => context(),
            (None, Area::AgentTemp | Area::AgentLogs) => Some(Context::default()),
            (None, _) => None,
        }
    }

    /// Removes what [Reclaimer::offer] listed, when `token` still names exactly that.
    pub(crate) fn remove_offered(
        &self,
        area: Area,
        token: &str,
        now: SystemTime,
    ) -> Option<AreaReport> {
        if self.offer(area, now, &|| false)?.token != token {
            return None;
        }
        let ctx = self.request_context(area)?;
        let how = Pass {
            asked: true,
            ..Pass::default()
        };
        // The same day-exact limit as the offer: entries that got old enough since are left.
        let at = cutoff(now, Duration::ZERO);
        Some(self.pass(area, &ctx, how, Duration::from_secs(30 * 60), at, &|| false))
    }

    /// Removes one entry of worktree trash a person chose, whatever its age. `same` says whether the
    /// entry is still the one they saw; it is asked again once nothing can reach the entry by its name.
    pub(crate) fn remove_chosen(
        &self,
        path: &Path,
        root: &Path,
        same: impl Fn(&Path) -> bool,
    ) -> Result<(u64, u64), String> {
        const CHANGED: &str = "changed";
        let _trash = lock(&self.trash);
        if !same(path) {
            return Err(CHANGED.to_owned());
        }
        let tree = tree::inspect_chosen(path).map_err(|e| e.to_string())?;
        if let Some(keep) = tree.keep {
            return Err(format!("not deleted: {}", keep.as_str()));
        }
        let aside = tree::aside_name(root);
        std::fs::rename(path, &aside).map_err(|e| e.to_string())?;
        if !same(&aside) {
            tree::put_back(&aside, path);
            return Err(CHANGED.to_owned());
        }
        tree::delete_aside(&aside, root).map_err(|e| e.to_string())?;
        Ok((tree.bytes, tree.files))
    }
}

/// The start of `now`'s day (UTC), `idle` earlier.
fn cutoff(now: SystemTime, idle: Duration) -> SystemTime {
    let day = unix(now) / DAY.as_secs() * DAY.as_secs();
    (SystemTime::UNIX_EPOCH + Duration::from_secs(day))
        .checked_sub(idle)
        .unwrap_or(SystemTime::UNIX_EPOCH)
}
