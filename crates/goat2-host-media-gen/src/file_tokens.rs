//! Short-lived process-local capabilities for library files.
use goat2_contracts::{MediaKind, MediaLibraryItem};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileVariant {
    Full,
    Thumb,
}
#[derive(Clone)]
struct Entry {
    id: String,
    variant: FileVariant,
    expires: u64,
    issued: u64,
}
type Tokens = Arc<Mutex<HashMap<String, Entry>>>;
static STORES: OnceLock<Mutex<HashMap<PathBuf, Tokens>>> = OnceLock::new();
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}
#[derive(Clone)]
pub struct FileTokens(Tokens);
impl FileTokens {
    pub fn new(data_dir: &Path) -> Self {
        let path = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        let mut stores = STORES
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        Self(
            stores
                .entry(path)
                .or_insert_with(|| Arc::new(Mutex::new(HashMap::new())))
                .clone(),
        )
    }
    fn mint(&self, id: &str, variant: FileVariant, time: u64) -> String {
        let mut entries = self.0.lock().unwrap_or_else(|p| p.into_inner());
        entries.retain(|_, e| e.expires > time);
        while entries.len() >= 20000 {
            if let Some(key) = entries
                .iter()
                .min_by_key(|(_, e)| e.issued)
                .map(|(k, _)| k.clone())
            {
                entries.remove(&key);
            }
        }
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        entries.insert(
            token.clone(),
            Entry {
                id: id.to_owned(),
                variant,
                expires: time.saturating_add(3_600_000),
                issued: time,
            },
        );
        token
    }
    pub fn decorate(&self, item: &mut MediaLibraryItem) {
        let time = now();
        item.url = Some(format!(
            "/api/media-gen/file/{}",
            self.mint(&item.id, FileVariant::Full, time)
        ));
        item.thumb_url = (item.kind == MediaKind::Image).then(|| {
            format!(
                "/api/media-gen/file/{}",
                self.mint(&item.id, FileVariant::Thumb, time)
            )
        });
        item.urls_expire_at_ms = Some(time.saturating_add(3_600_000));
    }
    pub fn resolve(&self, token: &str) -> Option<(String, FileVariant)> {
        if token.len() != 64
            || !token
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        let mut entries = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let entry = entries.get(token)?.clone();
        if entry.expires <= now() {
            entries.remove(token);
            return None;
        }
        Some((entry.id, entry.variant))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capabilities_are_scoped_and_expire() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let tokens = FileTokens::new(first.path());
        let live = tokens.mint("ml_test", FileVariant::Full, now());
        assert_eq!(
            tokens.resolve(&live),
            Some(("ml_test".into(), FileVariant::Full))
        );
        assert!(FileTokens::new(second.path()).resolve(&live).is_none());
        let old = tokens.mint("ml_old", FileVariant::Thumb, 0);
        assert!(tokens.resolve(&old).is_none());
        assert!(tokens.resolve("bad").is_none());
    }
}
