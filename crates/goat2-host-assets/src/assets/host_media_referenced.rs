//! Thread-referenced media asset minting for workspaceless peer threads (#6968) and the shared
//! TOCTOU-safe `HostMediaFile` opener/verifier.

use std::fs::File;
use std::path::PathBuf;

use goat2_contracts::ThreadId;
use goat2_contracts::mcp_app::AssetUrl;

use crate::files::file_io::{self, CandidateHit, FileFailure, InternalGuard};
use crate::files::paths;
use crate::files::policy::{self, AccessPurpose, ThreadInternalScope};

#[cfg(unix)]
use super::host_media::open_canonical_no_follow;
#[cfg(windows)]
use super::host_media::open_windows_handle_verified;
use super::host_media::{
    HostMediaReject, names_dos_device_segment, path_within_windows_root,
    resolve_unicode_whitespace_fallback, verify_host_media_fd,
};
use super::thread_folder_media::OtherThreads;
use super::{AssetService, AssetSource};

impl AssetService {
    pub(super) fn open_and_verify_host_media(
        &self,
        canonical_path: PathBuf,
        thread_id: Option<&ThreadId>,
        allowed_network_root: Option<PathBuf>,
        guard: &InternalGuard,
        scope: Option<&ThreadInternalScope>,
    ) -> Result<(AssetSource, File, String, String), HostMediaReject> {
        #[cfg(not(windows))]
        let _ = (guard, scope);
        #[cfg(unix)]
        let (mut file, file_len, dev, ino) = open_canonical_no_follow(&canonical_path, None)?;
        #[cfg(windows)]
        let (mut file, file_len, canonical_path) = open_windows_handle_verified(
            &canonical_path,
            allowed_network_root.as_deref(),
            Some((guard, scope)),
        )?;
        #[cfg(not(any(unix, windows)))]
        let (mut file, file_len) = {
            let file = File::open(&canonical_path).map_err(|_| HostMediaReject::Outside)?;
            let meta = file.metadata().map_err(|_| HostMediaReject::Outside)?;
            if !meta.is_file() {
                return Err(HostMediaReject::Outside);
            }
            (file, meta.len())
        };

        let verified = verify_host_media_fd(&mut file, &canonical_path, file_len)?;
        let mime = verified.mime;
        let name = canonical_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_owned();
        let source = AssetSource::HostMediaFile {
            canonical_path,
            #[cfg(unix)]
            dev,
            #[cfg(unix)]
            ino,
            mime: mime.to_owned(),
            thread_id: thread_id.cloned(),
            allowed_network_root,
        };
        Ok((source, file, name, mime.to_owned()))
    }

    /// Mints a media capability URL for an absolute or `~/` host media file explicitly named in
    /// `thread_id`'s own assistant or tool output (or inside a folder it named), without requiring
    /// the thread to have a workspace root.
    ///
    /// Used for peer `ui_asset_open` on workspaceless Bot/Worker threads (#6968): enforces
    /// thread-reference verification (reusing #5286 `thread_refs` / `thread_referenced_roots`)
    /// alongside all `HostMediaFile` / `ThreadMediaFile` secret-path, `.git`, network-path,
    /// symlink-containment, TOCTOU, size, and magic-byte media checks.
    pub fn mint_thread_referenced_media_file(
        &self,
        requested: &str,
        thread_id: &ThreadId,
    ) -> Result<AssetUrl, FileFailure> {
        let home = paths::home_dir();
        let lexical = crate::files::thread_refs::lexical_absolute(requested, home.as_deref())
            .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
        if names_dos_device_segment(&lexical)
            || file_io::is_network_path(&lexical)
            || lexical
                .components()
                .any(|c| file_io::is_git_metadata_name(&c.as_os_str().to_string_lossy()))
        {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }

        // Purely lexical sensitive-path check first (zero existence oracle, before any disk I/O).
        if policy::is_sensitive_path(&lexical, AccessPurpose::MediaAsset) {
            return Err(FileFailure::SensitivePathBlocked);
        }

        let scope = self
            .thread_internal_scope(Some(thread_id))
            .ok_or(FileFailure::WorkspacePathOutsideRoot)?;

        // Require the path (or a containing folder with >= 2 components below `$HOME`) to be
        // explicitly named in this thread's own assistant or tool output (never user messages).
        let roots = crate::files::thread_refs::candidate_roots(&lexical, home.as_deref());
        let referenced = self.thread_referenced_roots(thread_id, &roots, home.as_deref());
        if referenced.is_empty() {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }

        let guard = InternalGuard::new(self.internal_dir.as_deref())
            .map_err(|_| FileFailure::OperationFailed)?;

        // Pre-canonicalize walk catching symlinks to sensitive paths or GOAT's internal data dir.
        let internal_hit =
            match guard.hits_candidate_for(&lexical, None, AccessPurpose::MediaAsset, Some(&scope))
            {
                CandidateHit::Sensitive => return Err(FileFailure::SensitivePathBlocked),
                CandidateHit::Internal => true,
                CandidateHit::None => false,
            };

        // Thread-owned media (`threads/<tid>/blobs/` or Antigravity `brain/<uuid>/`) is allowed
        // only after proving the thread itself referenced the path.
        if let Some(abs_str) = lexical.to_str()
            && super::is_absolute_media_path(abs_str)
            && let Ok(url) = self.mint_thread_media_file(thread_id, abs_str)
        {
            return Ok(url);
        }
        // Another live thread's media, when this thread's output names that very file.
        if let Some(abs_str) = lexical.to_str()
            && let Some(url) = self.mint_other_thread_media(thread_id, abs_str, OtherThreads::Named)
        {
            return Ok(url);
        }
        if internal_hit {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }

        // macOS screenshot Unicode whitespace fallback (only after pre-canonicalize and
        // thread-reference checks pass).
        let mut candidate = lexical.clone();
        let mut used_whitespace_fallback = false;
        if let Some(fallback) = resolve_unicode_whitespace_fallback(&candidate) {
            if names_dos_device_segment(&fallback)
                || file_io::is_network_path(&fallback)
                || fallback
                    .components()
                    .any(|c| file_io::is_git_metadata_name(&c.as_os_str().to_string_lossy()))
            {
                return Err(FileFailure::WorkspacePathOutsideRoot);
            }
            match guard.hits_candidate_for(&fallback, None, AccessPurpose::MediaAsset, Some(&scope))
            {
                CandidateHit::Sensitive => return Err(FileFailure::SensitivePathBlocked),
                CandidateHit::Internal => return Err(FileFailure::WorkspacePathOutsideRoot),
                CandidateHit::None => {
                    candidate = fallback;
                    used_whitespace_fallback = true;
                }
            }
        }

        let canonical_raw = std::fs::canonicalize(&candidate).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => FileFailure::DeletedOnDisk,
            _ => FileFailure::WorkspacePathOutsideRoot,
        })?;
        let canonical_path = if cfg!(windows) {
            PathBuf::from(super::agent_files::strip_verbatim(
                &canonical_raw.to_string_lossy(),
            ))
        } else {
            canonical_raw
        };

        if policy::is_sensitive_path(&canonical_path, AccessPurpose::MediaAsset) {
            return Err(FileFailure::SensitivePathBlocked);
        }
        if guard.is_blocked_resolved_for(&canonical_path, AccessPurpose::MediaAsset, Some(&scope))
            || file_io::is_network_path(&canonical_path)
            || canonical_path
                .components()
                .any(|c| file_io::is_git_metadata_name(&c.as_os_str().to_string_lossy()))
        {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }

        // Symlink containment: the canonical file must stay inside a canonical referenced root
        // (so a symlink inside a referenced folder can never escape outside that folder).
        let contained = referenced.iter().any(|root| {
            if used_whitespace_fallback && root == &lexical {
                lexical
                    .parent()
                    .and_then(|p| std::fs::canonicalize(p).ok())
                    .is_some_and(|real_parent| {
                        let real_parent = if cfg!(windows) {
                            PathBuf::from(super::agent_files::strip_verbatim(
                                &real_parent.to_string_lossy(),
                            ))
                        } else {
                            real_parent
                        };
                        canonical_path.parent() == Some(real_parent.as_path())
                    })
            } else {
                std::fs::canonicalize(root).is_ok_and(|real_root| {
                    let real_root = if cfg!(windows) {
                        PathBuf::from(super::agent_files::strip_verbatim(
                            &real_root.to_string_lossy(),
                        ))
                    } else {
                        real_root
                    };
                    !policy::is_sensitive_path(&real_root, AccessPurpose::MediaAsset)
                        && !guard.is_blocked_resolved_for(
                            &real_root,
                            AccessPurpose::MediaAsset,
                            Some(&scope),
                        )
                        && !file_io::is_network_path(&real_root)
                        && !real_root.components().any(|c| {
                            file_io::is_git_metadata_name(&c.as_os_str().to_string_lossy())
                        })
                        && if cfg!(windows) {
                            path_within_windows_root(&canonical_path, &real_root)
                        } else {
                            canonical_path.starts_with(&real_root)
                        }
                })
            }
        });
        if !contained {
            return Err(FileFailure::ResolvedPathOutsideRoot);
        }

        let (source, file, name, mime) = self
            .open_and_verify_host_media(canonical_path, Some(thread_id), None, &guard, Some(&scope))
            .map_err(FileFailure::from)?;
        self.mint_opened(source, file, name, mime)
            .map_err(|_| FileFailure::OperationFailed)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use goat2_contracts::{
        Actor, AssistantMessagePhase, CreationSource, EngineConfig, EngineDriver, EngineRef,
        FollowUpMode, ItemCompleted, ItemId, LogEvent, MessageId, RunId, ThreadCreated, ThreadId,
        ThreadKind, TurnItem, TurnItemBody, TurnItemStatus, UserMessageInputIntent,
    };

    use crate::assets::{AssetError, AssetService, MAX_WORKSPACE_FILE};
    use crate::files::file_io::FileFailure;
    use crate::store::{LaneAStore, ThreadStore};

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
                    kind: ThreadKind::Bot,
                    title: "test".into(),
                    project_id: None,
                    bot_id: Some("bot-1".into()),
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
                    follow_up_mode: FollowUpMode::Followup,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        let assets = AssetService::new(internal.join("threads"), store.clone(), Some(internal));
        (store, assets, tid)
    }

    #[test]
    fn thread_referenced_media_enforces_reference_policy_media_type_and_toctou() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let media = base.join("media");
        let ref_dir = base.join("ref-dir");
        let other = base.join("other");
        let ssh_dir = base.join(".ssh");
        for d in [&media, &ref_dir, &other, &ssh_dir] {
            std::fs::create_dir_all(d).unwrap();
        }

        let shot_png = media.join("shot.png");
        let shot_svg = media.join("diagram.svg");
        let mac_disk = media.join("Screenshot 2026-12-21 at 10.00.00\u{202F}AM.png");
        let mac_ascii = media.join("Screenshot 2026-12-21 at 10.00.00 AM.png");
        let folder_png = ref_dir.join("child.png");
        let unreferenced_png = media.join("unreferenced.png");
        let user_only_png = other.join("user.png");
        let secret_ssh_png = ssh_dir.join("id_ed25519.png");
        let secret_env = media.join(".env");
        let notes_txt = media.join("notes.txt");
        let fake_png = media.join("fake.png");
        let huge_png = media.join("huge.png");
        let outside_png = other.join("outside.png");
        let escape_link = ref_dir.join("escape.png");
        let secret_link = ref_dir.join("secret-link.png");

        std::fs::write(&shot_png, VALID_PNG).unwrap();
        std::fs::write(&shot_svg, VALID_SVG).unwrap();
        std::fs::write(&mac_disk, VALID_PNG).unwrap();
        std::fs::write(&folder_png, VALID_PNG).unwrap();
        std::fs::write(&unreferenced_png, VALID_PNG).unwrap();
        std::fs::write(&user_only_png, VALID_PNG).unwrap();
        std::fs::write(&secret_ssh_png, VALID_PNG).unwrap();
        std::fs::write(&secret_env, b"SECRET=1").unwrap();
        std::fs::write(&notes_txt, b"plain").unwrap();
        std::fs::write(&fake_png, b"<html>not a png</html>").unwrap();
        std::fs::write(&huge_png, VALID_PNG).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&huge_png)
            .unwrap()
            .set_len(MAX_WORKSPACE_FILE + 1)
            .unwrap();
        std::fs::write(&outside_png, VALID_PNG).unwrap();
        std::os::unix::fs::symlink(&outside_png, &escape_link).unwrap();
        std::os::unix::fs::symlink(&secret_ssh_png, &secret_link).unwrap();

        let (store, assets, tid) = make_service(&base);
        let blob_path = base.join("goat2-data/threads/thr-host-media/blobs/bot-shot.png");
        std::fs::create_dir_all(blob_path.parent().unwrap()).unwrap();
        std::fs::write(&blob_path, VALID_PNG).unwrap();

        let make_item = |n: u32, body: TurnItemBody| {
            LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id: RunId::new("run-1"),
                item: TurnItem {
                    id: ItemId::new(format!("i-{n}")),
                    thread_id: tid.clone(),
                    run_id: Some(RunId::new("run-1")),
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: n,
                    status: TurnItemStatus::Completed,
                    title: None,
                    started_at: None,
                    completed_at: None,
                    updated_at: "2026-12-21T00:00:00Z".into(),
                    body,
                },
                engine_locator: None,
                blob: None,
                full_item: None,
            }))
        };
        store
            .append(
                &tid,
                vec![
                    make_item(
                        0,
                        TurnItemBody::UserMessage {
                            created_by: Actor::User,
                            creation_source: CreationSource::Web,
                            message_id: MessageId::new("u0"),
                            sender_thread_id: None,
                            input_intent: UserMessageInputIntent::TurnStart,
                            text: format!("see {}", user_only_png.display()),
                            attachments: vec![],
                        },
                    ),
                    make_item(
                        1,
                        TurnItemBody::AssistantMessage {
                            phase: Some(AssistantMessagePhase::FinalAnswer),
                            delivery: None,
                            message_id: MessageId::new("a1"),
                            text: format!(
                                "![p]({}) ![s]({}) ![m]({}) ![b]({}) [d]({}) `{}` `{}` `{}` `{}` `{}`",
                                shot_png.display(),
                                shot_svg.display(),
                                mac_ascii.display(),
                                blob_path.display(),
                                ref_dir.display(),
                                secret_ssh_png.display(),
                                secret_env.display(),
                                notes_txt.display(),
                                fake_png.display(),
                                huge_png.display(),
                            ),
                            attachments: None,
                            streaming: false,
                        },
                    ),
                ],
            )
            .unwrap();

        // Allowed referenced media (PNG, SVG, macOS screenshot U+202F fallback, folder child, blob).
        for (path, want_mime) in [
            (&shot_png, "image/png"),
            (&shot_svg, "image/svg+xml"),
            (&mac_ascii, "image/png"),
            (&folder_png, "image/png"),
            (&blob_path, "image/png"),
        ] {
            let url = assets
                .mint_thread_referenced_media_file(path.to_str().unwrap(), &tid)
                .unwrap_or_else(|e| panic!("expected ok for {}: {e:?}", path.display()));
            let token = url.relative_url.split('/').nth(3).unwrap();
            let served = assets.serve(token).unwrap();
            assert_eq!(served.content_type, want_mime, "{}", path.display());
        }

        // Refused cases.
        let cases = [
            (
                unreferenced_png.to_str().unwrap(),
                FileFailure::WorkspacePathOutsideRoot,
            ),
            (
                user_only_png.to_str().unwrap(),
                FileFailure::WorkspacePathOutsideRoot,
            ),
            ("shot.png", FileFailure::WorkspacePathOutsideRoot),
            ("../media/shot.png", FileFailure::WorkspacePathOutsideRoot),
            (
                secret_ssh_png.to_str().unwrap(),
                FileFailure::SensitivePathBlocked,
            ),
            (
                secret_env.to_str().unwrap(),
                FileFailure::SensitivePathBlocked,
            ),
            (
                secret_link.to_str().unwrap(),
                FileFailure::SensitivePathBlocked,
            ),
            (
                notes_txt.to_str().unwrap(),
                FileFailure::WorkspacePathOutsideRoot,
            ),
            (fake_png.to_str().unwrap(), FileFailure::UnsupportedMedia),
            (huge_png.to_str().unwrap(), FileFailure::TooLarge),
            (
                escape_link.to_str().unwrap(),
                FileFailure::ResolvedPathOutsideRoot,
            ),
        ];
        for (req, want) in cases {
            assert_eq!(
                assets
                    .mint_thread_referenced_media_file(req, &tid)
                    .unwrap_err(),
                want,
                "case {req}"
            );
        }

        // TOCTOU inode swap at serve time MUST fail with NotFound.
        let minted = assets
            .mint_thread_referenced_media_file(shot_png.to_str().unwrap(), &tid)
            .unwrap();
        let token = minted.relative_url.split('/').nth(3).unwrap();
        let replacement = media.join("replacement.png");
        std::fs::write(&replacement, VALID_PNG).unwrap();
        std::fs::rename(&replacement, &shot_png).unwrap();
        assert_eq!(assets.serve(token).unwrap_err(), AssetError::NotFound);
    }
}
