//! Files the host streams to a client in pieces, which can be closed while a stream still has them.
//!
//! A response holds its file for as long as the client takes: a paused video keeps it open. Windows
//! cannot move or remove a folder while a file in it is open, so deleting a thread first ends the
//! streams of the files in its folder ([end_for_thread], #7234). The client sees its download stop.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

type Slot = Mutex<Option<File>>;

/// The files being streamed that have a path, by their real path.
static STREAMED: Mutex<Vec<(PathBuf, Weak<Slot>)>> = Mutex::new(Vec::new());

/// An open file whose reads run on the blocking pool, until [end_under] closes it.
#[derive(Clone)]
pub struct StreamedFile(Arc<Slot>);

impl StreamedFile {
    /// `path`: the file, or a folder it is in. Without one, or on systems that can delete an open
    /// file, nothing ends the stream early.
    pub fn new(file: File, path: Option<&Path>) -> Self {
        let slot = Arc::new(Mutex::new(Some(file)));
        if (cfg!(windows) || cfg!(test))
            && let Some(path) = path.and_then(|path| std::fs::canonicalize(path).ok())
        {
            let mut streamed = STREAMED.lock().unwrap_or_else(PoisonError::into_inner);
            streamed.retain(|(_, slot)| slot.strong_count() > 0);
            streamed.push((path, Arc::downgrade(&slot)));
        }
        Self(slot)
    }

    /// Runs one short operation on the file; an error once the stream was ended.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut File) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let slot = Arc::clone(&self.0);
        tokio::task::spawn_blocking(move || {
            match slot.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
                Some(file) => work(file),
                None => Err(io::Error::other("the file's thread was deleted")),
            }
        })
        .await
        .map_err(io::Error::other)?
    }
}

/// Before thread `id` is deleted: ends the streams of its files where an open file would keep the
/// folder there (Windows). Elsewhere they go on.
pub fn end_for_thread(data_dir: &Path, id: &str) {
    if cfg!(windows) {
        end_under(&data_dir.join("threads").join(id));
    }
}

/// Closes every streamed file at or below `folder`; a read that is running ends first.
fn end_under(folder: &Path) {
    let Ok(folder) = std::fs::canonicalize(folder) else {
        return;
    };
    let ended: Vec<_> = {
        let mut streamed = STREAMED.lock().unwrap_or_else(PoisonError::into_inner);
        let ended = streamed.extract_if(.., |(path, _)| path.starts_with(&folder));
        ended.filter_map(|(_, slot)| slot.upgrade()).collect()
    };
    for slot in ended {
        slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    fn read_two(file: &mut File) -> io::Result<[u8; 2]> {
        let mut two = [0; 2];
        file.read_exact(&mut two).map(|()| two)
    }

    /// The streams in the folder end and let go of their files, so the folder can be moved away on
    /// Windows too; a file elsewhere, also in a folder whose name only starts the same, goes on.
    #[tokio::test]
    async fn ending_a_folder_closes_its_files_and_no_others() {
        let root = tempfile::tempdir().unwrap();
        let open = |folder: &str| {
            let blobs = root.path().join(folder).join("blobs");
            std::fs::create_dir_all(&blobs).unwrap();
            let path = blobs.join("clip.mp4");
            std::fs::write(&path, b"abcdef").unwrap();
            StreamedFile::new(File::open(&path).unwrap(), Some(&path))
        };
        let (doomed, kept) = (open("thr_1"), open("thr_10"));
        assert_eq!(&doomed.run(read_two).await.unwrap(), b"ab");
        assert_eq!(&kept.run(read_two).await.unwrap(), b"ab");
        end_under(&root.path().join("thr_1"));
        std::fs::rename(root.path().join("thr_1"), root.path().join("gone")).unwrap();
        assert!(doomed.run(read_two).await.is_err(), "the stream went on");
        assert_eq!(&kept.run(read_two).await.unwrap(), b"cd");
    }
}
