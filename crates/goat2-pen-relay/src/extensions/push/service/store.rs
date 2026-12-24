//! The store (`push.go:1025-1502`): a 0600 JSON snapshot written atomically; `<store>.journal`, one JSON line per
//! accepted register or unregister, fsynced before the change is applied and answered; and `<store>.seen`, fixed
//! 24-byte notify dedupe records, fsynced before the notify is answered. Compaction folds the journal into a new
//! snapshot and rewrites the dedupe file with only live entries. A failed append is cut back to the last good length;
//! when that fails too the file refuses changes until a restart. Start-up replays the snapshot, then the journal (a torn
//! last line is skipped, any other bad line refuses the start), then the dedupe file (a torn last record is dropped).
//!
//! The journal and the dedupe file are written at explicit offsets, never opened for append: on Windows an append-only
//! handle cannot be truncated (#5557), and the dedupe file is closed before its replacement, which Windows needs too.
//!
//! Two deliberate differences from Go. Start-up loads every stored registration and tombstone whatever the configured
//! limits (Go's `load` skips the ones over the limits, and the start-up compaction then deletes them for good, so a
//! restart with lower limits loses ownership and replay state); the limits apply to new registrations only. And on
//! unix a failed directory flush after an atomic rename is an error (Go ignores it): compaction then keeps the journal
//! and retries, and no dedupe record goes into a replaced `.seen` file until its directory is flushed.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::strictjson::{self, Fields, Value};

use super::registry::{Bucket, Device, Key, Registration, State, Tomb};
use super::valid::{
    valid_account_id, valid_push_device_id, valid_push_env, valid_push_platform, valid_push_token,
};
use super::{Shared, bump, from_unix_ms, lock, unix_ms};

/// `pushStoreVersion`.
const PUSH_STORE_VERSION: i64 = 1;
/// `maxPushStoreBytes`: the largest snapshot, journal or dedupe file start-up reads.
const MAX_PUSH_STORE_BYTES: u64 = 256 << 20;
/// `pushSeenRecord`: a 16-byte dedupe key and an 8-byte big-endian expiry in Unix ms.
const PUSH_SEEN_RECORD: usize = 24;

/// A write that must not be applied or acknowledged (Go's `errPushStore`).
pub(super) struct StoreFailed;

/// The journal under Go's `journalMu`.
#[derive(Default)]
pub(super) struct JournalIo {
    pub(super) file: Option<File>,
    /// Entries since the last compaction.
    pub(super) journaled: usize,
    /// The last known-good length: appends write there and a failed append is cut back to it.
    pub(super) size: u64,
    pub(super) broken: bool,
}

/// The dedupe file under Go's `seenIOMu`.
#[derive(Default)]
pub(super) struct SeenIo {
    pub(super) file: Option<File>,
    /// Records the file holds.
    pub(super) records: usize,
    /// Its good length, where the next record is written.
    pub(super) size: u64,
    pub(super) broken: bool,
    /// A compaction may have renamed a new file into place without flushing the directory: flush it before the file is
    /// reopened and written, or a crash could bring back the old file without the records written since.
    pub(super) dir_unsynced: bool,
}

#[cfg(test)]
pub(super) type WriteHook = std::sync::Arc<dyn Fn(&Path, &[u8]) -> io::Result<()> + Send + Sync>;
#[cfg(test)]
pub(super) type OpenHook = std::sync::Arc<dyn Fn(&Path) -> io::Result<File> + Send + Sync>;
#[cfg(test)]
pub(super) type SyncHook = std::sync::Arc<dyn Fn(&Path, &File) -> io::Result<()> + Send + Sync>;
#[cfg(test)]
pub(super) type DirSyncHook = std::sync::Arc<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// Go's unexported test hooks (`writeAtomicHook`, `openSeenHook`, `syncHook`), and `dir_sync`, which replaces the
/// directory flush after an atomic rename.
#[cfg(test)]
#[derive(Default)]
pub(super) struct IoHooks {
    pub(super) write_atomic: Option<WriteHook>,
    pub(super) open_seen: Option<OpenHook>,
    pub(super) sync: Option<SyncHook>,
    pub(super) dir_sync: Option<DirSyncHook>,
}

/// One device in the snapshot, or one journal line (`pushStoreDevice`, `pushStoreTombstone`, `pushJournalEntry`).
#[derive(Default)]
pub(super) struct JournalEntry {
    op: String,
    account_id: String,
    device_id: String,
    platform: String,
    environment: String,
    push_token: String,
    sign_pub: String,
    last_ts_ms: i64,
    registered_at_ms: i64,
    until_ms: i64,
}

const ENTRY_FIELDS: [&str; 10] = [
    "op",
    "accountId",
    "deviceId",
    "platform",
    "environment",
    "pushToken",
    "signPub",
    "lastTsMs",
    "registeredAtMs",
    "untilMs",
];

impl JournalEntry {
    /// A "put": the whole new state of a registration.
    pub(super) fn put(r: &Registration, at_ms: i64) -> Self {
        Self {
            op: "put".into(),
            account_id: r.account.clone(),
            device_id: r.device.clone(),
            platform: r.platform.clone(),
            environment: r.env.clone(),
            push_token: r.token.clone(),
            sign_pub: b64::encode(&r.owner),
            last_ts_ms: r.ts_ms,
            registered_at_ms: at_ms,
            until_ms: 0,
        }
    }

    /// A "del": the registration is gone and a tombstone holds `last_ts_ms` until `until_ms`.
    pub(super) fn del(account: &str, device: &str, last_ts_ms: i64, until_ms: i64) -> Self {
        Self {
            op: "del".into(),
            account_id: account.into(),
            device_id: device.into(),
            last_ts_ms,
            until_ms,
            ..Self::default()
        }
    }

    /// The journal line as Go's `json.Marshal` writes it (`omitempty` on the optional members).
    fn encode(&self) -> Vec<u8> {
        let mut m = vec![
            ("op".to_string(), Value::str(&self.op)),
            ("accountId".to_string(), Value::str(&self.account_id)),
            ("deviceId".to_string(), Value::str(&self.device_id)),
        ];
        for (k, v) in [
            ("platform", &self.platform),
            ("environment", &self.environment),
            ("pushToken", &self.push_token),
            ("signPub", &self.sign_pub),
        ] {
            if !v.is_empty() {
                m.push((k.to_string(), Value::str(v)));
            }
        }
        m.push(("lastTsMs".to_string(), Value::int(self.last_ts_ms)));
        for (k, v) in [
            ("registeredAtMs", self.registered_at_ms),
            ("untilMs", self.until_ms),
        ] {
            if v != 0 {
                m.push((k.to_string(), Value::int(v)));
            }
        }
        strictjson::encode(&Value::Object(m))
    }

    /// Go's `json.Unmarshal` into the struct: names match case-insensitively, unknown members are ignored, the last
    /// duplicate wins, `null` leaves the zero value, and a wrong type is an error.
    fn decode(v: &Value) -> Result<Self, strictjson::Error> {
        if *v == Value::Null {
            return Ok(Self::default());
        }
        let f = Fields::of(v, &ENTRY_FIELDS)?;
        Ok(Self {
            op: f.string("op")?,
            account_id: f.string("accountId")?,
            device_id: f.string("deviceId")?,
            platform: f.string("platform")?,
            environment: f.string("environment")?,
            push_token: f.string("pushToken")?,
            sign_pub: f.string("signPub")?,
            last_ts_ms: f.i64("lastTsMs")?,
            registered_at_ms: f.i64("registeredAtMs")?,
            until_ms: f.i64("untilMs")?,
        })
    }
}

/// `pushStoreFile` as read.
struct Snapshot {
    v: i64,
    devices: Vec<JournalEntry>,
    tombstones: Vec<JournalEntry>,
}

fn decode_snapshot(b: &[u8]) -> Result<Snapshot, strictjson::Error> {
    let v = strictjson::parse(b)?;
    if v == Value::Null {
        return Ok(Snapshot {
            v: 0,
            devices: Vec::new(),
            tombstones: Vec::new(),
        });
    }
    let names = ["v", "devices", "tombstones"];
    let f = Fields::of(&v, &names)?;
    Ok(Snapshot {
        v: f.i64("v")?,
        devices: f.list("devices", JournalEntry::decode)?.unwrap_or_default(),
        tombstones: f
            .list("tombstones", JournalEntry::decode)?
            .unwrap_or_default(),
    })
}

/// Go's `len(bytes.TrimSpace(line)) == 0`: nothing but Unicode white space (invalid UTF-8 is not space).
fn blank(line: &[u8]) -> bool {
    std::str::from_utf8(line).is_ok_and(|s| s.trim().is_empty())
}

/// `readBounded`: a whole file of at most [`MAX_PUSH_STORE_BYTES`].
fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let f = File::open(path).map_err(|e| with_path("open", path, e))?;
    let mut b = Vec::new();
    f.take(MAX_PUSH_STORE_BYTES + 1)
        .read_to_end(&mut b)
        .map_err(|e| with_path("read", path, e))?;
    if b.len() as u64 > MAX_PUSH_STORE_BYTES {
        return Err(io::Error::other("file too large"));
    }
    Ok(b)
}

/// Go's `*PathError` text: `<op> <path>: <cause>` (the cause is the operating system's message as Rust prints it).
fn with_path(op: &str, path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{op} {}: {e}", path.display()))
}

#[cfg(unix)]
fn set_private(f: &File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))
}

/// Go's `Chmod(0o600)` on Windows only clears the read-only attribute.
#[cfg(not(unix))]
fn set_private(f: &File) -> io::Result<()> {
    let mut p = f.metadata()?.permissions();
    #[allow(
        clippy::permissions_set_readonly_false,
        reason = "Go's Chmod(0600) on Windows only clears the read-only attribute of a per-user file"
    )]
    p.set_readonly(false);
    f.set_permissions(p)
}

/// New files are created 0600 (Go's `OpenFile(..., 0o600)` and `CreateTemp`).
#[cfg(unix)]
fn private_options() -> OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut o = OpenOptions::new();
    o.mode(0o600);
    o
}

#[cfg(not(unix))]
fn private_options() -> OpenOptions {
    OpenOptions::new()
}

/// `openStoreFile`: the journal or the dedupe file, for writing at explicit offsets (never `O_APPEND`).
pub(super) fn open_store_file(path: &Path) -> io::Result<File> {
    private_options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| with_path("open", path, e))
}

fn write_at(f: &File, b: &[u8], offset: u64) -> io::Result<()> {
    let mut f = f;
    f.seek(SeekFrom::Start(offset))?;
    f.write_all(b)
}

/// `writeFileAtomic`: a 0600 temp file beside `path` (`.<name>.tmp-<random>`), written and fsynced, renamed over
/// `path`, then the directory fsynced. A failure before the rename removes the temp file and leaves `path` as it was;
/// a failed directory flush after it is an error too (see [`sync_dir`]), with `path` already replaced.
/// The store goes through [`Shared::write_atomic`]; tests call this from their write hooks.
#[cfg(test)]
pub(super) fn write_file_atomic(path: &Path, b: &[u8]) -> io::Result<()> {
    write_file_atomic_with(path, b, sync_dir)
}

/// The directory holding `path`.
fn parent_dir(path: &Path) -> PathBuf {
    match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Where the temporary files of an atomic write to `path` live, and how their names start.
pub(super) fn temp_names(path: &Path) -> (PathBuf, String) {
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    (parent_dir(path), format!(".{base}.tmp-"))
}

fn write_file_atomic_with(
    path: &Path,
    b: &[u8],
    sync_dir: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let (dir, prefix) = temp_names(path);
    let (tmp_path, tmp) = create_temp(&dir, &prefix)?;
    let written = (|| {
        set_private(&tmp)?;
        (&tmp).write_all(b)?;
        tmp.sync_all()
    })();
    drop(tmp);
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp_path, path)) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    sync_dir(&dir)
}

/// Flushes `dir`, so a rename into it survives a crash. On unix a failure is returned (Go ignores it): the caller
/// must not rely on the rename until a later flush succeeds. Windows cannot open a directory as a file to flush it;
/// there this keeps Go's behaviour (try, ignore the result) and NTFS's own metadata journaling is all there is.
#[cfg(unix)]
pub(super) fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| with_path("sync", dir, e))
}

#[cfg(not(unix))]
pub(super) fn sync_dir(dir: &Path) -> io::Result<()> {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// `os.CreateTemp(dir, prefix + "*")`: a new file with a random decimal suffix.
fn create_temp(dir: &Path, prefix: &str) -> io::Result<(PathBuf, File)> {
    for _ in 0..10_000 {
        let p = dir.join(format!("{prefix}{}", rand::random::<u32>()));
        match private_options().write(true).create_new(true).open(&p) {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(with_path("open", &p, e)),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("open {}: too many temp file names taken", dir.display()),
    ))
}

impl Shared {
    #[cfg(test)]
    fn hooks(&self) -> IoHooks {
        let h = lock(&self.hooks);
        IoHooks {
            write_atomic: h.write_atomic.clone(),
            open_seen: h.open_seen.clone(),
            sync: h.sync.clone(),
            dir_sync: h.dir_sync.clone(),
        }
    }

    fn write_atomic(&self, path: &Path, b: &[u8]) -> io::Result<()> {
        #[cfg(test)]
        if let Some(h) = self.hooks().write_atomic {
            return h(path, b);
        }
        write_file_atomic_with(path, b, |dir| self.sync_dir(dir))
    }

    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        #[cfg(test)]
        if let Some(h) = self.hooks().dir_sync {
            return h(dir);
        }
        sync_dir(dir)
    }

    /// `syncIOLocked`: flushes the journal or the dedupe file at `path` to disk.
    fn sync(&self, path: &Path, f: &File) -> io::Result<()> {
        #[cfg(test)]
        if let Some(h) = self.hooks().sync {
            return h(path, f);
        }
        let _ = path;
        f.sync_all()
    }

    fn open_seen_file(&self, path: &Path) -> io::Result<File> {
        #[cfg(test)]
        if let Some(h) = self.hooks().open_seen {
            return h(path);
        }
        open_store_file(path)
    }

    /// `load`: the snapshot, then the journal replayed over it. A missing file is empty; entries that fail validation
    /// are skipped. Runs before any task starts.
    ///
    /// Every valid registration and unexpired tombstone is loaded, even past `max_devices_per_account` or
    /// `max_devices` (a restart with lower limits). Skipping them, as Go's `load` does (`push.go:1486-1500`), would
    /// lose them for good: start-up compacts what was loaded and empties the journal. Holding them keeps every owner
    /// and every replay timestamp; the limits refuse new registrations (and tombstones) until the count drops below
    /// them, and existing registrations can still refresh or unregister.
    pub(super) fn load(&self) -> Result<(), String> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        let now = self.now();
        let mut st = self.state();
        match read_bounded(&paths.snapshot) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("relayserver: push store: {e}")),
            Ok(b) => {
                let snap = decode_snapshot(&b).map_err(|_| {
                    format!(
                        "relayserver: push store {} is not valid JSON",
                        paths.snapshot.display()
                    )
                })?;
                if snap.v != PUSH_STORE_VERSION {
                    return Err(format!(
                        "relayserver: push store version {} not supported",
                        snap.v
                    ));
                }
                for d in &snap.devices {
                    self.load_put(&mut st, d);
                }
                for t in &snap.tombstones {
                    self.load_del(&mut st, t, now);
                }
            }
        }
        let journal = match read_bounded(&paths.journal) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("relayserver: push journal: {e}")),
            Ok(j) => j,
        };
        let lines: Vec<&[u8]> = journal.split(|&c| c == b'\n').collect();
        for (i, line) in lines.iter().enumerate() {
            if blank(line) {
                continue;
            }
            let entry = strictjson::parse(line).and_then(|v| JournalEntry::decode(&v));
            match entry {
                Ok(e) if e.op == "put" => self.load_put(&mut st, &e),
                Ok(e) if e.op == "del" => self.load_del(&mut st, &e, now),
                Ok(_) => {}
                // Only the last line may be torn (a crash mid-append, never acknowledged); anything earlier means
                // acknowledged changes may be lost, so refuse to start.
                Err(_) if i == lines.len() - 1 => {}
                Err(_) => {
                    return Err(format!(
                        "relayserver: push journal {} is corrupt",
                        paths.journal.display()
                    ));
                }
            }
        }
        Ok(())
    }

    fn load_put(&self, st: &mut State, e: &JournalEntry) {
        let Some(owner) = b64::decode(&e.sign_pub).and_then(|b| <[u8; 32]>::try_from(b).ok())
        else {
            return;
        };
        if !valid_account_id(&e.account_id)
            || !valid_push_device_id(&e.device_id)
            || !valid_push_platform(&e.platform)
            || !valid_push_env(&e.environment)
            || !valid_push_token(&e.push_token)
        {
            return;
        }
        let d = Device {
            platform: e.platform.clone(),
            env: e.environment.clone(),
            token: e.push_token.clone(),
            owner,
            last_ts: e.last_ts_ms,
            registered_ms: e.registered_at_ms,
            instance: self.next_id(),
            bucket: Bucket::default(),
            coalesce_until: None,
            pending: None,
            timer: None,
        };
        st.put(&e.account_id, &e.device_id, d);
    }

    fn load_del(&self, st: &mut State, e: &JournalEntry, now: i128) {
        st.remove(&e.account_id, &e.device_id);
        let k = Key::new(&e.account_id, &e.device_id);
        let until = from_unix_ms(e.until_ms);
        // No room check (see `load`): an unexpired tombstone is what keeps an older register refused.
        if now < until {
            st.tombs.insert(
                k,
                Tomb {
                    last_ts: e.last_ts_ms,
                    until,
                },
            );
        }
    }

    /// Start-up after [`Shared::load`]: fold the journal into a fresh snapshot (which also proves both files are
    /// writable), then load and rewrite the dedupe file.
    pub(super) fn open_store(&self) -> Result<(), String> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        let wrap =
            |e: io::Error| format!("relayserver: push store {}: {e}", paths.snapshot.display());
        {
            let mut j = lock(&self.journal);
            self.open_journal(&mut j)
                .and_then(|()| self.compact_store(&mut j))
                .map_err(wrap)?;
        }
        let mut s = lock(&self.seen_io);
        self.load_seen()
            .and_then(|()| self.compact_seen(&mut s))
            .map_err(wrap)
    }

    fn open_journal(&self, j: &mut JournalIo) -> io::Result<()> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        let f = open_store_file(&paths.journal)?;
        set_private(&f)?;
        j.size = f.metadata()?.len();
        j.file = Some(f);
        Ok(())
    }

    /// `closeFiles`.
    pub(super) fn close_files(&self) {
        lock(&self.journal).file = None;
        lock(&self.seen_io).file = None;
    }

    /// Close's last step: the final snapshot, then both files closed.
    pub(super) fn final_save(&self) -> io::Result<()> {
        let r = {
            let mut j = lock(&self.journal);
            let r = self.compact_store(&mut j);
            j.file = None;
            r
        };
        lock(&self.seen_io).file = None;
        r
    }

    /// `appendJournalIOLocked`: makes `e` durable before the caller applies and acknowledges it. Without a store it
    /// does nothing; on a failure the change must not be applied (503).
    pub(super) fn append_journal(
        &self,
        j: &mut JournalIo,
        e: &JournalEntry,
    ) -> Result<(), StoreFailed> {
        self.append_journal_all(j, std::slice::from_ref(e))
    }

    /// [`Shared::append_journal`] for several entries, durable together with one write.
    pub(super) fn append_journal_all(
        &self,
        j: &mut JournalIo,
        entries: &[JournalEntry],
    ) -> Result<(), StoreFailed> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        if entries.is_empty() {
            return Ok(());
        }
        if j.broken {
            return Err(StoreFailed);
        }
        let mut b = Vec::new();
        for e in entries {
            b.extend_from_slice(&e.encode());
            b.push(b'\n');
        }
        let written = match &j.file {
            None => return Err(StoreFailed),
            Some(f) => write_at(f, &b, j.size).and_then(|()| self.sync(&paths.journal, f)),
        };
        if written.is_err() {
            self.rollback_journal(j);
            return Err(StoreFailed);
        }
        j.size += b.len() as u64;
        j.journaled += entries.len();
        Ok(())
    }

    /// `rollbackJournalIOLocked`: cuts the journal back to its last known-good size after a failed append, so a
    /// partial record can never swallow a later one. If that fails too, the store refuses changes.
    fn rollback_journal(&self, j: &mut JournalIo) {
        bump(&self.counters.save_failures);
        let Some(paths) = &self.cfg.store else {
            return;
        };
        let cut = j
            .file
            .as_ref()
            .is_some_and(|f| f.set_len(j.size).is_ok() && self.sync(&paths.journal, f).is_ok());
        if !cut {
            j.broken = true;
        }
    }

    /// `maybeCompactStoreIOLocked`: rewrites the snapshot once the journal is long, after the change that grew it was
    /// applied, holding only the journal lock. Before the journal is emptied it still holds every change, and
    /// compaction is retried at the next entry; a flush failing after the truncate marks the journal broken instead.
    pub(super) fn maybe_compact_store(&self, j: &mut JournalIo) {
        if self.cfg.store.is_none() || j.journaled < self.cfg.compact_every {
            return;
        }
        if self.compact_store(j).is_err() {
            bump(&self.counters.save_failures);
        }
    }

    /// `compactStoreIOLocked`: snapshots the registrations and tombstones briefly under the state lock, then encodes,
    /// writes the snapshot atomically and empties the journal outside it. The journal is emptied only once the
    /// snapshot's rename is durable (directory flushed): if any step of the write fails, the journal keeps every
    /// entry, `journaled` is not reset, and the next entry retries the compaction.
    pub(super) fn compact_store(&self, j: &mut JournalIo) -> io::Result<()> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        let (devices, tombstones) = {
            let st = self.state();
            let mut devices = Vec::with_capacity(st.devices);
            for (account, devs) in &st.accounts {
                for (device, d) in devs {
                    devices.push(Value::Object(vec![
                        ("accountId".into(), Value::str(account)),
                        ("deviceId".into(), Value::str(device)),
                        ("platform".into(), Value::str(&d.platform)),
                        ("environment".into(), Value::str(&d.env)),
                        ("pushToken".into(), Value::str(&d.token)),
                        ("signPub".into(), Value::str(b64::encode(&d.owner))),
                        ("lastTsMs".into(), Value::int(d.last_ts)),
                        ("registeredAtMs".into(), Value::int(d.registered_ms)),
                    ]));
                }
            }
            let tombstones: Vec<Value> = st
                .tombs
                .iter()
                .map(|(k, t)| {
                    Value::Object(vec![
                        ("accountId".into(), Value::str(&k.account)),
                        ("deviceId".into(), Value::str(&k.device)),
                        ("lastTsMs".into(), Value::int(t.last_ts)),
                        ("untilMs".into(), Value::int(unix_ms(t.until))),
                    ])
                })
                .collect();
            (devices, tombstones)
        };
        let b = strictjson::encode(&Value::Object(vec![
            ("v".into(), Value::int(PUSH_STORE_VERSION)),
            ("devices".into(), Value::Array(devices)),
            ("tombstones".into(), Value::Array(tombstones)),
        ]));
        self.write_atomic(&paths.snapshot, &b)?;
        if let Some(f) = &j.file {
            f.set_len(0)?;
            // The journal is empty now, flushed or not: appends write at size.
            j.size = 0;
            if let Err(e) = self.sync(&paths.journal, f) {
                // Its length on disk is unknown (empty, or entries the snapshot already holds): refuse changes until
                // a restart replays the snapshot and whatever the journal kept.
                j.broken = true;
                return Err(e);
            }
        }
        j.journaled = 0;
        self.erase_unsaved.store(false, Ordering::Release);
        Ok(())
    }

    fn open_seen(&self, s: &mut SeenIo) -> io::Result<()> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        let f = self.open_seen_file(&paths.seen)?;
        set_private(&f)?;
        let size = f.metadata()?.len();
        s.file = Some(f);
        s.size = size;
        s.records = usize::try_from(size / PUSH_SEEN_RECORD as u64).unwrap_or(usize::MAX);
        Ok(())
    }

    /// `appendSeenIOLocked`: makes dedupe entries durable before the notify that adds them is answered. After a
    /// failed reopen no file is open; the next append reopens it, so the service recovers instead of answering 503
    /// for good.
    pub(super) fn append_seen(
        &self,
        s: &mut SeenIo,
        keys: &[[u8; 16]],
        exp: i128,
    ) -> Result<(), StoreFailed> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        if s.broken {
            return Err(StoreFailed);
        }
        if s.file.is_none() && self.reopen_seen(s).is_err() {
            bump(&self.counters.save_failures);
            return Err(StoreFailed);
        }
        let exp = (unix_ms(exp) as u64).to_be_bytes();
        let mut b = Vec::with_capacity(keys.len() * PUSH_SEEN_RECORD);
        for k in keys {
            b.extend_from_slice(k);
            b.extend_from_slice(&exp);
        }
        let written = match &s.file {
            None => return Err(StoreFailed),
            Some(f) => write_at(f, &b, s.size).and_then(|()| self.sync(&paths.seen, f)),
        };
        if written.is_err() {
            self.rollback_seen(s);
            return Err(StoreFailed);
        }
        s.size += b.len() as u64;
        s.records += keys.len();
        Ok(())
    }

    /// Reopens the dedupe file after a compaction left none open, first flushing its directory if that compaction may
    /// have renamed a replacement into place without a durable directory entry.
    fn reopen_seen(&self, s: &mut SeenIo) -> io::Result<()> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        if s.dir_unsynced {
            self.sync_dir(&parent_dir(&paths.seen))?;
            s.dir_unsynced = false;
        }
        self.open_seen(s)
    }

    fn rollback_seen(&self, s: &mut SeenIo) {
        bump(&self.counters.save_failures);
        let Some(paths) = &self.cfg.store else {
            return;
        };
        let cut = s
            .file
            .as_ref()
            .is_some_and(|f| f.set_len(s.size).is_ok() && self.sync(&paths.seen, f).is_ok());
        if !cut {
            s.broken = true;
        }
    }

    /// `compactSeenIOLocked`: snapshots the live dedupe entries briefly under the state lock, rewrites the file
    /// atomically outside it, and reopens it. The file is closed before the replace (Windows refuses to rename over
    /// an open file); if the write fails, the file at the path (the old one, or the replacement when only the directory
    /// flush failed) is reopened by the next append, after its directory is flushed.
    pub(super) fn compact_seen(&self, s: &mut SeenIo) -> io::Result<()> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        let (b, n) = {
            let st = self.state();
            let mut b = Vec::with_capacity(st.seen_order.len() * PUSH_SEEN_RECORD);
            let mut n = 0;
            for k in &st.seen_order {
                if let Some(exp) = st.seen.get(k) {
                    b.extend_from_slice(k);
                    b.extend_from_slice(&(unix_ms(*exp) as u64).to_be_bytes());
                    n += 1;
                }
            }
            (b, n)
        };
        s.file = None;
        if let Err(e) = self.write_atomic(&paths.seen, &b) {
            s.dir_unsynced = true;
            return Err(e);
        }
        s.dir_unsynced = false;
        // A failed reopen leaves no file open (not broken): the next notify reopens it once the cause clears.
        self.open_seen(s)?;
        s.size = b.len() as u64;
        s.records = n;
        Ok(())
    }

    /// `loadSeen`: restores unexpired dedupe entries; a torn last record (a crash mid-append, never acknowledged) is
    /// dropped.
    fn load_seen(&self) -> io::Result<()> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        let b = match read_bounded(&paths.seen) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                return Err(io::Error::other(format!(
                    "relayserver: push dedupe file: {e}"
                )));
            }
            Ok(b) => b,
        };
        let now = self.now();
        let mut live: Vec<([u8; 16], i128)> = Vec::new();
        for rec in b.chunks_exact(PUSH_SEEN_RECORD) {
            let mut k = [0u8; 16];
            k.copy_from_slice(&rec[..16]);
            let mut e = [0u8; 8];
            e.copy_from_slice(&rec[16..]);
            let exp = from_unix_ms(i64::from_be_bytes(e));
            if now < exp {
                live.push((k, exp));
            }
        }
        live.sort_by_key(|&(_, exp)| exp);
        let mut st = self.state();
        for (k, exp) in live {
            match st.seen.get(&k) {
                None => {
                    st.seen_order.push_back(k);
                    st.seen.insert(k, exp);
                }
                Some(old) if *old < exp => {
                    st.seen.insert(k, exp);
                }
                Some(_) => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
impl super::PushService {
    /// Go's `CrashPushService`: the process dies; the operating system closes its files and nothing is flushed,
    /// compacted or saved.
    pub(crate) fn crash(&self) {
        self.shared.close_files();
    }

    pub(crate) fn has_device(&self, account: &str, device: &str) -> bool {
        self.shared.state().device(account, device).is_some()
    }

    pub(crate) fn journal_state(&self) -> (u64, bool) {
        let j = lock(&self.shared.journal);
        (j.size, j.broken)
    }

    pub(crate) fn seen_state(&self) -> (u64, bool) {
        let s = lock(&self.shared.seen_io);
        (s.size, s.broken)
    }

    /// Whether a dedupe file is open, its good size and its record count.
    pub(crate) fn seen_detail(&self) -> (bool, u64, usize) {
        let s = lock(&self.shared.seen_io);
        (s.file.is_some(), s.size, s.records)
    }

    pub(crate) fn compact_seen_now(&self) -> io::Result<()> {
        let mut s = lock(&self.shared.seen_io);
        self.shared.compact_seen(&mut s)
    }

    /// Sets the store's test hooks while it holds both file locks, the locks under which the store reads them.
    pub(super) fn set_hooks(&self, f: impl FnOnce(&mut IoHooks)) {
        let _j = lock(&self.shared.journal);
        let _s = lock(&self.shared.seen_io);
        f(&mut lock(&self.shared.hooks));
    }

    pub(crate) fn journal_path(&self) -> PathBuf {
        self.shared
            .cfg
            .store
            .as_ref()
            .map(|p| p.journal.clone())
            .unwrap_or_default()
    }

    pub(crate) fn seen_path(&self) -> PathBuf {
        self.shared
            .cfg
            .store
            .as_ref()
            .map(|p| p.seen.clone())
            .unwrap_or_default()
    }
}
