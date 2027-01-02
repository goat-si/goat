//! Owner-authorized host media/preview asset minting & TOCTOU-safe serving
//! (`AssetSource::HostMediaFile`) and unified workspace/media asset dispatch
//! ([`AssetService::mint_workspace_asset`]).
//!
//! Security invariants:
//! - Enforces [`crate::files::policy::is_sensitive_path`] and thread-scoped [`InternalGuard`]
//!   BEFORE `canonicalize` (preventing existence/permission oracles) AND again on the canonical
//!   path.
//! - Rejects `text/html`, mismatched extensions, non-regular files, Windows DOS devices, and
//!   out-of-workspace UNC/network shares.
//! - Raster images, video, audio, and PDFs must match header magic bytes. SVGs must be valid UTF-8
//!   starting with `<svg` (capped at [`MAX_SVG_HOST_MEDIA_BYTES`]) and are served with
//!   `Content-Type: image/svg+xml`, `X-Content-Type-Options: nosniff`, and sandboxed `XML_CSP`.
//! - Unix opens walk the canonical parent from `/` with `O_DIRECTORY | O_NOFOLLOW`
//!   ([`crate::files::anchored::open_root`]) and open the leaf with `O_RDONLY | O_NOFOLLOW |
//!   O_NONBLOCK | O_CLOEXEC`, pinning `(dev, ino)` across mint and serve.
//! - Windows opens with `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS`, verifies
//!   `FILE_ATTRIBUTE_REPARSE_POINT == 0`, `GetFileType == FILE_TYPE_DISK`, and verifies
//!   `GetFinalPathNameByHandleW` matches the pinned canonical path and re-passes policy.

use std::fs::File;
use std::path::{Path, PathBuf};

use goat2_contracts::ThreadId;
use goat2_contracts::mcp_app::AssetUrl;

use crate::files::file_io::{self, CandidateHit, FileFailure, InternalGuard};
use crate::files::paths;
use crate::files::policy::{self, AccessPurpose, ThreadInternalScope};

use super::thread_folder_media::OtherThreads;
use super::{AssetError, AssetService, AssetSource};

mod open;
mod verify;

use open::is_network_path_within_root;
#[cfg(unix)]
pub(super) use open::open_canonical_no_follow;
#[cfg(windows)]
pub(crate) use open::open_windows_handle_verified;
pub(crate) use open::path_within_windows_root;
use verify::has_raw_parent_dir;
pub(super) use verify::{names_dos_device_segment, resolve_unicode_whitespace_fallback};
pub(crate) use verify::{verify_actual_file_len_allow_empty, verify_host_media_fd};

/// Maximum SVG file size served via `HostMediaFile` (10 MiB).
pub const MAX_SVG_HOST_MEDIA_BYTES: u64 = 10 * 1024 * 1024;

/// Returns `true` for absolute paths (`/`, `\\`, `\/`, `C:/`, `C:\`) or home-relative `~` paths.
pub fn is_absolute_or_home_media_path(raw: &str) -> bool {
    raw == "~"
        || raw.starts_with("~/")
        || raw.starts_with("~\\")
        || super::is_absolute_media_path(raw)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostMediaReject {
    Sensitive,
    Outside,
    NotFound,
    TooLarge,
    /// A media extension whose file is empty or whose bytes are not that media.
    Unsupported,
    /// An extension GOAT never serves as media (`.txt`, `.html`, `.hwp`): the same refusal as a
    /// path outside the workspace, so a thread-named download keeps its own reasons.
    NotMedia,
}

impl From<HostMediaReject> for FileFailure {
    fn from(reject: HostMediaReject) -> Self {
        match reject {
            HostMediaReject::Sensitive => FileFailure::SensitivePathBlocked,
            HostMediaReject::NotFound => FileFailure::DeletedOnDisk,
            HostMediaReject::Outside | HostMediaReject::NotMedia => {
                FileFailure::WorkspacePathOutsideRoot
            }
            // Only reached for a file that passed every path policy check, so naming why it
            // cannot show reveals nothing a refused path would hide (#6025).
            HostMediaReject::TooLarge => FileFailure::TooLarge,
            HostMediaReject::Unsupported => FileFailure::UnsupportedMedia,
        }
    }
}

impl From<HostMediaReject> for AssetError {
    fn from(reject: HostMediaReject) -> Self {
        match reject {
            HostMediaReject::NotFound => AssetError::NotFound,
            HostMediaReject::TooLarge => AssetError::TooLarge,
            HostMediaReject::Unsupported | HostMediaReject::NotMedia => AssetError::UnsupportedType,
            HostMediaReject::Sensitive | HostMediaReject::Outside => AssetError::Outside,
        }
    }
}

impl AssetService {
    pub(super) fn thread_internal_scope(
        &self,
        thread_id: Option<&ThreadId>,
    ) -> Option<ThreadInternalScope> {
        let tid = thread_id?;
        let card = self.store.card(tid)?;
        Some(ThreadInternalScope::from_card(tid, Some(&card)))
    }

    /// Resolves and opens an owner-authorized local media/document file for minting, returning the
    /// pinned [`AssetSource::HostMediaFile`] and its open file handle.
    pub(crate) fn prepare_host_media_source(
        &self,
        cwd: &str,
        requested: &str,
        thread_id: Option<&ThreadId>,
    ) -> Result<(AssetSource, File, String, String), HostMediaReject> {
        let trimmed = requested.trim();
        if trimmed.is_empty()
            || trimmed.chars().any(char::is_control)
            || has_raw_parent_dir(trimmed)
        {
            return Err(HostMediaReject::Outside);
        }
        let mut candidate =
            if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
                paths::expand_home(trimmed)
            } else {
                PathBuf::from(trimmed)
            };
        if !candidate.is_absolute() || names_dos_device_segment(&candidate) {
            return Err(HostMediaReject::Outside);
        }
        let mut allowed_network_root: Option<PathBuf> = None;
        if file_io::is_network_path(&candidate) {
            let root = paths::normalize_root(cwd).map_err(|_| HostMediaReject::Outside)?;
            let normalized = paths::lexical(&candidate);
            if !normalized.starts_with(&root) {
                return Err(HostMediaReject::Outside);
            }
            candidate = normalized;
            allowed_network_root = Some(root);
        }

        let guard = InternalGuard::new(self.internal_dir.as_deref())
            .map_err(|_| HostMediaReject::Outside)?;
        let scope = self.thread_internal_scope(thread_id);

        // Pre-canonicalize policy check (zero existence oracle for sensitive or host-secret paths).
        match guard.hits_candidate_for(
            &candidate,
            allowed_network_root.as_deref(),
            AccessPurpose::MediaAsset,
            scope.as_ref(),
        ) {
            CandidateHit::Sensitive => return Err(HostMediaReject::Sensitive),
            CandidateHit::Internal => return Err(HostMediaReject::Outside),
            CandidateHit::None => {}
        }

        // macOS screenshot Unicode whitespace fallback (only after pre-canonicalize check passes).
        if let Some(fallback) = resolve_unicode_whitespace_fallback(&candidate) {
            match guard.hits_candidate_for(
                &fallback,
                allowed_network_root.as_deref(),
                AccessPurpose::MediaAsset,
                scope.as_ref(),
            ) {
                CandidateHit::Sensitive => return Err(HostMediaReject::Sensitive),
                CandidateHit::Internal => return Err(HostMediaReject::Outside),
                CandidateHit::None => candidate = fallback,
            }
        }

        let canonical_raw = std::fs::canonicalize(&candidate).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => HostMediaReject::NotFound,
            _ => HostMediaReject::Outside,
        })?;
        let canonical_path = if cfg!(windows) {
            PathBuf::from(super::agent_files::strip_verbatim(
                &canonical_raw.to_string_lossy(),
            ))
        } else {
            canonical_raw
        };

        if policy::is_sensitive_path(&canonical_path, AccessPurpose::MediaAsset) {
            return Err(HostMediaReject::Sensitive);
        }
        if guard.is_blocked_resolved_for(&canonical_path, AccessPurpose::MediaAsset, scope.as_ref())
        {
            return Err(HostMediaReject::Outside);
        }
        if !is_network_path_within_root(&canonical_path, allowed_network_root.as_deref()) {
            return Err(HostMediaReject::Outside);
        }

        self.open_and_verify_host_media(
            canonical_path,
            thread_id,
            allowed_network_root,
            &guard,
            scope.as_ref(),
        )
    }

    /// Re-opens a pinned [`AssetSource::HostMediaFile`] at serve time with full TOCTOU and policy
    /// verification.
    pub(super) fn open_host_media_file(
        &self,
        canonical_path: &Path,
        #[cfg(unix)] pinned_dev: u64,
        #[cfg(unix)] pinned_ino: u64,
        expected_mime: &str,
        thread_id: Option<&ThreadId>,
        allowed_network_root: Option<&Path>,
    ) -> Result<(File, String, u64), AssetError> {
        let guard =
            InternalGuard::new(self.internal_dir.as_deref()).map_err(|_| AssetError::Outside)?;
        let scope = self.thread_internal_scope(thread_id);
        if policy::is_sensitive_path(canonical_path, AccessPurpose::MediaAsset)
            || guard.is_blocked_resolved_for(
                canonical_path,
                AccessPurpose::MediaAsset,
                scope.as_ref(),
            )
        {
            return Err(AssetError::Outside);
        }
        if !is_network_path_within_root(canonical_path, allowed_network_root) {
            return Err(AssetError::Outside);
        }

        #[cfg(unix)]
        let (mut file, file_len, _, _) =
            open_canonical_no_follow(canonical_path, Some((pinned_dev, pinned_ino)))?;
        #[cfg(windows)]
        let (mut file, file_len, _) = open_windows_handle_verified(
            canonical_path,
            allowed_network_root,
            Some((&guard, scope.as_ref())),
        )?;
        #[cfg(not(any(unix, windows)))]
        let (mut file, file_len) = {
            let file = File::open(canonical_path).map_err(|_| AssetError::NotFound)?;
            let meta = file.metadata().map_err(|_| AssetError::NotFound)?;
            if !meta.is_file() {
                return Err(AssetError::Outside);
            }
            (file, meta.len())
        };

        let verified = verify_host_media_fd(&mut file, canonical_path, file_len)?;
        if verified.mime != expected_mime {
            return Err(AssetError::Outside);
        }
        Ok((file, verified.mime.to_owned(), verified.actual_len))
    }

    /// Mints a capability URL for an owner-authorized local media/document file.
    pub fn mint_host_media_file(
        &self,
        cwd: &str,
        requested: &str,
        thread_id: Option<&ThreadId>,
    ) -> Result<AssetUrl, FileFailure> {
        let (source, file, name, mime) = self
            .prepare_host_media_source(cwd, requested, thread_id)
            .map_err(FileFailure::from)?;
        self.mint_opened(source, file, name, mime)
            .map_err(|_| FileFailure::OperationFailed)
    }

    /// Unified `workspace_asset_url` dispatcher shared by local WS (`goat2-host-ws`) and remote
    /// peer panel (`goat2-host-core`):
    /// 1. Absolute or `~/` paths try thread-owned media (`blobs/`, Antigravity `brain/`) first,
    ///    then media another live thread keeps (thread_folder_media.rs), then fall back to
    ///    owner-authorized `HostMediaFile` (secret-guarded, magic-byte checked).
    /// 2. Workspace-relative paths resolve inside `cwd` (`WorkspaceFile`); if a non-`.git`
    ///    workspace symlink resolves outside `cwd` to a valid non-secret media file, falls back to
    ///    `HostMediaFile` so symlinked dot-folders (e.g. `.gestalt/shot.png`) render seamlessly.
    pub fn mint_workspace_asset(
        &self,
        cwd: &str,
        relative_path: &str,
        thread_id: Option<&ThreadId>,
    ) -> Result<AssetUrl, FileFailure> {
        self.mint_workspace_asset_for(cwd, relative_path, thread_id, OtherThreads::Any)
    }

    /// [Self::mint_workspace_asset] for a paired machine: another thread's file also has to be named
    /// in `thread_id`'s own assistant or tool output.
    pub fn mint_peer_workspace_asset(
        &self,
        cwd: &str,
        relative_path: &str,
        thread_id: &ThreadId,
    ) -> Result<AssetUrl, FileFailure> {
        self.mint_workspace_asset_for(cwd, relative_path, Some(thread_id), OtherThreads::Named)
    }

    fn mint_workspace_asset_for(
        &self,
        cwd: &str,
        relative_path: &str,
        thread_id: Option<&ThreadId>,
        others: OtherThreads,
    ) -> Result<AssetUrl, FileFailure> {
        if is_absolute_or_home_media_path(relative_path) {
            if let Some(tid) = thread_id
                && super::is_absolute_media_path(relative_path)
                && let Ok(url) = self.mint_thread_media_file(tid, relative_path)
            {
                return Ok(url);
            }
            if let Some(tid) = thread_id
                && let Some(url) = self.mint_other_thread_media(tid, relative_path, others)
            {
                return Ok(url);
            }
            return match (
                self.mint_host_media_file(cwd, relative_path, thread_id),
                thread_id,
            ) {
                // Not media (or not allowed as media): a file the thread's own output names may
                // still be offered as a download, under stricter rules (thread_referenced.rs).
                // When it is not, the media refusal stands, so the person sees why it failed.
                (
                    Err(
                        failure @ (FileFailure::WorkspacePathOutsideRoot
                        | FileFailure::TooLarge
                        | FileFailure::UnsupportedMedia),
                    ),
                    Some(tid),
                ) => match self.mint_thread_referenced_file(relative_path, tid) {
                    Ok(url) => Ok(url),
                    Err(FileFailure::SensitivePathBlocked) => {
                        Err(FileFailure::SensitivePathBlocked)
                    }
                    Err(_) => Err(failure),
                },
                (other, _) => other,
            };
        }
        match file_io::resolve_asset_file(cwd, relative_path, self.internal_dir.as_deref()) {
            Ok(_) => self
                .mint(AssetSource::WorkspaceFile {
                    cwd: cwd.to_owned(),
                    relative_path: relative_path.to_owned(),
                })
                .map_err(|_| FileFailure::OperationFailed),
            Err(FileFailure::ResolvedPathOutsideRoot) => {
                // Workspace-relative symlink escaping `cwd`: if it is not inside `.git` and
                // points to a valid non-secret media/preview file, mint via `HostMediaFile`.
                if let Ok(root) = paths::normalize_root(cwd)
                    && let Some((absolute, _)) = paths::resolve_within_root(&root, relative_path)
                    && !policy::is_sensitive_path(&absolute, AccessPurpose::MediaAsset)
                    && let Some(abs_str) = absolute.to_str()
                {
                    match self.mint_host_media_file(cwd, abs_str, thread_id) {
                        Ok(url) => return Ok(url),
                        Err(FileFailure::SensitivePathBlocked) => {
                            return Err(FileFailure::SensitivePathBlocked);
                        }
                        Err(_) => {}
                    }
                }
                Err(FileFailure::ResolvedPathOutsideRoot)
            }
            // The file is in GOAT's own data folder, below `cwd`.
            Err(failure @ FileFailure::WorkspacePathOutsideRoot) => thread_id
                .and_then(|tid| self.mint_shortened_thread_media(tid, cwd, relative_path, others))
                .ok_or(failure),
            Err(failure) => Err(failure),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{super::MAX_WORKSPACE_FILE, *};
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{
        EngineConfig, EngineDriver, EngineRef, FollowUpMode, ThreadCreated, ThreadKind,
    };
    use std::sync::Arc;

    const VALID_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89";
    const VALID_SVG: &[u8] =
        b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\"></svg>";

    fn make_service(base: &Path) -> (Arc<LaneAStore>, AssetService, ThreadId) {
        let internal = base.join("goat2-data");
        std::fs::create_dir_all(&internal).unwrap();
        let (store, _) = LaneAStore::open(&internal).unwrap();
        let store = Arc::new(store);
        let tid = ThreadId::new("thr-host-media");
        let engine: EngineConfig = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "antigravity-test",
            "modelSelection": {"instanceId": "antigravity-test", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": base.join("repo").to_str().unwrap()
        }))
        .unwrap();
        store
            .create(
                &tid,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "test".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: Some(EngineRef {
                        driver: EngineDriver::Antigravity,
                        id: "01234567-89ab-cdef-0123-456789abcdef".into(),
                    }),
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        let assets = AssetService::new(internal.join("threads"), store.clone(), Some(internal));
        (store, assets, tid)
    }

    #[test]
    fn host_media_serves_dot_folders_external_workspaces_svg_pdf_and_unicode_screenshots() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let repo = base.join("repo");
        let gestalt = base.join(".gestalt");
        let iosforge = base.join("iosforge");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&gestalt).unwrap();
        std::fs::create_dir_all(&iosforge).unwrap();

        let gestalt_png = gestalt.join("diagram.png");
        let iosforge_png = iosforge.join("stitched-sheet.png");
        let diagram_svg = gestalt.join("arch.svg");
        let spec_pdf = iosforge.join("spec.pdf");
        let mac_shot = iosforge.join("Screenshot 2026-12-11 at 12.00.00\u{202F}AM.png");
        std::fs::write(&gestalt_png, VALID_PNG).unwrap();
        std::fs::write(&iosforge_png, VALID_PNG).unwrap();
        std::fs::write(&diagram_svg, VALID_SVG).unwrap();
        std::fs::write(&spec_pdf, b"%PDF-1.7\n%ok\n").unwrap();
        std::fs::write(&mac_shot, VALID_PNG).unwrap();

        // Workspace-relative symlink into external `.gestalt` folder.
        std::os::unix::fs::symlink(&gestalt, repo.join(".gestalt")).unwrap();

        let (_store, assets, tid) = make_service(&base);
        let cwd = repo.to_str().unwrap();

        for (req, expected_ct) in [
            (gestalt_png.to_str().unwrap(), "image/png"),
            (iosforge_png.to_str().unwrap(), "image/png"),
            (diagram_svg.to_str().unwrap(), "image/svg+xml"),
            (spec_pdf.to_str().unwrap(), "application/pdf"),
            (".gestalt/diagram.png", "image/png"),
            // ASCII space query resolves macOS U+202F screenshot filename automatically.
            (
                iosforge
                    .join("Screenshot 2026-12-11 at 12.00.00 AM.png")
                    .to_str()
                    .unwrap(),
                "image/png",
            ),
        ] {
            let url = assets
                .mint_workspace_asset(cwd, req, Some(&tid))
                .unwrap_or_else(|e| panic!("failed to mint {req}: {e:?}"));
            let token = url.relative_url.split('/').nth(3).unwrap();
            let served = assets.serve(token).unwrap();
            assert_eq!(served.content_type, expected_ct, "{req}");
        }

        // Revision-keyed token reuse: second mint of unchanged file reuses the same token;
        // modifying the file mints a new token!
        let u1 = assets
            .mint_workspace_asset(cwd, iosforge_png.to_str().unwrap(), Some(&tid))
            .unwrap();
        let u2 = assets
            .mint_workspace_asset(cwd, iosforge_png.to_str().unwrap(), Some(&tid))
            .unwrap();
        assert_eq!(u1.relative_url, u2.relative_url);

        let mut updated_png = VALID_PNG.to_vec();
        updated_png.extend_from_slice(b"extra");
        std::fs::write(&iosforge_png, &updated_png).unwrap();
        let u3 = assets
            .mint_workspace_asset(cwd, iosforge_png.to_str().unwrap(), Some(&tid))
            .unwrap();
        assert_ne!(u1.relative_url, u3.relative_url);
    }

    #[test]
    fn host_media_blocks_secrets_fake_media_and_toctou_inode_swaps() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let repo = base.join("repo");
        let ssh_dir = base.join(".ssh");
        let external = base.join("external");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&ssh_dir).unwrap();
        std::fs::create_dir_all(&external).unwrap();

        // Even if a secret file has PNG magic bytes, SensitivePathPolicy MUST block it.
        let ssh_key = ssh_dir.join("id_ed25519.png");
        let env_file = external.join(".env.png");
        let fake_png = external.join("fake.png");
        let html_file = external.join("evil.html");
        let real_png = external.join("ok.png");
        std::fs::write(&ssh_key, VALID_PNG).unwrap();
        std::fs::write(&env_file, VALID_PNG).unwrap();
        std::fs::write(&fake_png, b"<html><script>alert(1)</script></html>").unwrap();
        std::fs::write(&html_file, b"<html>hi</html>").unwrap();
        std::fs::write(&real_png, VALID_PNG).unwrap();

        // Symlink inside repo targeting `.ssh` secret.
        let link_to_ssh = repo.join("innocent.png");
        std::os::unix::fs::symlink(&ssh_key, &link_to_ssh).unwrap();

        let (_store, assets, tid) = make_service(&base);
        let cwd = repo.to_str().unwrap();

        for secret_req in [
            ssh_key.to_str().unwrap(),
            ssh_dir.join("missing.png").to_str().unwrap(),
            env_file.to_str().unwrap(),
            "innocent.png",
            "/etc/shadow",
        ] {
            assert_eq!(
                assets
                    .mint_workspace_asset(cwd, secret_req, Some(&tid))
                    .unwrap_err(),
                FileFailure::SensitivePathBlocked,
                "secret must be blocked: {secret_req}"
            );
        }

        // Host internal secrets (`card.json`, `secrets/`) must be blocked.
        let internal_card = base.join("goat2-data/threads/thr-host-media/card.json");
        assert!(
            assets
                .mint_workspace_asset(cwd, internal_card.to_str().unwrap(), Some(&tid))
                .is_err()
        );

        // Fake PNG and HTML must be refused.
        assert!(
            assets
                .mint_workspace_asset(cwd, fake_png.to_str().unwrap(), Some(&tid))
                .is_err()
        );
        assert!(
            assets
                .mint_workspace_asset(cwd, html_file.to_str().unwrap(), Some(&tid))
                .is_err()
        );

        // TOCTOU inode swap: mint `real_png`, then atomically replace it with a different file
        // (different inode) — serve MUST fail with NotFound!
        let minted = assets
            .mint_workspace_asset(cwd, real_png.to_str().unwrap(), Some(&tid))
            .unwrap();
        let token = minted.relative_url.split('/').nth(3).unwrap();
        assert!(assets.serve(token).is_ok());

        let replacement = external.join("replacement.png");
        std::fs::write(&replacement, VALID_PNG).unwrap();
        std::fs::rename(&replacement, &real_png).unwrap();
        assert_eq!(assets.serve(token).unwrap_err(), AssetError::NotFound);
    }

    /// #6025: a local image that cannot show names why on the wire (`reason` = [FileFailure::tag]),
    /// so a missing file, a GOAT-internal path, an empty or mislabeled file and an oversized one
    /// read differently in the chat instead of all saying the path is restricted.
    #[test]
    fn host_media_refusals_name_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let repo = base.join("repo");
        let external = base.join("external");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&external).unwrap();
        let html_as_png = external.join("page.png");
        let empty_png = external.join("empty.png");
        let huge_png = external.join("huge.png");
        let plain_text = external.join("notes.txt");
        std::fs::write(&html_as_png, b"<html><body>not an image</body></html>").unwrap();
        std::fs::write(&empty_png, b"").unwrap();
        std::fs::write(&huge_png, VALID_PNG).unwrap();
        // Sparse: one byte over the limit without writing 64 MiB.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&huge_png)
            .unwrap()
            .set_len(MAX_WORKSPACE_FILE + 1)
            .unwrap();
        std::fs::write(&plain_text, b"hello\n").unwrap();

        let (_store, assets, tid) = make_service(&base);
        let cwd = repo.to_str().unwrap();
        let internal_card = base.join("goat2-data/threads/thr-host-media/card.json");
        let cases = [
            (external.join("missing.png"), "deleted_on_disk"),
            (internal_card, "workspace_path_outside_root"),
            (html_as_png, "unsupported_media"),
            (empty_png, "unsupported_media"),
            // Not a media extension: the refusal a thread-named download also keeps.
            (plain_text, "workspace_path_outside_root"),
            (huge_png, "too_large"),
        ];
        for (path, want) in &cases {
            let req = path.to_str().unwrap();
            let workspace = assets
                .mint_workspace_asset(cwd, req, Some(&tid))
                .expect_err(req);
            assert_eq!(workspace.tag(), *want, "mint_workspace_asset {req}");
            let media = assets
                .mint_host_media_file(cwd, req, Some(&tid))
                .expect_err(req);
            assert_eq!(media.tag(), *want, "mint_host_media_file {req}");
            assert_eq!(
                workspace.to_command_error().reason,
                *want,
                "wire reason {req}"
            );
        }
    }
}

#[cfg(test)]
mod windows_path_tests {
    use super::path_within_windows_root;
    use std::path::Path;

    #[test]
    fn windows_root_boundary_and_verbatim_prefix_matching() {
        assert!(path_within_windows_root(
            Path::new(r"\\server\share\docs\shot.png"),
            Path::new(r"\\?\UNC\server\share"),
        ));
        assert!(path_within_windows_root(
            Path::new(r"\\?\UNC\SERVER\Share\docs\shot.png"),
            Path::new(r"\\server\share\"),
        ));
        assert!(path_within_windows_root(
            Path::new(r"\\server\share"),
            Path::new(r"\\?\UNC\server\share"),
        ));
        // Component boundary: `\\server\share` MUST NOT match `\\server\share2\secret.png`!
        assert!(!path_within_windows_root(
            Path::new(r"\\server\share2\secret.png"),
            Path::new(r"\\server\share"),
        ));
        assert!(!path_within_windows_root(
            Path::new(r"\\?\UNC\server\share2\secret.png"),
            Path::new(r"\\?\UNC\server\share"),
        ));
        assert!(path_within_windows_root(
            Path::new(r"C:\Repo\img.png"),
            Path::new(r"\\?\c:\repo"),
        ));
        assert!(!path_within_windows_root(
            Path::new(r"C:\Repo2\img.png"),
            Path::new(r"\\?\c:\repo"),
        ));
    }
}
