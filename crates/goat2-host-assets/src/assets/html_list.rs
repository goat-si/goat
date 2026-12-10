//! v1 HtmlRender.list: inspect this thread's saved HTML files, in attachment-id order.
use super::{AssetError, AssetService, thread_folder, valid_blob_name};
use goat2_contracts::ThreadId;
use serde_json::{Value, json};

impl AssetService {
    pub fn list_html(
        &self,
        thread: &ThreadId,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<Value, AssetError> {
        let index_path = self.index_path(thread)?;
        let index = {
            let _guard = self.index_lock.lock().map_err(|_| AssetError::Storage)?;
            Self::read_index(&index_path)?
        };
        let dir = thread_folder(&self.threads_dir, thread)
            .ok_or(AssetError::InvalidId)?
            .join("blobs");
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(json!({"pages": [], "nextCursor": null}));
            }
            _ => return Err(AssetError::Storage),
        }
        let mut entries: Vec<_> = index
            .attachments
            .into_iter()
            .filter(|(id, entry)| {
                id.strip_prefix("html-").is_some_and(|suffix| {
                    suffix.len() == 16
                        && suffix
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                }) && entry.mime == "text/html"
                    && cursor.is_none_or(|c| id.as_str() > c)
            })
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let mut pages = Vec::new();
        for (id, entry) in entries {
            let Some(name) = entry
                .blob
                .path
                .strip_prefix("blobs/")
                .filter(|n| valid_blob_name(n))
            else {
                continue;
            };
            let path = dir.join(name);
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() => meta,
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(AssetError::Storage),
            };
            let modified = meta.modified().ok().map(|t| {
                chrono::DateTime::<chrono::Utc>::from(t)
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            });
            pages.push(json!({"attachmentId": id, "path": path, "sizeBytes": meta.len(), "modifiedAt": modified}));
        }
        let next = (pages.len() > limit).then(|| pages[limit - 1]["attachmentId"].clone());
        pages.truncate(limit);
        Ok(json!({"pages": pages, "nextCursor": next}))
    }
}
