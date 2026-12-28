//! Deliveries kept for a Hub that is offline.
//!
//! - A delivery is kept only for a registered route whose Hub asked for it, under the SHA-256 of the token its sender
//!   used. Quotas hang on that hash, so requests with unknown tokens never reach them, and no route can use another's.
//!   One account can fill a quarter of the relay's total at most.
//! - It is sealed ([seal]) and synced to disk before its sender gets a success, and each has an id that stays the same
//!   however often it is sent to the Hub ([drain]).
//! - It is deleted once the Hub settled it, once it is too old (72 hours at most), or once its token is gone. One that
//!   does not open any more, or that may have run already, is set aside until then ([aside]).
//! - Whether a new delivery is kept, and its place behind the others, is one decision for each address
//!   ([OfflineBuffer::decide]). They are written in that order.
//!
//! The files are the truth. The index in memory is rebuilt from their headers at start.

mod aside;
mod drain;
mod seal;

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_pen_proto::webhook::{Delivery, MAX_OFFLINE_TTL_SECS, OfflineOffer};
use goat2_pen_proto::wire::MAX_RELAY_MESSAGE;
use tokio::sync::{Notify, oneshot};
use zeroize::Zeroizing;

use super::durable;
use super::registry::Route;
use aside::{Aside, Held, Why, is_set_aside};
pub(super) use drain::run;
use seal::{Header, Key, invalid, read_header};

/// The part of the relay's total one account may use.
const ACCOUNT_SHARE: usize = 4;
/// Room a frame needs around the delivery it carries.
const FRAME_MARGIN: usize = 1024;
const RECORD_SUFFIX: &str = ".hook";

/// What a relay keeps for Hubs that are offline. The default keeps nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfflineConfig {
    /// The longest a route may ask for, in seconds. 0 keeps nothing.
    pub max_ttl_secs: u32,
    pub route_items: usize,
    pub route_bytes: u64,
    pub total_items: usize,
    pub total_bytes: u64,
    /// The key the deliveries are sealed with. Next to the state file unless named.
    pub key_file: Option<PathBuf>,
    /// The success a sender gets for a kept delivery: 200, or 202.
    pub accepted_status: u16,
}

impl Default for OfflineConfig {
    fn default() -> Self {
        OfflineConfig {
            max_ttl_secs: 0,
            route_items: 200,
            route_bytes: 16 << 20,
            total_items: 10_000,
            total_bytes: 512 << 20,
            key_file: None,
            accepted_status: 200,
        }
    }
}

impl OfflineConfig {
    /// Refuses limits that make no sense. Nothing is clamped.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.max_ttl_secs > MAX_OFFLINE_TTL_SECS {
            return Err("deliveries are kept for 259200 seconds (72 hours) at most");
        }
        if !matches!(self.accepted_status, 200 | 202) {
            return Err("the answer for a kept delivery is 200 or 202");
        }
        if self.route_items == 0
            || self.route_bytes == 0
            || self.total_items < self.route_items
            || self.total_bytes < self.route_bytes
        {
            return Err("a route's limits must be at least 1 and no more than the relay's");
        }
        Ok(())
    }
}

/// Why a delivery was not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotKept {
    /// The route has as much waiting as it may.
    RouteFull,
    /// The account or the relay has.
    RelayFull,
    /// It would not fit one message to the Hub.
    TooLarge,
    /// The token stopped working meanwhile.
    Gone,
    Storage,
}

#[derive(Clone, Debug)]
struct Kept {
    header: Header,
    file: PathBuf,
    bytes: u64,
}

#[derive(Default)]
struct Queue {
    account_id: String,
    /// Oldest first.
    items: VecDeque<Kept>,
    bytes: u64,
}

#[derive(Default)]
struct Index {
    /// By token hash. Never holds an empty queue.
    routes: HashMap<String, Queue>,
    items: usize,
    bytes: u64,
}

impl Index {
    fn push(&mut self, kept: Kept) {
        self.items += 1;
        self.bytes += kept.bytes;
        let queue = self
            .routes
            .entry(kept.header.token_sha256.clone())
            .or_default();
        queue.account_id.clone_from(&kept.header.account_id);
        queue.bytes += kept.bytes;
        queue.items.push_back(kept);
    }

    /// Takes the items of a route that match.
    fn take(&mut self, token: &str, mut which: impl FnMut(&Kept) -> bool) -> Vec<Kept> {
        let Some(queue) = self.routes.get_mut(token) else {
            return Vec::new();
        };
        let (taken, left): (Vec<_>, Vec<_>) = std::mem::take(&mut queue.items)
            .into_iter()
            .partition(|k| which(k));
        queue.items = left.into();
        let bytes: u64 = taken.iter().map(|k| k.bytes).sum();
        queue.bytes -= bytes;
        if queue.items.is_empty() {
            self.routes.remove(token);
        }
        self.items -= taken.len();
        self.bytes -= bytes;
        taken
    }
}

/// What a route has waiting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Waiting {
    pub(crate) items: usize,
    pub(crate) bytes: u64,
    pub(crate) oldest_received_at_ms: Option<u64>,
}

/// The next delivery for a Hub, opened.
struct Next {
    id: String,
    delivery: Delivery,
}

/// The kept deliveries of a relay.
pub(crate) struct OfflineBuffer {
    config: OfflineConfig,
    dir: PathBuf,
    /// None on a relay that keeps nothing and has nothing left from before.
    key: Option<Key>,
    /// Held briefly, never during file access.
    index: Mutex<Index>,
    /// Held across one change of the files. Its value is the number of the next record.
    files: Mutex<u64>,
    /// Files that are out of the index and could not be deleted. Tried again with every sweep.
    leftover: Mutex<Vec<PathBuf>>,
    aside: Aside,
    /// By token hash, what is on its way to the disk. Never holds an empty line. Taken before the index and before the
    /// locks of an uplink.
    lines: Mutex<HashMap<String, Line>>,
    wake: Notify,
    /// Counts the times a Hub became ready, which ends every wait between two tries.
    hubs_ready: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl OfflineBuffer {
    /// A buffer that never keeps anything.
    pub(super) fn none() -> Self {
        Self::with(OfflineConfig::default(), PathBuf::new(), None, 0)
    }

    fn with(config: OfflineConfig, dir: PathBuf, key: Option<Key>, next: u64) -> Self {
        OfflineBuffer {
            config,
            dir,
            key,
            index: Mutex::default(),
            files: Mutex::new(next),
            leftover: Mutex::default(),
            aside: Aside::default(),
            lines: Mutex::default(),
            wake: Notify::new(),
            hubs_ready: AtomicU64::new(0),
        }
    }

    /// What was kept beside the state file. known tells whether a token hash still has a route: a crash between a
    /// revocation and its deletions leaves records of one that has none, and they go here.
    ///
    /// Records that can not be opened with the key stop the relay. Starting without them would drop deliveries whose
    /// senders have a success.
    pub(super) fn open(
        state_file: &Path,
        config: &OfflineConfig,
        known: impl Fn(&str) -> bool,
    ) -> io::Result<Self> {
        config
            .validate()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let dir = durable::sibling(state_file, ".offline");
        let mut found: Vec<(u64, PathBuf)> = Vec::new();
        let mut useless = Vec::new();
        let aside = Aside::default();
        match std::fs::read_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            Ok(entries) => {
                for entry in entries {
                    let file = entry?.path();
                    if is_set_aside(&file) {
                        if !aside.found(&file, &known)? {
                            useless.push(file);
                        }
                        continue;
                    }
                    match record_number(&file) {
                        Some(number) => found.push((number, file)),
                        // A write that never finished: its sender got no success.
                        None => useless.push(file),
                    }
                }
            }
        }
        found.sort();
        let key_file = config
            .key_file
            .clone()
            .unwrap_or_else(|| durable::sibling(state_file, ".offline-key"));
        let key = if !found.is_empty() {
            Some(Key::read(&key_file).map_err(|e| {
                io::Error::new(e.kind(), format!("the key of the kept deliveries: {e}"))
            })?)
        } else if config.max_ttl_secs > 0 {
            Some(Key::read_or_create(&key_file)?)
        } else {
            None
        };
        if config.max_ttl_secs > 0 {
            create_private_dir(&dir)?;
            durable::sync_parent(&dir)?;
        }
        let key_id = key.as_ref().map(Key::id).unwrap_or_default();
        let next = found.last().map_or(0, |(number, _)| number + 1);
        let mut index = Index::default();
        for (_, file) in found {
            let Some(header) = read_header(&file)? else {
                aside.put(file, None, Why::Damaged)?;
                continue;
            };
            if header.key_id != key_id {
                return Err(invalid("kept deliveries were sealed with another key"));
            }
            if known(&header.token_sha256) {
                let bytes = std::fs::metadata(&file)?.len();
                index.push(Kept {
                    header,
                    file,
                    bytes,
                });
            } else {
                useless.push(file);
            }
        }
        let mut buffer = Self::with(config.clone(), dir, key, next);
        buffer.aside = aside;
        *lock(&buffer.index) = index;
        buffer.erase(useless);
        Ok(buffer)
    }

    pub(crate) fn offer(&self) -> OfflineOffer {
        OfflineOffer {
            max_ttl_secs: self.config.max_ttl_secs,
            route_items: u32::try_from(self.config.route_items).unwrap_or(u32::MAX),
            route_bytes: self.config.route_bytes,
        }
    }

    /// How long a delivery for this route is kept now, in seconds. 0 keeps none.
    pub(crate) fn ttl(&self, route: &Route) -> u32 {
        route.offline_ttl_secs.min(self.config.max_ttl_secs)
    }

    pub(super) fn accepted_status(&self) -> u16 {
        self.config.accepted_status
    }

    /// Decides what happens to a delivery that has arrived, while no other one for its address is decided. choose learns
    /// whether others are ahead of it, looks at the Hub, and says whether it is to be kept. If so, it has its place in
    /// the line before anyone else can look.
    pub(super) fn decide<T>(
        self: &Arc<Self>,
        token: &str,
        choose: impl FnOnce(bool) -> (T, bool),
    ) -> (T, Option<Place>) {
        let mut lines = lock(&self.lines);
        let earlier = lines.contains_key(token) || self.has_waiting(token);
        let (chosen, keep) = choose(earlier);
        let place = keep.then(|| {
            let line = lines.entry(token.to_owned()).or_default();
            let (done, last) = oneshot::channel();
            line.len += 1;
            Place {
                before: line.last.replace(last),
                buffer: Arc::clone(self),
                token: token.to_owned(),
                _done: done,
            }
        });
        (chosen, place)
    }

    /// Whether a new delivery would have others ahead of it. Only [Self::decide] can act on that.
    pub(super) fn has_earlier(&self, token: &str) -> bool {
        lock(&self.lines).contains_key(token) || self.has_waiting(token)
    }

    /// Whether anything of a token is left, waiting or set aside.
    pub(super) fn holds(&self, token: &str) -> bool {
        self.has_waiting(token) || self.aside.has(token)
    }

    pub(super) fn has_waiting(&self, token: &str) -> bool {
        lock(&self.index).routes.contains_key(token)
    }

    pub(crate) fn waiting(&self, token: &str) -> Waiting {
        lock(&self.index)
            .routes
            .get(token)
            .map_or_else(Waiting::default, |queue| Waiting {
                items: queue.items.len(),
                bytes: queue.bytes,
                oldest_received_at_ms: queue.items.front().map(|k| k.header.received_at_ms),
            })
    }

    /// The routes with something waiting.
    fn waiting_routes(&self) -> Vec<String> {
        lock(&self.index).routes.keys().cloned().collect()
    }

    /// Something may be delivered now.
    pub(super) fn wake(&self) {
        self.wake.notify_one();
    }

    /// A Hub takes deliveries now, or a route has a new one.
    pub(crate) fn hub_ready(&self) {
        self.hubs_ready.fetch_add(1, Ordering::SeqCst);
        self.wake();
    }

    /// Whether this many bytes more fit the limits.
    pub(super) fn room(&self, token: &str, account: &str, bytes: u64) -> Result<(), NotKept> {
        let [mut of_token, mut of_account, mut all] = self.aside.held(token, account);
        let index = lock(&self.index);
        let c = &self.config;
        if let Some(queue) = index.routes.get(token) {
            of_token.add(queue.items.len(), queue.bytes);
        }
        let full = |held: Held, items: usize, max_bytes: u64| {
            held.items >= items || held.bytes + bytes > max_bytes
        };
        if full(of_token, c.route_items, c.route_bytes) {
            return Err(NotKept::RouteFull);
        }
        for queue in index.routes.values().filter(|q| q.account_id == account) {
            of_account.add(queue.items.len(), queue.bytes);
        }
        all.add(index.items, index.bytes);
        // A single route may always use its own limit.
        let account_items = (c.total_items / ACCOUNT_SHARE).max(c.route_items);
        let account_bytes = (c.total_bytes / ACCOUNT_SHARE as u64).max(c.route_bytes);
        if full(all, c.total_items, c.total_bytes) || full(of_account, account_items, account_bytes)
        {
            return Err(NotKept::RelayFull);
        }
        Ok(())
    }

    /// Keeps a delivery and returns once it is on disk. live is asked under the lock a revocation deletes with, so
    /// nothing is added for a token after its deletions. Blocking.
    pub(super) fn keep(
        &self,
        token: &str,
        route: &Route,
        delivery: &Delivery,
        now_ms: u64,
        live: impl FnOnce() -> bool,
    ) -> Result<(), NotKept> {
        let ttl_ms = u64::from(self.ttl(route)) * 1000;
        let key = self.key.as_ref().filter(|_| ttl_ms > 0);
        let key = key.ok_or(NotKept::Storage)?;
        let payload = Zeroizing::new(serde_json::to_vec(delivery).map_err(|_| NotKept::Storage)?);
        if payload.len() + FRAME_MARGIN > MAX_RELAY_MESSAGE {
            return Err(NotKept::TooLarge);
        }
        let header = Header {
            id: format!("whbuf-{}", hex::encode(rand::random::<[u8; 16]>())),
            token_sha256: token.to_owned(),
            account_id: route.account_id.clone(),
            received_at_ms: delivery.received_at_ms,
            expires_at_ms: delivery.received_at_ms.saturating_add(ttl_ms),
            key_id: key.id(),
        };
        let record = key.seal(&header, &payload).map_err(|_| NotKept::Storage)?;
        let bytes = record.len() as u64;

        let mut number = lock(&self.files);
        if !live() {
            return Err(NotKept::Gone);
        }
        self.expire(token, now_ms);
        self.room(token, &route.account_id, bytes)?;
        let file = self
            .dir
            .join(format!("{number:020}-{token}-{}{RECORD_SUFFIX}", header.id));
        *number += 1;
        if let Err(e) = durable::replace(&file, &record) {
            tracing::warn!(error = %e.kind(), "a webhook delivery could not be kept");
            self.erase(vec![durable::sibling(&file, ".new"), file]);
            return Err(NotKept::Storage);
        }
        lock(&self.index).push(Kept {
            header,
            file,
            bytes,
        });
        drop(number);
        self.wake();
        Ok(())
    }

    /// The oldest delivery of a route that is still wanted. Blocking.
    fn next(&self, token: &str, now_ms: u64) -> Option<Next> {
        let _files = lock(&self.files);
        self.expire(token, now_ms);
        loop {
            let kept = lock(&self.index)
                .routes
                .get(token)
                .and_then(|queue| queue.items.front().cloned())?;
            let record = match std::fs::read(&kept.file) {
                Ok(record) => record,
                // Not a verdict on the record: it stays and is tried again.
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    tracing::warn!(error = %e.kind(), "a kept webhook delivery could not be read");
                    return None;
                }
                Err(_) => {
                    tracing::error!(file = %kept.file.display(), "a kept webhook delivery is gone from the disk");
                    self.drop_where(token, |k| k.header.id == kept.header.id);
                    continue;
                }
            };
            let opened = self
                .key
                .as_ref()
                .and_then(|key| key.open(&kept.header, &record))
                .and_then(|payload| serde_json::from_slice(&payload).ok());
            if let Some(delivery) = opened {
                return Some(Next {
                    id: kept.header.id,
                    delivery,
                });
            }
            self.set_aside(token, &kept.header.id, Why::Damaged);
        }
    }

    /// The Hub can not tell whether a delivery ran. Blocking.
    fn may_have_run(&self, token: &str, id: &str) {
        let _files = lock(&self.files);
        self.set_aside(token, id, Why::MayHaveRun);
    }

    /// The caller holds the files.
    fn set_aside(&self, token: &str, id: &str, why: Why) {
        let taken = lock(&self.index).take(token, |k| k.header.id == id);
        for kept in taken {
            if let Err(e) = self.aside.put(kept.file, Some(kept.header), why) {
                tracing::error!(error = %e.kind(), "a webhook delivery that was set aside is not tracked");
            }
        }
    }

    /// The Hub settled a delivery. Blocking.
    fn settled(&self, token: &str, id: &str) {
        let _files = lock(&self.files);
        self.drop_where(token, |k| k.header.id == id);
    }

    /// The token is gone, and everything its senders left with it. Blocking.
    pub(super) fn purge(&self, token: &str) {
        let _files = lock(&self.files);
        self.drop_where(token, |_| true);
        self.erase(self.aside.of_token(token));
    }

    /// Deletes every delivery past its time, and what could not be deleted before. Blocking.
    pub(super) fn sweep(&self, now_ms: u64) {
        let _files = lock(&self.files);
        for token in self.waiting_routes() {
            self.expire(&token, now_ms);
        }
        let expired = self.aside.expired(now_ms);
        if !expired.is_empty() {
            tracing::warn!(
                expired = expired.len(),
                "webhook deliveries that were set aside reached their time and are deleted"
            );
        }
        self.erase(expired);
        let again = std::mem::take(&mut *lock(&self.leftover));
        self.erase(again);
    }

    /// The caller holds the files.
    fn expire(&self, token: &str, now_ms: u64) {
        let expired = self.drop_where(token, |k| k.header.expires_at_ms <= now_ms);
        if expired > 0 {
            tracing::warn!(
                expired,
                "webhook deliveries expired before their Hub came back"
            );
        }
    }

    /// The caller holds the files.
    fn drop_where(&self, token: &str, which: impl FnMut(&Kept) -> bool) -> usize {
        let taken = lock(&self.index).take(token, which);
        let n = taken.len();
        self.erase(taken.into_iter().map(|k| k.file).collect());
        n
    }

    /// Overwrites and deletes files. Without its salt a record has no key any more, also where the file system keeps old
    /// blocks of a deleted file for a while.
    fn erase(&self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        let mut dirs = HashSet::new();
        for file in files {
            if let Err(e) = erase_one(&file) {
                tracing::warn!(error = %e.kind(), "a kept webhook delivery could not be deleted yet");
                lock(&self.leftover).push(file);
                continue;
            }
            dirs.extend(file.parent().map(Path::to_owned));
        }
        for dir in dirs {
            let _ = durable::sync_dir(&dir);
        }
    }
}

/// The deliveries of one address that are to be kept and are not on disk yet.
#[derive(Default)]
struct Line {
    len: usize,
    /// Resolves when the last one is through.
    last: Option<oneshot::Receiver<()>>,
}

/// The place of one delivery in its line. Hold it until the delivery is on disk and in the index, or refused.
pub(super) struct Place {
    buffer: Arc<OfflineBuffer>,
    token: String,
    before: Option<oneshot::Receiver<()>>,
    /// Its drop lets the next one go.
    _done: oneshot::Sender<()>,
}

impl Place {
    /// Returns once every earlier one is through.
    pub(super) async fn turn(&mut self) {
        if let Some(before) = &mut self.before {
            // The other end is only ever dropped.
            let _ = before.await;
        }
        self.before = None;
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut lines = lock(&self.buffer.lines);
        if let Some(line) = lines.get_mut(&self.token) {
            line.len -= 1;
            if line.len == 0 {
                lines.remove(&self.token);
            }
        }
    }
}

fn erase_one(file: &Path) -> io::Result<()> {
    use std::io::Write as _;
    let overwrite = || {
        let mut out = std::fs::OpenOptions::new().write(true).open(file)?;
        let len = usize::try_from(out.metadata()?.len()).unwrap_or(0);
        out.write_all(&vec![0; len])?;
        out.sync_all()
    };
    match overwrite() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        // Deleting it matters more.
        _ => std::fs::remove_file(file)?,
    }
    Ok(())
}

/// The number a record's name starts with.
fn record_number(file: &Path) -> Option<u64> {
    let name = file.file_name()?.to_str()?.strip_suffix(RECORD_SUFFIX)?;
    name.split_once('-')?.0.parse().ok()
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
