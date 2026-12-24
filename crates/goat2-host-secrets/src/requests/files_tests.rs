use super::files::TurnFiles;
use super::*;
use crate::store::FileSecretStore;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct NoRequests;

#[async_trait]
impl SecretRequestLedger for NoRequests {
    async fn load(
        &self,
        _: &ThreadId,
        _: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError> {
        Ok(None)
    }
    async fn scope(&self, _: &ThreadId) -> Result<String, LedgerError> {
        Ok(String::new())
    }
    async fn record(&self, _: &ThreadId, _: &SecretRequest) -> Result<(), LedgerError> {
        Ok(())
    }
}

fn service(store_dir: &Path) -> SecretRequests {
    let store = Arc::new(FileSecretStore::open(store_dir).unwrap());
    SecretRequests::new(store, Arc::new(NoRequests), None, system_clock()).unwrap()
}

async fn settle() {
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_delivered_file_goes_after_its_hour_without_a_sweep() {
    let data = tempfile::tempdir().unwrap();
    let service = service(&data.path().join("secrets"));
    let dir = service.ensure_turn_files_dir(&"thr_a".into()).unwrap();
    assert_eq!(dir, data.path().join("secret-files/thr_a"));
    let file = dir.join(A);
    std::fs::write(&file, b"v").unwrap();
    service.schedule_removal(file.clone());
    // The timer does not keep the service alive, and works after it is gone.
    drop(service);
    settle().await;
    tokio::time::advance(std::time::Duration::from_secs(3500)).await;
    settle().await;
    assert!(file.exists());
    tokio::time::advance(std::time::Duration::from_secs(101)).await;
    settle().await;
    assert!(!file.exists());
}

#[tokio::test(start_paused = true)]
async fn a_file_goes_soon_after_the_computer_wakes_up() {
    let data = tempfile::tempdir().unwrap();
    let secrets = data.path().join("secrets");
    let slept = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let (clock, system) = (slept.clone(), system_clock());
    let service = SecretRequests::new(
        Arc::new(FileSecretStore::open(&secrets).unwrap()),
        Arc::new(NoRequests),
        None,
        Arc::new(move || system() + clock.load(std::sync::atomic::Ordering::SeqCst)),
    )
    .unwrap();
    let dir = service.ensure_turn_files_dir(&"thr_a".into()).unwrap();
    let file = dir.join(A);
    std::fs::write(&file, b"v").unwrap();
    service.schedule_removal(file.clone());
    settle().await;
    // Asleep for eight hours: only the wall clock moved.
    slept.store(8 * SECRET_FILE_TTL_MS, std::sync::atomic::Ordering::SeqCst);
    tokio::time::advance(std::time::Duration::from_secs(61)).await;
    settle().await;
    assert!(!file.exists());
}

#[tokio::test(start_paused = true)]
async fn a_timer_leaves_a_newer_file_at_the_same_path() {
    let data = tempfile::tempdir().unwrap();
    let service = service(&data.path().join("secrets"));
    let file = service
        .ensure_turn_files_dir(&"thr_a".into())
        .unwrap()
        .join(A);
    std::fs::write(&file, b"old").unwrap();
    service.schedule_removal(file.clone());
    settle().await;
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(later)
        .unwrap();
    tokio::time::advance(std::time::Duration::from_secs(3601)).await;
    settle().await;
    assert!(file.exists());
}

#[tokio::test(start_paused = true)]
async fn files_an_earlier_process_left_get_timers_in_both_layouts() {
    let data = tempfile::tempdir().unwrap();
    let secrets = data.path().join("secrets");
    let new = data.path().join("secret-files/thr_a");
    let earlier = secrets.join("files");
    for dir in [&new, &earlier] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(A), b"v").unwrap();
    }
    let _service = service(&secrets);
    settle().await;
    assert!(new.join(A).exists() && earlier.join(A).exists());
    tokio::time::advance(std::time::Duration::from_secs(3601)).await;
    settle().await;
    assert!(!new.join(A).exists() && !earlier.join(A).exists());
}

#[test]
fn the_end_of_a_turn_empties_only_that_threads_folder_and_keeps_it() {
    let data = tempfile::tempdir().unwrap();
    let service = service(&data.path().join("secrets"));
    let one = service.ensure_turn_files_dir(&"thr_a".into()).unwrap();
    let two = service.ensure_turn_files_dir(&"thr_b".into()).unwrap();
    std::fs::write(one.join(A), b"v").unwrap();
    std::fs::write(one.join(format!("{B}.partial")), b"v").unwrap();
    std::fs::write(one.join("notes.txt"), b"not ours").unwrap();
    std::fs::write(two.join(B), b"v").unwrap();
    assert_eq!(service.cleanup_turn_files(&"thr_a".into()), 2);
    assert!(one.is_dir() && one.join("notes.txt").exists());
    assert!(!one.join(A).exists());
    assert!(two.join(B).exists());
    assert_eq!(service.cleanup_turn_files(&"thr_a".into()), 0);
    assert_eq!(service.cleanup_turn_files(&"thr_never".into()), 0);
}

#[test]
fn a_thread_id_never_leaves_the_folder_or_meets_another() {
    let data = tempfile::tempdir().unwrap();
    let service = service(&data.path().join("secrets"));
    let root = data.path().join("secret-files");
    let mut seen = std::collections::HashSet::new();
    for id in [
        "../../x", "a/b", "a\\b", "..", ".", "", "Thr_A", "thr_a", "c:x",
    ] {
        let dir = service.ensure_turn_files_dir(&id.into()).unwrap();
        assert_eq!(dir.parent(), Some(root.as_path()), "{id}");
        let folder = dir.file_name().unwrap().to_str().unwrap().to_lowercase();
        assert!(seen.insert(folder), "{id}");
    }
}

#[test]
fn a_store_folder_with_another_name_keeps_files_inside_itself() {
    let data = tempfile::tempdir().unwrap();
    let store = data.path().join("elsewhere");
    let dir = service(&store)
        .ensure_turn_files_dir(&"thr_a".into())
        .unwrap();
    assert_eq!(dir, store.join("secret-files/thr_a"));
}

#[test]
fn the_sweep_covers_every_thread_and_the_earlier_folder() {
    let data = tempfile::tempdir().unwrap();
    let secrets = data.path().join("secrets");
    let service = service(&secrets);
    let one = service.ensure_turn_files_dir(&"thr_a".into()).unwrap();
    let earlier = secrets.join("files");
    std::fs::create_dir_all(&earlier).unwrap();
    std::fs::write(one.join(A), b"v").unwrap();
    std::fs::write(earlier.join(B), b"v").unwrap();
    let files = TurnFiles::for_store(&secrets);
    let now = system_clock()();
    assert_eq!(files.sweep(now), 0);
    assert_eq!(files.sweep(now + SECRET_FILE_TTL_MS + 1000), 2);
    assert!(one.is_dir());
}

#[cfg(unix)]
#[test]
fn a_linked_folder_is_refused_and_never_followed() {
    let data = tempfile::tempdir().unwrap();
    let outside = data.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join(A), b"v").unwrap();
    let service = service(&data.path().join("secrets"));
    let root = data.path().join("secret-files");
    std::fs::create_dir(&root).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("thr_a")).unwrap();
    let error = service.ensure_turn_files_dir(&"thr_a".into()).unwrap_err();
    assert_eq!(error.reason, Reason::StoreFailed);
    assert_eq!(service.cleanup_turn_files(&"thr_a".into()), 0);
    let files = TurnFiles::for_store(&data.path().join("secrets"));
    assert_eq!(files.sweep(i64::MAX / 2), 0);
    assert!(outside.join(A).exists());
}
