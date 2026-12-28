//! The same picture kept twice in a thread is one file on disk under two names.

use std::os::unix::fs::{MetadataExt, PermissionsExt};

use super::tests::create_test_thread;
use super::*;

struct Kept {
    _dir: tempfile::TempDir,
    assets: AssetService,
    threads: PathBuf,
}

impl Kept {
    fn new(threads: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let store: Arc<dyn crate::store::ThreadStore> = Arc::new(store);
        for id in threads {
            create_test_thread(&*store, &ThreadId::new(*id), "pictures", "/tmp");
        }
        let threads = dir.path().join("threads");
        let assets = AssetService::new(threads.clone(), store, Some(dir.path().to_path_buf()));
        Self {
            _dir: dir,
            assets,
            threads,
        }
    }

    fn path(&self, thread: &str, blob: &BlobRef) -> PathBuf {
        self.threads.join(thread).join(&blob.path)
    }

    fn shot(&self, thread: &str, id: &str, bytes: &[u8]) -> PathBuf {
        let kept = self
            .assets
            .put_tool_output_image_blob(&ThreadId::new(thread), id, bytes);
        self.path(thread, &kept.unwrap().1)
    }

    fn read(&self, thread: &str, id: &str) -> Vec<u8> {
        self.assets
            .read_thread_blob(&ThreadId::new(thread), id)
            .unwrap()
            .0
    }
}

fn picture() -> Vec<u8> {
    app_icons::tests::make_test_png(32, 32)
}

fn inode(path: &Path) -> u64 {
    std::fs::symlink_metadata(path).unwrap().ino()
}

#[test]
fn a_repeated_picture_is_one_file_that_each_attachment_still_names() {
    let kept = Kept::new(&["t"]);
    let png = picture();
    let first = kept.shot("t", "one", &png);
    let second = kept.shot("t", "two", &png);
    let blob = kept
        .assets
        .put_thread_blob(&ThreadId::new("t"), "three", "image/png", &png)
        .unwrap();
    let third = kept.path("t", &blob);
    assert!(first != second && second != third);
    assert_eq!(inode(&first), inode(&second));
    assert_eq!(inode(&first), inode(&third));
    let mode = std::fs::metadata(&third).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    // One name going leaves the others whole.
    std::fs::remove_file(&first).unwrap();
    assert_eq!(kept.read("t", "two"), png);
    assert_eq!(kept.read("t", "three"), png);
}

#[test]
fn an_uploaded_picture_shares_the_file_the_thread_already_has() {
    let kept = Kept::new(&["t"]);
    let png = picture();
    let first = kept.shot("t", "one", &png);
    let uploaded = kept.threads.join("t/blobs/upload.png");
    std::fs::write(&uploaded, &png).unwrap();
    let blob = BlobRef {
        path: "blobs/upload.png".into(),
        size_bytes: png.len() as u64,
    };
    kept.assets
        .adopt_thread_blob(
            &ThreadId::new("t"),
            "upload",
            "image/png",
            &blob,
            &sha256_hex(&png),
        )
        .unwrap();
    assert_eq!(inode(&first), inode(&uploaded));
    assert_eq!(kept.read("t", "upload"), png);
    let names = std::fs::read_dir(kept.threads.join("t/blobs")).unwrap();
    assert_eq!(names.count(), 2, "no unfinished file is left behind");
}

#[test]
fn a_changed_file_other_types_and_other_threads_are_never_shared() {
    let kept = Kept::new(&["t", "other"]);
    let png = picture();
    let first = kept.shot("t", "one", &png);
    let elsewhere = kept.shot("other", "one", &png);
    assert_ne!(inode(&first), inode(&elsewhere));

    // The kept file no longer holds what the index says (same length, other bytes).
    let mut changed = png.clone();
    *changed.last_mut().unwrap() ^= 1;
    std::fs::write(&first, &changed).unwrap();
    let second = kept.shot("t", "two", &png);
    assert_ne!(inode(&first), inode(&second));
    assert_eq!(kept.read("t", "two"), png);

    let page = |id: &str| {
        let blob = kept
            .assets
            .put_thread_blob(&ThreadId::new("t"), id, "text/html", b"<p>hi</p>");
        kept.path("t", &blob.unwrap())
    };
    assert_ne!(inode(&page("page-one")), inode(&page("page-two")));
}
