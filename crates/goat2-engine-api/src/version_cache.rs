//! Short, successful CLI version answers only. Never memoize auth, server state or a failed probe.
use std::collections::{VecDeque, hash_map::RandomState};
use std::hash::{BuildHasher, Hash};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;
use tokio::sync::OnceCell;

#[derive(Clone, PartialEq, Eq)]
pub struct Executable {
    path: PathBuf,
    modified: SystemTime,
    size: u64,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl Executable {
    /// Only after the launcher's own PATH/shim resolution. Ambiguous names always probe.
    pub fn read(path: &Path) -> Option<Self> {
        if !path.is_absolute() {
            return None;
        }
        let path = path.canonicalize().ok()?;
        let meta = path.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        // A script can delegate to an independently upgraded CLI. Neither its mtime
        // nor its environment tells us which version will run. Only cache native images.
        let mut magic = [0; 4];
        std::fs::File::open(&path)
            .ok()?
            .read_exact(&mut magic)
            .ok()?;
        if magic != *b"\x7fELF"
            && !magic.starts_with(b"MZ")
            && !matches!(
                u32::from_be_bytes(magic),
                // Thin and universal Mach-O images, including swapped byte order.
                0xfeed_face
                    | 0xcefa_edfe
                    | 0xfeed_facf
                    | 0xcffa_edfe
                    | 0xcafe_babe
                    | 0xbeba_feca
                    | 0xcafe_babf
                    | 0xbfba_feca
            )
        {
            return None;
        }
        Some(Self {
            path,
            modified: meta.modified().ok()?,
            size: meta.len(),
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
            },
        })
    }
}

struct Entry<T> {
    binary: Executable,
    context: u64,
    result: Arc<OnceCell<T>>,
}

/// One cache per CLI grammar. Concurrent starts share the probe without holding a lock across I/O.
pub struct VersionCache<T>(Mutex<VecDeque<Entry<T>>>);

impl<T: Clone> VersionCache<T> {
    pub const fn empty() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    pub async fn probe<E: Clone>(
        &self,
        resolve: impl Fn() -> Option<PathBuf>,
        context: impl Hash,
        changed: E,
        probe: impl Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        static SALT: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        // A wrapper may dispatch by environment. Don't retain any environment values.
        let context = SALT.hash_one(context);
        let fingerprint = || resolve().as_deref().and_then(Executable::read);
        let Some(binary) = fingerprint() else {
            return probe.await;
        };
        let slot = {
            let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hit) = entries
                .iter()
                .find(|e| e.binary == binary && e.context == context)
            {
                hit.result.clone()
            } else {
                if entries.len() >= 32 {
                    entries.pop_front();
                }
                let result = Arc::new(OnceCell::new());
                entries.push_back(Entry {
                    binary: binary.clone(),
                    context,
                    result: result.clone(),
                });
                result
            }
        };
        // Reject a replacement during a probe before publishing the answer. Recheck
        // waiters too, since a concurrent update may have happened while they waited.
        let answer = slot
            .get_or_try_init(|| async {
                let value = probe.await?;
                if fingerprint().as_ref() == Some(&binary) {
                    Ok(value)
                } else {
                    Err(changed.clone())
                }
            })
            .await?;
        if fingerprint().as_ref() == Some(&binary) {
            Ok(answer.clone())
        } else {
            Err(changed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn replacement_during_probe_fails_closed_and_does_not_poison_the_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("binary");
        std::fs::write(&path, b"\x7fELFold").unwrap();
        let resolve = || Some(path.clone());
        let cache = VersionCache::empty();
        let changed = cache
            .probe(resolve, (), (), async {
                std::fs::write(&path, b"\x7fELFnew version").unwrap();
                Ok(1)
            })
            .await;
        assert_eq!(changed, Err(()));
        assert_eq!(cache.probe(resolve, (), (), async { Ok(2) }).await, Ok(2));
        assert_eq!(cache.probe(resolve, (), (), async { Ok(3) }).await, Ok(2));
        assert_eq!(cache.probe(resolve, 1, (), async { Ok(4) }).await, Ok(4));
    }
}
