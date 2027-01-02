use super::{AssetError, AssetService, AssetSource};
use goat2_contracts::{ThreadId, mcp_app::AssetUrl};
use std::fs::File;

pub fn is_absolute_media_path(raw: &str) -> bool {
    raw.starts_with('/')
        || raw.starts_with("\\\\")
        || raw.starts_with("\\/")
        || (raw.len() >= 3
            && raw.as_bytes()[0].is_ascii_alphabetic()
            && raw.as_bytes()[1] == b':'
            && matches!(raw.as_bytes()[2], b'/' | b'\\'))
}

/// The local drive path the Windows branch of `open_thread_media_file` opens for `raw`: `C:\`,
/// `C:/` or verbatim `\\?\C:\` (the canonical spelling Windows tools report, folded to the plain
/// drive path), never UNC, verbatim UNC or a device namespace, with no `.` or `..` segment and no
/// control character. Before P15-1 every spelling starting `\\` was refused, so a thread's own blob
/// named by its canonical path never served.
#[cfg(any(windows, test))]
pub(super) fn windows_local_media_spelling(raw: &str) -> Option<String> {
    let plain = super::agent_files::strip_verbatim(raw);
    let b = plain.as_bytes();
    let drive =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\');
    if !drive
        || plain.chars().any(char::is_control)
        || plain.split(['/', '\\']).any(|s| s == "." || s == "..")
    {
        return None;
    }
    Some(plain)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{
        EngineConfig, EngineDriver, EngineRef, FollowUpMode, ThreadCreated, ThreadKind,
    };
    use std::sync::Arc;

    #[test]
    fn thread_media_ownership_and_no_follow() {
        let temp = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(temp.path()).unwrap();
        let store = Arc::new(store);
        let tid = ThreadId::new("thread-media-test");
        let uuid = "01234567-89ab-cdef-0123-456789abcdef";
        let engine: EngineConfig = serde_json::from_value(serde_json::json!({"providerInstanceId":"antigravity-test", "modelSelection":{"instanceId":"antigravity-test", "model":"test"}, "runtimeMode":"full-access", "cwd":"/tmp"})).unwrap();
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
                        id: uuid.into(),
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
        let threads = temp.path().join("threads");
        let blobs = threads.join(tid.as_str()).join("blobs");
        let brain = temp
            .path()
            .join("providers/antigravity")
            .join(super::super::sha256_hex(b"antigravity-test"))
            .join("antigravity-acp/brain")
            .join(uuid);
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::create_dir_all(brain.join(".system_generated/steps/24")).unwrap();
        let png = b"\x89PNG\r\n\x1a\nvalid";
        let blob = blobs.join("shot.png");
        let shot = brain.join(".system_generated/steps/24/media_0.png");
        std::fs::write(&blob, png).unwrap();
        std::fs::write(&shot, png).unwrap();
        let assets =
            AssetService::new(threads.clone(), store.clone(), Some(temp.path().to_owned()));
        for path in [&blob, &shot] {
            let url = assets
                .mint_thread_media_file(&tid, path.to_str().unwrap())
                .unwrap();
            let token = url.relative_url.split('/').nth(3).unwrap();
            let served = assets.serve(token).unwrap();
            assert_eq!(served.bytes, png);
            assert_eq!(served.content_type, "image/png");
            assert_eq!(
                assets.serve_range(token, Some("bytes=0-3")).unwrap().bytes,
                &png[..4]
            );
        }
        let scratch = brain.join("scratch/shot.png");
        std::fs::create_dir_all(scratch.parent().unwrap()).unwrap();
        std::fs::write(&scratch, png).unwrap();
        assert!(
            assets
                .mint_thread_media_file(&tid, scratch.to_str().unwrap())
                .is_ok()
        );
        let claim = assets
            .mint_thread_media_file(&tid, shot.to_str().unwrap())
            .unwrap();
        let token = claim.relative_url.split('/').nth(3).unwrap();
        assert!(assets.open_for_http(token, Some("bytes=0-2"), None).is_ok());
        std::fs::remove_file(&shot).unwrap();
        std::os::unix::fs::symlink(&blob, &shot).unwrap();
        assert!(assets.open_for_http(token, None, None).is_err());
        assert!(assets.mint_thread_media_file(&tid, "/etc/passwd").is_err());
        let denied = [
            threads.join("other/blobs/shot.png"),
            threads.join(tid.as_str()).join("card.json"),
            threads.join(tid.as_str()).join("outside.png"),
            brain
                .parent()
                .unwrap()
                .join("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/shot.png"),
            temp.path()
                .join("providers/antigravity/wrong/antigravity-acp/brain")
                .join(uuid)
                .join("shot.png"),
            brain
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("acp_token.json"),
            brain
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("conversations/x.db"),
            brain.join(".system_generated/subagents/fake.png"),
            brain.join(".git/fake.png"),
        ];
        for path in denied {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, png).unwrap();
            assert!(
                assets
                    .mint_thread_media_file(&tid, path.to_str().unwrap())
                    .is_err(),
                "{}",
                path.display()
            );
        }
        // Case-insensitive APFS check: lowercase directories exist on disk; lowercase & uppercase spellings must all be refused.
        let logs = brain.join(".system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("fake.png"), png).unwrap();
        for case_variant in [
            logs.join("fake.png"),
            brain.join(".SYSTEM_GENERATED/LOGS/fake.png"),
            brain.join(".System_Generated/Subagents/fake.png"),
            brain.join(".GIT/fake.png"),
        ] {
            assert!(
                assets
                    .mint_thread_media_file(&tid, case_variant.to_str().unwrap())
                    .is_err(),
                "{}",
                case_variant.display()
            );
        }
        for (name, bytes) in [
            ("fake2.png", b"text".as_slice()),
            ("bad.svg", png.as_slice()),
            ("bad.html", png.as_slice()),
            ("bad.pdf", png.as_slice()),
            ("bad.jpg", png.as_slice()),
        ] {
            let path = brain.join(name);
            std::fs::write(&path, bytes).unwrap();
            assert!(
                assets
                    .mint_thread_media_file(&tid, path.to_str().unwrap())
                    .is_err(),
                "{name}"
            );
        }
        let oversized = brain.join("oversized.png");
        std::fs::write(&oversized, png).unwrap();
        let oversized_url = assets
            .mint_thread_media_file(&tid, oversized.to_str().unwrap())
            .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&oversized)
            .unwrap()
            .set_len(super::super::MAX_WORKSPACE_FILE + 1)
            .unwrap();
        let oversized_token = oversized_url.relative_url.split('/').nth(3).unwrap();
        assert!(assets.open_for_http(oversized_token, None, None).is_err());
        assert!(
            assets
                .open_for_http(oversized_token, Some("bytes=0-15"), None)
                .is_err()
        );
        let bad = brain.join("fake.png");
        std::fs::write(&bad, b"<html>").unwrap();
        assert!(
            assets
                .mint_thread_media_file(&tid, bad.to_str().unwrap())
                .is_err()
        );
        let link = brain.join("link.png");
        std::os::unix::fs::symlink(&blob, &link).unwrap();
        assert!(
            assets
                .mint_thread_media_file(&tid, link.to_str().unwrap())
                .is_err()
        );
        let hard = brain.join("hard.png");
        std::fs::hard_link(&blob, &hard).unwrap();
        assert!(
            assets
                .mint_thread_media_file(&tid, hard.to_str().unwrap())
                .is_err()
        );
        let external = temp.path().join("external");
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(external.join("shot.png"), png).unwrap();
        let other = ThreadId::new("anchor-test");
        let other_blobs = threads.join(other.as_str()).join("blobs");
        // Create a real card for the second thread: its own blobs anchor must not be a link.
        let card = store.card(&tid).unwrap();
        let make = |engine_ref| ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "test".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine: card.engine.clone(),
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
            google_workspace_connectors: None,
        };
        store.create(&other, make(None)).unwrap();
        std::fs::create_dir_all(other_blobs.parent().unwrap()).unwrap();
        if other_blobs.exists() {
            std::fs::remove_dir_all(&other_blobs).unwrap();
        }
        std::os::unix::fs::symlink(&external, &other_blobs).unwrap();
        assert!(
            assets
                .mint_thread_media_file(&other, other_blobs.join("shot.png").to_str().unwrap())
                .is_err()
        );
        for (name, engine_ref) in [
            ("no-ref", None),
            (
                "wrong-driver",
                Some(EngineRef {
                    driver: EngineDriver::Codex,
                    id: uuid.into(),
                }),
            ),
            (
                "invalid-ref",
                Some(EngineRef {
                    driver: EngineDriver::Antigravity,
                    id: "../other".into(),
                }),
            ),
        ] {
            let id = ThreadId::new(name);
            store.create(&id, make(engine_ref)).unwrap();
            assert!(
                assets
                    .mint_thread_media_file(&id, scratch.to_str().unwrap())
                    .is_err()
            );
        }
        let switch_url = assets
            .mint_thread_media_file(&tid, scratch.to_str().unwrap())
            .unwrap();
        let switch_token = switch_url.relative_url.split('/').nth(3).unwrap();
        let from = store.card(&tid).unwrap().engine;
        let mut selection = from.model_selection.clone();
        selection.instance_id = "different-provider".into();
        store
            .append(
                &tid,
                vec![goat2_contracts::LogEvent::ProviderSwitched(Box::new(
                    goat2_contracts::ProviderSwitched {
                        context_handoff_id: goat2_contracts::ContextHandoffId::new("handoff-test"),
                        provider_instance_id: "different-provider".into(),
                        model_selection: selection,
                        from_provider_instance_id: from.provider_instance_id,
                        from_model_selection: from.model_selection,
                        strategy: goat2_contracts::HandoffStrategy::FullThreadSummary,
                    },
                ))],
            )
            .unwrap();
        let switched = store.card(&tid).unwrap();
        assert!(switched.engine_ref.is_none());
        assert!(assets.open_for_http(switch_token, None, None).is_err());
        std::fs::rename(&brain, brain.with_extension("moved")).unwrap();
        std::os::unix::fs::symlink(&external, &brain).unwrap();
        let anchor_id = ThreadId::new("anchor-brain");
        store
            .create(
                &anchor_id,
                make(Some(EngineRef {
                    driver: EngineDriver::Antigravity,
                    id: uuid.into(),
                })),
            )
            .unwrap();
        assert!(
            assets
                .mint_thread_media_file(&anchor_id, brain.join("shot.png").to_str().unwrap())
                .is_err()
        );
        let blob_url = assets.mint_thread_media_file(&tid, blob.to_str().unwrap());
        // An unindexed hard-linked blob is still refused.
        assert!(blob_url.is_err());
        std::fs::remove_file(brain.with_extension("moved").join("hard.png")).unwrap();
        // A legitimate draft-bound blob recorded in assets.json with nlink == 2 is still allowed.
        let (_, indexed_blob) = assets
            .put_tool_output_image_blob(&tid, "bound-shot", png)
            .unwrap();
        let indexed_path = threads.join(tid.as_str()).join(&indexed_blob.path);
        let draft_copy = temp.path().join("draft-link.png");
        std::fs::hard_link(&indexed_path, &draft_copy).unwrap();
        let indexed_url = assets
            .mint_thread_media_file(&tid, indexed_path.to_str().unwrap())
            .unwrap();
        let indexed_token = indexed_url.relative_url.split('/').nth(3).unwrap();
        assert!(assets.open_for_http(indexed_token, None, None).is_ok());
        // Malicious replacement: unlinking an indexed blob and hard-linking another thread's PNG
        // (even same length!) at the indexed filename MUST be refused at both mint and serve time.
        let victim_png = b"\x89PNG\r\n\x1a\nother";
        assert_eq!(victim_png.len(), png.len());
        let victim_path = temp.path().join("victim.png");
        std::fs::write(&victim_path, victim_png).unwrap();
        std::fs::remove_file(&indexed_path).unwrap();
        std::fs::hard_link(&victim_path, &indexed_path).unwrap();
        assert!(
            assets
                .mint_thread_media_file(&tid, indexed_path.to_str().unwrap())
                .is_err()
        );
        assert!(assets.open_for_http(indexed_token, None, None).is_err());
        std::fs::remove_file(&draft_copy).unwrap();
        std::fs::remove_file(&victim_path).unwrap();
        let blob_url = assets
            .mint_thread_media_file(&tid, blob.to_str().unwrap())
            .unwrap();
        let blob_token = blob_url.relative_url.split('/').nth(3).unwrap();
        store.delete(&tid).unwrap();
        assert!(assets.open_for_http(blob_token, None, None).is_err());
    }
}

/// The content type of an opened file in a thread's own folder: raster images, video, audio and PDF, by the
/// rules every other local file has ([verify_host_media_fd]). An SVG is not served from here.
#[cfg(any(unix, windows))]
fn verify_thread_media_fd(
    file: &mut File,
    name: &std::path::Path,
    len: u64,
) -> Result<(&'static str, u64), AssetError> {
    match super::host_media::verify_host_media_fd(file, name, len) {
        Ok(v) if v.mime == "image/svg+xml" => Err(AssetError::Outside),
        Ok(v) => Ok((v.mime, v.actual_len)),
        Err(_) => Err(AssetError::Outside),
    }
}

impl AssetService {
    /// Verifies that an opened multi-link (`nlink > 1`) blob file inside `<thread>/blobs/` matches
    /// a recorded `(size_bytes, sha256)` entry in this thread's `assets.json` (allowing legitimate
    /// draft-bound attachments that `uploads.rs` linked into `blobs/` while refusing hard-link
    /// replacements pointing to another file). Reads from the already-opened descriptor and checks
    /// its strong ETag before rewinding to offset 0.
    #[cfg(any(unix, windows))]
    fn verify_indexed_thread_blob_fd(
        &self,
        thread_id: &ThreadId,
        blob_name: &str,
        file: &mut File,
        before_meta: &std::fs::Metadata,
    ) -> bool {
        use sha2::Digest;
        use std::io::{Read, Seek, SeekFrom};

        let expected_len = before_meta.len();
        let expected_hashes: Vec<String> = {
            let Ok(index_path) = self.index_path(thread_id) else {
                return false;
            };
            let Ok(_guard) = self.index_lock.lock() else {
                return false;
            };
            let Ok(index) = Self::read_index(&index_path) else {
                return false;
            };
            index
                .attachments
                .values()
                .filter(|entry| {
                    entry.blob.path.strip_prefix("blobs/") == Some(blob_name)
                        && entry.blob.size_bytes == expected_len
                })
                .map(|entry| entry.sha256.clone())
                .collect()
        };
        if expected_hashes.is_empty() || file.seek(SeekFrom::Start(0)).is_err() {
            return false;
        }
        let mut hasher = sha2::Sha256::new();
        let mut total: u64 = 0;
        let mut buf = [0u8; 64 * 1024];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    total = total.saturating_add(n as u64);
                    if total > expected_len {
                        return false;
                    }
                    hasher.update(&buf[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
        if total != expected_len {
            return false;
        }
        let Ok(after_meta) = file.metadata() else {
            return false;
        };
        if super::strong_etag_from_metadata(before_meta)
            != super::strong_etag_from_metadata(&after_meta)
        {
            return false;
        }
        let digest: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        expected_hashes.iter().any(|h| h == &digest) && file.seek(SeekFrom::Start(0)).is_ok()
    }

    /// Whether an opened file in the thread's own folder has no name anywhere else, or is an attachment whose
    /// second name is the draft it came from ([Self::verify_indexed_thread_blob_fd]).
    #[cfg(any(unix, windows))]
    fn thread_media_links_ok(
        &self,
        thread_id: &ThreadId,
        name: &std::path::Path,
        blobs: bool,
        file: &mut File,
    ) -> bool {
        match super::link_count::link_count(file) {
            Ok(1) => true,
            Ok(_) if blobs => {
                let (Some(name), Ok(meta)) = (name.to_str(), file.metadata()) else {
                    return false;
                };
                self.verify_indexed_thread_blob_fd(thread_id, name, file, &meta)
            }
            _ => false,
        }
    }

    pub fn mint_thread_media_file(
        &self,
        thread_id: &ThreadId,
        requested_path: &str,
    ) -> Result<AssetUrl, AssetError> {
        self.mint(AssetSource::ThreadMediaFile {
            thread_id: thread_id.clone(),
            path: requested_path.to_owned(),
        })
    }

    #[cfg(windows)]
    pub(super) fn open_thread_media_file(
        &self,
        thread_id: &ThreadId,
        raw: &str,
    ) -> Result<(File, String, u64), AssetError> {
        use super::thread_folder_media::{is_asked_file, names_below};
        use super::{sha256_hex, thread_folder};
        use goat2_contracts::EngineDriver;
        use std::path::Path;

        let Some(local) = windows_local_media_spelling(raw) else {
            return Err(AssetError::Outside);
        };
        let card = self.store.card(thread_id).ok_or(AssetError::Outside)?;
        let folder = thread_folder(&self.threads_dir, thread_id).ok_or(AssetError::Outside)?;
        let tid = folder
            .file_name()
            .ok_or(AssetError::Outside)?
            .to_string_lossy()
            .into_owned();
        let mut anchors = vec![(self.threads_dir.as_path(), vec![tid, "blobs".into()], true)];
        if let (Some(internal), Some(engine_ref)) = (&self.internal_dir, &card.engine_ref) {
            let id = &engine_ref.id;
            let uuid = id.len() == 36
                && id.bytes().enumerate().all(|(i, b)| {
                    if [8, 13, 18, 23].contains(&i) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                });
            if engine_ref.driver == EngineDriver::Antigravity && uuid {
                anchors.push((
                    internal.as_path(),
                    vec![
                        "providers".into(),
                        "antigravity".into(),
                        sha256_hex(card.engine.provider_instance_id.as_str().as_bytes()),
                        "antigravity-acp".into(),
                        "brain".into(),
                        id.to_ascii_lowercase(),
                    ],
                    false,
                ));
            }
        }
        fn check_anchor_tail(
            target_fold: &str,
            base_fold: &str,
            prefix: &[String],
            blobs: bool,
        ) -> Option<bool> {
            let rest = target_fold
                .strip_prefix(base_fold.trim_end_matches('\\'))
                .and_then(|r| r.strip_prefix('\\'))?;
            let parts: Vec<&str> = rest.split('\\').filter(|s| !s.is_empty()).collect();
            if parts.len() <= prefix.len()
                || !parts
                    .iter()
                    .zip(prefix)
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
            {
                return None;
            }
            let tail = &parts[prefix.len()..];
            if blobs && (tail.len() != 1 || tail[0].starts_with('.')) {
                return Some(false);
            }
            if tail.iter().any(|p| p.eq_ignore_ascii_case(".git"))
                || (tail.len() >= 2
                    && tail[0].eq_ignore_ascii_case(".system_generated")
                    && (tail[1].eq_ignore_ascii_case("logs")
                        || tail[1].eq_ignore_ascii_case("subagents")))
            {
                return Some(false);
            }
            Some(true)
        }

        // Pre-canonicalize lexical anchor check (matches Unix branch; avoids touching paths
        // outside the thread's own anchors before verifying containment).
        let requested_fold = super::agent_files::strip_verbatim(&local)
            .replace('/', "\\")
            .to_lowercase();
        let mut matched_anchor: Option<(std::path::PathBuf, Vec<String>, bool, Vec<String>)> = None;
        for (base, prefix, blobs) in anchors {
            let Ok(real_base_raw) = base.canonicalize() else {
                continue;
            };
            let real_base = std::path::PathBuf::from(super::agent_files::strip_verbatim(
                &real_base_raw.to_string_lossy(),
            ));
            let lexical_base_fold = super::agent_files::strip_verbatim(
                &crate::files::paths::lexical(base).to_string_lossy(),
            )
            .replace('/', "\\")
            .to_lowercase();
            let real_base_fold = real_base
                .to_string_lossy()
                .replace('/', "\\")
                .to_lowercase();
            let check = check_anchor_tail(&requested_fold, &lexical_base_fold, &prefix, blobs)
                .or_else(|| check_anchor_tail(&requested_fold, &real_base_fold, &prefix, blobs));
            match check {
                Some(true) => {
                    // `None` for a name with a `:` (an alternate data stream).
                    let asked = names_below(&requested_fold, &lexical_base_fold, true)
                        .or_else(|| names_below(&requested_fold, &real_base_fold, true))
                        .ok_or(AssetError::Outside)?;
                    matched_anchor = Some((real_base, prefix, blobs, asked));
                    break;
                }
                Some(false) => return Err(AssetError::Outside),
                None => continue,
            }
        }
        let Some((real_base, prefix, blobs, asked)) = matched_anchor else {
            return Err(AssetError::Outside);
        };
        let canonical = std::fs::canonicalize(&local).map_err(|_| AssetError::Outside)?;
        let clean = std::path::PathBuf::from(super::agent_files::strip_verbatim(
            &canonical.to_string_lossy(),
        ));
        let real_base_fold = real_base
            .to_string_lossy()
            .replace('/', "\\")
            .to_lowercase();
        let target_fold = clean.to_string_lossy().replace('/', "\\").to_lowercase();
        if check_anchor_tail(&target_fold, &real_base_fold, &prefix, blobs) != Some(true)
            || !is_asked_file(&asked, &target_fold, &real_base_fold, true)
        {
            return Err(AssetError::Outside);
        }
        // `clean` is already proven inside the thread's own `blobs/` or Antigravity `brain/<uuid>`
        // anchor, so pass `internal_check: None` (otherwise `InternalGuard` blocks `threads/<tid>/blobs/*`).
        let (mut file, file_len, verified_path) =
            super::host_media::open_windows_handle_verified(&clean, None, None)?;
        let name = Path::new(verified_path.file_name().ok_or(AssetError::Outside)?);
        if !self.thread_media_links_ok(thread_id, name, blobs, &mut file) {
            return Err(AssetError::Outside);
        }
        let (mime, actual_len) = verify_thread_media_fd(&mut file, name, file_len)?;
        Ok((file, mime.to_owned(), actual_len))
    }

    #[cfg(not(any(unix, windows)))]
    pub(super) fn open_thread_media_file(
        &self,
        _thread_id: &ThreadId,
        _requested_path: &str,
    ) -> Result<(File, String, u64), AssetError> {
        Err(AssetError::Outside)
    }

    #[cfg(unix)]
    pub(super) fn open_thread_media_file(
        &self,
        thread_id: &ThreadId,
        raw: &str,
    ) -> Result<(File, String, u64), AssetError> {
        use super::{sha256_hex, thread_folder};
        use crate::files::anchored;
        use crate::files::policy::{AccessPurpose, is_sensitive_path};
        use goat2_contracts::EngineDriver;
        use std::path::{Path, PathBuf};

        if !raw.starts_with('/')
            || raw.starts_with("//")
            || raw.starts_with("/\\")
            || raw.chars().any(char::is_control)
            || raw.split('/').any(|s| s == "." || s == "..")
        {
            return Err(AssetError::Outside);
        }
        let card = self.store.card(thread_id).ok_or(AssetError::Outside)?;
        let folder = thread_folder(&self.threads_dir, thread_id).ok_or(AssetError::Outside)?;
        let tid = folder
            .file_name()
            .ok_or(AssetError::Outside)?
            .to_string_lossy()
            .into_owned();
        let mut anchors = vec![(self.threads_dir.as_path(), vec![tid, "blobs".into()], true)];
        if let (Some(internal), Some(engine_ref)) = (&self.internal_dir, &card.engine_ref) {
            let id = &engine_ref.id;
            let uuid = id.len() == 36
                && id.bytes().enumerate().all(|(i, b)| {
                    if [8, 13, 18, 23].contains(&i) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                });
            if engine_ref.driver == EngineDriver::Antigravity && uuid {
                anchors.push((
                    internal.as_path(),
                    vec![
                        "providers".into(),
                        "antigravity".into(),
                        sha256_hex(card.engine.provider_instance_id.as_str().as_bytes()),
                        "antigravity-acp".into(),
                        "brain".into(),
                        id.to_ascii_lowercase(),
                    ],
                    false,
                ));
            }
        }
        for (base, prefix, blobs) in anchors {
            let Ok(real) = base.canonicalize() else {
                continue;
            };
            let requested = Path::new(raw);
            let relative = requested
                .strip_prefix(crate::files::paths::lexical(base))
                .or_else(|_| requested.strip_prefix(&real));
            let Ok(relative) = relative else { continue };
            let parts: Vec<_> = relative.iter().collect();
            if parts.len() <= prefix.len()
                || !parts
                    .iter()
                    .zip(&prefix)
                    .all(|(a, b)| *a == std::ffi::OsStr::new(b))
            {
                continue;
            }
            let tail = &parts[prefix.len()..];
            if blobs && (tail.len() != 1 || tail[0].to_string_lossy().starts_with('.')) {
                return Err(AssetError::Outside);
            }
            if tail
                .iter()
                .any(|p| p.to_string_lossy().eq_ignore_ascii_case(".git"))
                || (tail.len() >= 2
                    && tail[0]
                        .to_string_lossy()
                        .eq_ignore_ascii_case(".system_generated")
                    && (tail[1].to_string_lossy().eq_ignore_ascii_case("logs")
                        || tail[1].to_string_lossy().eq_ignore_ascii_case("subagents")))
            {
                return Err(AssetError::Outside);
            }
            // The names below the thread's own folder, by the rule every other local file has.
            if is_sensitive_path(&tail.iter().collect::<PathBuf>(), AccessPurpose::MediaAsset) {
                return Err(AssetError::Outside);
            }
            let mut dir = anchored::open_root(&real).map_err(|_| AssetError::Outside)?;
            for segment in &parts[..parts.len() - 1] {
                dir = anchored::open_dir_at(&dir, segment).map_err(|_| AssetError::Outside)?;
            }
            let mut file = anchored::open_file_at(&dir, parts[parts.len() - 1])
                .map_err(|_| AssetError::Outside)?;
            let meta = file.metadata().map_err(|_| AssetError::Outside)?;
            if !meta.is_file() {
                return Err(AssetError::Outside);
            }
            let name = Path::new(parts[parts.len() - 1]);
            if !self.thread_media_links_ok(thread_id, name, blobs, &mut file) {
                return Err(AssetError::Outside);
            }
            let (mime, actual_len) = verify_thread_media_fd(&mut file, name, meta.len())?;
            return Ok((file, mime.to_owned(), actual_len));
        }
        Err(AssetError::Outside)
    }

    /// Returns `true` iff `viewed_path` can actually be served for `thread_id` via either
    /// thread-owned media ([Self::open_thread_media_file]) or the thread's workspace asset route
    /// (`workspace_asset_url` on a workspace-relative or lexically workspace-contained path).
    ///
    /// Used during tool-output image ingestion so unserveable or missing `viewedImagePath` values
    /// (e.g. transient `/tmp/...` screenshots outside the workspace) fall back to persisting the
    /// inline Base64 bytes into `threads/<id>/blobs/` instead of dropping the image.
    pub fn can_serve_viewed_image_path(&self, thread_id: &ThreadId, viewed_path: &str) -> bool {
        use super::content_type_for_path;
        use std::path::{Component, Path};

        let trimmed = viewed_path.trim();
        if trimmed.is_empty()
            || trimmed.chars().any(char::is_control)
            || trimmed.contains(['\r', '\n'])
        {
            return false;
        }
        if let Ok((_, mime, _)) = self.open_thread_media_file(thread_id, trimmed) {
            // A viewed PDF or clip cannot be drawn in place of the tool's image.
            return mime.starts_with("image/");
        }
        // Client workspace asset URL minting never expands `~` and rejects any `..` segment.
        if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
            return false;
        }
        let path = Path::new(trimmed);
        if path.components().any(|c| matches!(c, Component::ParentDir)) {
            return false;
        }
        let Some(card) = self.store.card(thread_id) else {
            return false;
        };
        let cwd = card.resolved_cwd();
        if cwd.is_empty() {
            return false;
        }
        let relative = if path.is_absolute() {
            if trimmed.starts_with("\\\\")
                || trimmed.starts_with("//")
                || trimmed.starts_with("\\/")
                || trimmed.starts_with("/\\")
            {
                return false;
            }
            let Ok(root) = crate::files::paths::normalize_root(cwd) else {
                return false;
            };
            let lexical = crate::files::paths::lexical(path);
            let Ok(stripped) = lexical.strip_prefix(&root) else {
                return false;
            };
            let rel: Vec<String> = stripped
                .components()
                .filter_map(|c| match c {
                    Component::Normal(s) => s.to_str().map(str::to_owned),
                    _ => None,
                })
                .collect();
            if rel.is_empty() {
                return false;
            }
            rel.join("/")
        } else {
            trimmed.to_owned()
        };
        let Ok(resolved) =
            crate::files::file_io::resolve_asset_file(cwd, &relative, self.internal_dir.as_deref())
        else {
            return false;
        };
        let Ok(mut opened) = File::open(&resolved) else {
            return false;
        };
        if !opened.metadata().is_ok_and(|m| m.is_file()) {
            return false;
        }
        let mut probe = [0u8; 1];
        if !matches!(std::io::Read::read(&mut opened, &mut probe), Ok(1)) {
            return false;
        }
        matches!(
            content_type_for_path(&resolved),
            "image/png"
                | "image/jpeg"
                | "image/gif"
                | "image/webp"
                | "image/avif"
                | "image/bmp"
                | "image/apng"
        )
    }
}
