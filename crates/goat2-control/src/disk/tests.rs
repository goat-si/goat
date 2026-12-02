use std::fs;
use std::io::Write;

use openraft::impls::leader_id_adv::LeaderId;
use openraft::storage::{RaftLogStorageExt, RaftSnapshotBuilder, RaftStateMachine};
use openraft::testing::log::{StoreBuilder, Suite};
use openraft::type_config::TypeConfigExt;
use openraft::vote::RaftLeaderId;
use openraft::{EntryPayload, StorageError, Vote};
use tempfile::TempDir;

use super::*;
use crate::state::{Command, ControlEntry};
use crate::store::{MemLogStore, StateMachineStore};

fn log_id(term: u64, index: u64) -> LogIdOf<C> {
    LogIdOf::<C>::new(LeaderId::new(term, 1), index)
}

fn entry(term: u64, index: u64) -> Entry {
    let cmd = Command::SetHome {
        machine: format!("m{index}"),
    };
    Entry {
        log_id: log_id(term, index),
        payload: EntryPayload::Normal(ControlEntry::new(index, &cmd)),
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

fn indexes(store: &DiskLogStore) -> Vec<u64> {
    store
        .with(|i| i.log.keys().copied().collect())
        .expect("read")
}

fn storage(e: std::io::Error) -> StorageError<C> {
    StorageError::read(C::err_from_error(&e))
}

struct Disk;
impl StoreBuilder<C, DiskLogStore, StateMachineStore, TempDir> for Disk {
    async fn build(&self) -> Result<(TempDir, DiskLogStore, StateMachineStore), StorageError<C>> {
        let tmp = TempDir::new().map_err(storage)?;
        let dir = ControlDir::open(tmp.path()).map_err(storage)?;
        let log = DiskLogStore::open(&dir).map_err(storage)?;
        let sm = StateMachineStore::open(&dir).map_err(storage)?;
        Ok((tmp, log, sm))
    }
}

struct Mem;
impl StoreBuilder<C, MemLogStore, StateMachineStore> for Mem {
    async fn build(&self) -> Result<((), MemLogStore, StateMachineStore), StorageError<C>> {
        Ok(((), MemLogStore::default(), StateMachineStore::default()))
    }
}

#[test]
fn disk_store_passes_the_openraft_storage_suite() {
    rt().block_on(async { Suite::test_all(Disk).await.expect("suite") });
}

#[test]
fn mem_store_passes_the_openraft_storage_suite() {
    rt().block_on(async { Suite::test_all(Mem).await.expect("suite") });
}

#[test]
fn log_vote_and_commit_survive_a_reopen() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.blocking_append((1..=5).map(|i| entry(1, i)))
            .await
            .expect("append");
        log.save_vote(&Vote::new(3, 2)).await.expect("vote");
        log.save_committed(Some(log_id(1, 4)))
            .await
            .expect("commit");
        log.truncate_after(Some(log_id(1, 3)))
            .await
            .expect("truncate");
        log.blocking_append([entry(2, 4)]).await.expect("append");
    });
    let mut log = DiskLogStore::open(&dir).expect("reopen");
    assert_eq!(indexes(&log), vec![1, 2, 3, 4]);
    rt().block_on(async {
        assert_eq!(log.read_vote().await.expect("vote"), Some(Vote::new(3, 2)));
        assert_eq!(
            log.read_committed().await.expect("commit"),
            Some(log_id(1, 4))
        );
        let state = log.get_log_state().await.expect("state");
        assert_eq!(state.last_log_id, Some(log_id(2, 4)));
        log.purge(log_id(1, 2)).await.expect("purge");
    });
    let mut log = DiskLogStore::open(&dir).expect("reopen");
    assert_eq!(indexes(&log), vec![3, 4]);
    let state = rt().block_on(log.get_log_state()).expect("state");
    assert_eq!(
        (state.last_purged_log_id, state.last_log_id),
        (Some(log_id(1, 2)), Some(log_id(2, 4)))
    );
}

#[test]
fn a_torn_last_line_is_dropped_and_appends_go_on() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.blocking_append((1..=2).map(|i| entry(1, i)))
            .await
            .expect("append");
    });
    let path = dir.raft("log").join("log.jsonl");
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("file")
        .write_all(br#"{"log_id":{"leader_id""#)
        .expect("torn");
    let mut log = DiskLogStore::open(&dir).expect("reopen after a crash mid-append");
    assert_eq!(indexes(&log), vec![1, 2]);
    rt().block_on(log.blocking_append([entry(1, 3)]))
        .expect("append");
    assert_eq!(
        indexes(&DiskLogStore::open(&dir).expect("reopen")),
        vec![1, 2, 3]
    );
}

#[test]
fn a_bad_line_before_the_end_refuses_to_open() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.blocking_append((1..=3).map(|i| entry(1, i)))
            .await
            .expect("append");
    });
    let path = dir.raft("log").join("log.jsonl");
    let text = fs::read_to_string(&path).expect("read");
    let mut lines: Vec<&str> = text.lines().collect();
    lines[1] = "not json";
    fs::write(&path, lines.join("\n") + "\n").expect("write");
    assert_eq!(
        DiskLogStore::open(&dir).expect_err("corrupt").kind(),
        std::io::ErrorKind::InvalidData
    );
}

#[test]
fn a_purge_cut_short_after_writing_purged_finishes_on_open() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.blocking_append((1..=4).map(|i| entry(1, i)))
            .await
            .expect("append");
    });
    write_json(&dir.raft("purged"), &Some(log_id(1, 2))).expect("purged");
    assert_eq!(
        indexes(&DiskLogStore::open(&dir).expect("reopen")),
        vec![3, 4]
    );
}

#[test]
fn the_state_machine_starts_from_its_newest_snapshot() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut sm = StateMachineStore::open(&dir).expect("open");
        for i in 1..=3u64 {
            let e = entry(1, i);
            let stream = futures_util::stream::iter([Ok((e, None))]);
            sm.apply(stream).await.expect("apply");
            sm.build_snapshot().await.expect("snapshot");
        }
    });
    assert_eq!(
        snapshot_files(&dir.snapshots()).expect("list").len(),
        SNAPSHOTS_KEPT
    );
    let mut sm = StateMachineStore::open(&dir).expect("reopen");
    rt().block_on(async {
        assert_eq!(sm.read(|s| s.home.clone()).await, Some("m3".to_owned()));
        let (applied, _) = sm.applied_state().await.expect("applied");
        assert_eq!(applied, Some(log_id(1, 3)));
        let snap = sm
            .get_current_snapshot()
            .await
            .expect("current")
            .expect("some");
        assert_eq!(snap.meta.last_log_id, Some(log_id(1, 3)));
    });
}

#[test]
fn cluster_info_round_trips() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    assert_eq!(dir.cluster().expect("read"), None);
    let info = ClusterInfo {
        v: 1,
        cluster_id: "c1".into(),
        lineage: crate::state::LineageId::first(),
        node_id: 2,
        machine: "studio".into(),
        superseded_by: None,
    };
    dir.save_cluster(&info).expect("save");
    assert_eq!(
        ControlDir::open(tmp.path())
            .expect("dir")
            .cluster()
            .expect("read"),
        Some(info)
    );
    assert!(tmp.path().join("control/cluster.json").exists());
}

/// A slice-3 `cluster.json` (lineage as a number, no `supersededBy`) still opens.
#[test]
fn an_older_cluster_file_still_reads() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    fs::write(
        tmp.path().join("control/cluster.json"),
        r#"{"v":1,"clusterId":"c1","lineage":1,"nodeId":2,"machine":"studio"}"#,
    )
    .expect("write");
    let info = dir.cluster().expect("read").expect("some");
    assert_eq!(info.lineage, crate::state::LineageId::first());
    assert_eq!(info.superseded_by, None);
}

#[test]
fn a_last_record_without_its_newline_is_kept_and_the_next_append_stays_separate() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.blocking_append((1..=2).map(|i| entry(1, i)))
            .await
            .expect("append");
    });
    // The crash came after the second record's bytes and before its newline.
    let path = dir.raft("log").join("log.jsonl");
    let mut bytes = fs::read(&path).expect("read");
    assert_eq!(bytes.pop(), Some(b'\n'));
    fs::write(&path, &bytes).expect("write");
    let mut log = DiskLogStore::open(&dir).expect("reopen");
    assert_eq!(indexes(&log), vec![1, 2]);
    rt().block_on(log.blocking_append([entry(1, 3)]))
        .expect("append");
    assert_eq!(
        indexes(&DiskLogStore::open(&dir).expect("reopen again")),
        vec![1, 2, 3]
    );
}

#[test]
fn a_corrupt_final_record_with_its_newline_refuses_to_open() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.blocking_append((1..=2).map(|i| entry(1, i)))
            .await
            .expect("append");
    });
    let path = dir.raft("log").join("log.jsonl");
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("file")
        .write_all(b"{not json}\n")
        .expect("write");
    assert_eq!(
        DiskLogStore::open(&dir).expect_err("corrupt").kind(),
        std::io::ErrorKind::InvalidData
    );
}

#[test]
fn a_tail_torn_inside_a_utf8_character_is_repaired() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.blocking_append((1..=2).map(|i| entry(1, i)))
            .await
            .expect("append");
    });
    let path = dir.raft("log").join("log.jsonl");
    // The first two bytes of a three-byte character, as a crash mid-append can leave them.
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("file")
        .write_all(b"{\"x\":\"\xEC\x9D")
        .expect("torn");
    let mut log = DiskLogStore::open(&dir).expect("reopen");
    assert_eq!(indexes(&log), vec![1, 2]);
    assert!(
        fs::read(&path).expect("read").ends_with(b"\n"),
        "repaired on open"
    );
    rt().block_on(log.blocking_append([entry(1, 3)]))
        .expect("append");
    assert_eq!(
        indexes(&DiskLogStore::open(&dir).expect("reopen")),
        vec![1, 2, 3]
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_log_refuses_to_open_instead_of_starting_empty() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.blocking_append((1..=2).map(|i| entry(1, i)))
            .await
            .expect("append");
    });
    let path = dir.raft("log").join("log.jsonl");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o200)).expect("chmod");
    if fs::read(&path).is_ok() {
        return; // running as root: permissions do not apply
    }
    assert!(DiskLogStore::open(&dir).is_err());
}

#[test]
fn an_interrupted_purge_is_finished_on_disk() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.blocking_append((1..=4).map(|i| entry(1, i)))
            .await
            .expect("append");
    });
    write_json(&dir.raft("purged"), &Some(log_id(1, 2))).expect("purged");
    DiskLogStore::open(&dir).expect("reopen");
    let (on_disk, _) = read_log(&dir.raft("log").join("log.jsonl")).expect("read");
    assert_eq!(on_disk.keys().copied().collect::<Vec<_>>(), vec![3, 4]);
}

#[test]
fn a_committed_none_reads_back() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.save_committed(None).await.expect("commit none");
    });
    let mut log = DiskLogStore::open(&dir).expect("reopen");
    assert_eq!(rt().block_on(log.read_committed()).expect("read"), None);
}

#[test]
fn durable_sync_succeeds_on_files_directories_and_persists_log_appends() {
    let tmp = TempDir::new().expect("tmp");
    let file_path = tmp.path().join("probe.dat");
    let mut f = File::create(&file_path).expect("create");
    f.write_all(b"durable-payload").expect("write");
    durable_sync(&f).expect("durable_sync file");
    sync_dir(tmp.path()).expect("sync_dir");

    let atomic_path = tmp.path().join("atomic.json");
    write_atomic(&atomic_path, br#"{"ok":true}"#).expect("write_atomic");
    assert_eq!(fs::read(&atomic_path).expect("read"), br#"{"ok":true}"#);

    let dir = ControlDir::open(tmp.path()).expect("dir");
    rt().block_on(async {
        let mut log = DiskLogStore::open(&dir).expect("open");
        log.blocking_append([entry(1, 1), entry(1, 2)])
            .await
            .expect("append");
    });
    let reopened = DiskLogStore::open(&dir).expect("reopen");
    assert_eq!(indexes(&reopened), vec![1, 2]);
}

#[test]
fn load_snapshot_rejects_decompression_bomb_on_disk() {
    let tmp = TempDir::new().expect("tmp");
    let dir = ControlDir::open(tmp.path()).expect("dir");
    let bomb_plain = vec![b'0'; MAX_SNAPSHOT_DISK_ENVELOPE_BYTES + 4096];
    let bomb_packed = zstd::encode_all(&bomb_plain[..], 3).expect("compress");
    let path = dir
        .snapshots()
        .join("00000000000000000001-00000000000000000001.bin");
    fs::write(&path, &bomb_packed).expect("write bomb");
    let err = load_snapshot(&dir.snapshots()).expect_err("bomb rejected");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}
