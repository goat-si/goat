//! Download URLs for host files outside the workspace that the thread's own assistant and tool
//! output names ([crate::files::thread_refs]): a bot's `[📁 GEHI084](/…/GEHI084)` link lets the
//! Files viewer offer a download of `GEHI084/1강 필기.hwp`, which is neither media nor inside the
//! workspace, so [AssetService::mint_host_media_file] refuses it.
//!
//! Fail-closed rules on top of the reference: the sensitive-path policy (strict, as for media) and the
//! host data folder guard on the path as asked and as resolved, no `..` segment, no `.git` entry, no
//! network or device path, the resolved file inside the resolved referenced folder (a symlink never
//! leads out of it), a regular file opened without following links and pinned (Unix: device and
//! inode) so a swap between mint and serve is refused. It is served as `application/octet-stream`
//! under `nosniff`, so a browser never renders it as a page.

use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};

use goat2_contracts::mcp_app::AssetUrl;
use goat2_contracts::{LogEvent, ThreadId, TurnItemBody};

use crate::files::file_io::{self, CandidateHit, FileFailure, InternalGuard};
use crate::files::policy::{self, AccessPurpose, ThreadInternalScope};
use crate::files::{paths, thread_refs};

use super::host_media::HostMediaReject;
use super::{AssetError, AssetService, AssetSource, MAX_WORKSPACE_FILE};

/// The content type a thread-referenced file is served with.
pub(super) const THREAD_REFERENCED_MIME: &str = "application/octet-stream";
/// Log lines read, newest first, before the scan gives up.
const SCAN_MAX_LINES: usize = 20_000;
/// Text read from those lines before the scan gives up.
const SCAN_MAX_TEXT_BYTES: usize = 32 * 1024 * 1024;
const SCAN_PAGE: usize = 500;

fn strings_of<'a>(value: &'a serde_json::Value, out: &mut Vec<&'a str>) {
    match value {
        serde_json::Value::String(text) => out.push(text),
        serde_json::Value::Array(items) => items.iter().for_each(|item| strings_of(item, out)),
        serde_json::Value::Object(map) => map.values().for_each(|item| strings_of(item, out)),
        _ => {}
    }
}

fn blocked(
    path: &Path,
    guard: &InternalGuard,
    scope: Option<&ThreadInternalScope>,
) -> Option<FileFailure> {
    if policy::is_secret_path_strict(path)
        || policy::is_sensitive_path(path, AccessPurpose::ExternalDocumentRead)
    {
        return Some(FileFailure::SensitivePathBlocked);
    }
    if guard.is_blocked_resolved_for(path, AccessPurpose::ExternalDocumentRead, scope)
        || path
            .components()
            .any(|c| file_io::is_git_metadata_name(&c.as_os_str().to_string_lossy()))
        || file_io::is_network_path(path)
    {
        return Some(FileFailure::WorkspacePathOutsideRoot);
    }
    None
}

#[cfg(windows)]
fn inside(root: &Path, path: &Path) -> bool {
    super::host_media::path_within_windows_root(path, root)
}
#[cfg(not(windows))]
fn inside(root: &Path, path: &Path) -> bool {
    path.starts_with(root)
}

impl AssetService {
    /// The folders (or the path itself) among `roots` that the thread's own assistant and tool items
    /// name, read newest first within [SCAN_MAX_LINES] lines and [SCAN_MAX_TEXT_BYTES] of text. The
    /// person's own messages do not count.
    pub(crate) fn thread_referenced_roots(
        &self,
        thread_id: &ThreadId,
        roots: &[PathBuf],
        home: Option<&Path>,
    ) -> BTreeSet<PathBuf> {
        let mut found = BTreeSet::new();
        if roots.is_empty() {
            return found;
        }
        let Some(last) = self.store.last_seq(thread_id) else {
            return found;
        };
        let (mut before, mut lines_read, mut bytes_read) = (last.saturating_add(1), 0usize, 0usize);
        loop {
            let Ok((lines, more)) = self.store.read_page(thread_id, before, SCAN_PAGE) else {
                return found;
            };
            for line in lines.iter().rev() {
                lines_read += 1;
                let LogEvent::ItemCompleted(done) = &line.event else {
                    continue;
                };
                if matches!(done.item.body, TurnItemBody::UserMessage { .. }) {
                    continue;
                }
                let Ok(value) = serde_json::to_value(&done.item.body) else {
                    continue;
                };
                let mut texts = Vec::new();
                strings_of(&value, &mut texts);
                for text in texts {
                    bytes_read += text.len();
                    let mut rest: Vec<PathBuf> = roots
                        .iter()
                        .filter(|r| !found.contains(*r))
                        .cloned()
                        .collect();
                    while let Some(root) = thread_refs::referenced_root(text, &rest, home).cloned()
                    {
                        rest.retain(|r| r != &root);
                        found.insert(root);
                    }
                    if found.len() == roots.len() {
                        return found;
                    }
                }
                if lines_read >= SCAN_MAX_LINES || bytes_read >= SCAN_MAX_TEXT_BYTES {
                    return found;
                }
            }
            match lines.first() {
                Some(first) if more => before = first.seq,
                _ => return found,
            }
        }
    }

    /// Mints a download URL for an absolute host file the thread's own output names (or a file inside
    /// a folder it names). Every refusal is fail-closed; see the module docs.
    pub(crate) fn mint_thread_referenced_file(
        &self,
        requested: &str,
        thread_id: &ThreadId,
    ) -> Result<AssetUrl, FileFailure> {
        let home = paths::home_dir();
        let lexical = thread_refs::lexical_absolute(requested, home.as_deref())
            .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
        let guard = InternalGuard::new(self.internal_dir.as_deref())
            .map_err(|_| FileFailure::OperationFailed)?;
        let scope = self
            .store
            .card(thread_id)
            .map(|card| ThreadInternalScope::from_card(thread_id, Some(&card)));
        let Some(scope) = scope else {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        };
        match guard.hits_candidate_for(
            &lexical,
            None,
            AccessPurpose::ExternalDocumentRead,
            Some(&scope),
        ) {
            CandidateHit::Sensitive => return Err(FileFailure::SensitivePathBlocked),
            CandidateHit::Internal => return Err(FileFailure::WorkspacePathOutsideRoot),
            CandidateHit::None => {}
        }
        if let Some(failure) = blocked(&lexical, &guard, Some(&scope)) {
            return Err(failure);
        }
        let roots = thread_refs::candidate_roots(&lexical, home.as_deref());
        let referenced = self.thread_referenced_roots(thread_id, &roots, home.as_deref());
        if referenced.is_empty() {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        let canonical = std::fs::canonicalize(&lexical).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound
                && std::fs::symlink_metadata(&lexical).is_err()
            {
                FileFailure::DeletedOnDisk
            } else {
                FileFailure::WorkspacePathOutsideRoot
            }
        })?;
        #[cfg(windows)]
        let canonical = PathBuf::from(super::agent_files::strip_verbatim(
            &canonical.to_string_lossy(),
        ));
        if let Some(failure) = blocked(&canonical, &guard, Some(&scope)) {
            return Err(failure);
        }
        // The file as resolved stays inside a referenced folder as resolved: a link inside the
        // folder never reaches anything outside it.
        let contained = referenced.iter().any(|root| {
            std::fs::canonicalize(root).is_ok_and(|real_root| {
                #[cfg(windows)]
                let real_root = PathBuf::from(super::agent_files::strip_verbatim(
                    &real_root.to_string_lossy(),
                ));
                blocked(&real_root, &guard, Some(&scope)).is_none()
                    && inside(&real_root, &canonical)
            })
        });
        if !contained {
            return Err(FileFailure::ResolvedPathOutsideRoot);
        }
        let (file, len, source) =
            self.open_referenced(&canonical, None, thread_id, &guard, &scope)?;
        if len > MAX_WORKSPACE_FILE {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        let name = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        self.mint_opened(source, file, name, THREAD_REFERENCED_MIME.to_owned())
            .map_err(|_| FileFailure::OperationFailed)
    }

    fn open_referenced(
        &self,
        canonical: &Path,
        pinned: Option<(u64, u64)>,
        thread_id: &ThreadId,
        guard: &InternalGuard,
        scope: &ThreadInternalScope,
    ) -> Result<(File, u64, AssetSource), FileFailure> {
        let reject = |r: HostMediaReject| FileFailure::from(r);
        #[cfg(unix)]
        {
            let _ = (guard, scope);
            let (file, len, dev, ino) =
                super::host_media::open_canonical_no_follow(canonical, pinned).map_err(reject)?;
            Ok((
                file,
                len,
                AssetSource::ThreadReferencedFile {
                    canonical_path: canonical.to_path_buf(),
                    dev,
                    ino,
                    thread_id: thread_id.clone(),
                },
            ))
        }
        #[cfg(windows)]
        {
            let _ = pinned;
            let (file, len, path) = super::host_media::open_windows_handle_verified(
                canonical,
                None,
                Some((guard, Some(scope))),
            )
            .map_err(reject)?;
            Ok((
                file,
                len,
                AssetSource::ThreadReferencedFile {
                    canonical_path: path,
                    thread_id: thread_id.clone(),
                },
            ))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (canonical, pinned, thread_id, guard, scope, reject);
            Err(FileFailure::WorkspacePathOutsideRoot)
        }
    }

    /// Opens a minted [AssetSource::ThreadReferencedFile] again at serve time: the same policy
    /// checks, and on Unix the same device and inode, or nothing is served.
    pub(super) fn open_thread_referenced_file(
        &self,
        canonical_path: &Path,
        pinned: Option<(u64, u64)>,
        thread_id: &ThreadId,
    ) -> Result<(File, String), AssetError> {
        let guard =
            InternalGuard::new(self.internal_dir.as_deref()).map_err(|_| AssetError::Outside)?;
        let card = self.store.card(thread_id).ok_or(AssetError::NotFound)?;
        let scope = ThreadInternalScope::from_card(thread_id, Some(&card));
        if blocked(canonical_path, &guard, Some(&scope)).is_some() {
            return Err(AssetError::Outside);
        }
        let (file, len, _) = self
            .open_referenced(canonical_path, pinned, thread_id, &guard, &scope)
            .map_err(|failure| match failure {
                FileFailure::DeletedOnDisk => AssetError::NotFound,
                _ => AssetError::Outside,
            })?;
        if len > MAX_WORKSPACE_FILE {
            return Err(AssetError::TooLarge);
        }
        Ok((file, THREAD_REFERENCED_MIME.to_owned()))
    }
}
