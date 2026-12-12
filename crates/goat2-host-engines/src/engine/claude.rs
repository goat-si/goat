//! Claude driver wiring.
//!
//! `goat2-engine-claude` (lane P2-A) owns the Claude Code driver. The host supplies what the
//! driver cannot see: the program (`GOAT2_CLAUDE_BIN`), GOAT 2's own Claude home and an
//! attachment's saved file in the thread folder.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_engine_api::private_fs;
use goat2_engine_claude::{ClaudeEngineFactory, ClaudeEngineOptions};

use super::EngineFactory;
use super::refused::RefusedEngine;

/// GOAT 2's Claude home for the default instance: `<dataDir>/claude-home`. The Claude child gets
/// it as `CLAUDE_CONFIG_DIR`, set over anything the host inherited, so GOAT 2 never reads or
/// writes the person's own `~/.claude` session (owner decision; v1 keeps its own
/// `~/.goat/claude-home` the same way). An instance with its own home (`ProviderTarget`)
/// replaces it per session.
pub fn claude_home(data_dir: &Path) -> PathBuf {
    data_dir.join("claude-home")
}

/// Written into GOAT 2's Claude home once everything it held was made private ([secure_claude_home]).
const PRIVATE_MARKER: &str = ".goat2-private";

/// The Claude engine the host registers: [claude_factory] once GOAT 2's Claude home is this user's
/// alone ([secure_claude_home], #5548). When it cannot be made so, Claude is off on this machine: the
/// engine keeps its place in the provider list but refuses every probe, sign-in, session and text
/// generation, so no Claude process reads or writes sign-in files in a folder others may open.
pub fn claude_engine(data_dir: &Path, claude_bin: Option<&Path>) -> Arc<dyn EngineFactory> {
    let factory = claude_factory(data_dir, claude_bin);
    match secure_claude_home(&claude_home(data_dir)) {
        Ok(()) => Arc::new(factory),
        Err(error) => {
            // Fixed messages: the home's path stays out of the log and the provider list.
            tracing::warn!(
                kind = %error.kind(),
                "GOAT 2's Claude home could not be made private to this user; Claude is off"
            );
            Arc::new(RefusedEngine::new(
                Arc::new(factory),
                format!(
                    "GOAT 2 could not make its Claude home private to this user ({}), so Claude is \
                     off on this machine. Make claude-home in GOAT 2's data folder a plain folder \
                     you own, with no links at it or inside it, then restart GOAT 2.",
                    error.kind()
                ),
            ))
        }
    }
}

/// Make GOAT 2's Claude home (Claude's `CLAUDE_CONFIG_DIR`, where its sign-in files live) this user's
/// alone before any Claude process runs (#5548).
///
/// - Unix: the folder 0700. Before, only a folder this host created got 0700; an existing wider one
///   kept its mode.
/// - Windows: a mode secures nothing there, so the folder gets [private_fs]'s exact owner-only
///   descriptor, and so does everything it already holds: any account may traverse to a file it can
///   open, whatever its folder allows.
///
/// Fails closed on a link, never following it or making it private: one at the home on every
/// platform, one anywhere below it on Windows, and on Unix one below a home that was not private
/// (only then could someone else have put it there; a Unix home this host made has been 0700 from
/// the start, and Claude's own files there, such as a plugin clone, may hold links).
///
/// The walk over what the home holds runs until it has finished once: its marker is removed before
/// anything changes, written last, and counts only while both it and the home are this user's alone.
/// So a walk that failed or stopped halfway, or a marker someone else put in a wider home, is never
/// taken for done, and the next start walks again.
pub fn secure_claude_home(home: &Path) -> io::Result<()> {
    if is_link(home)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "GOAT 2's Claude home is a link",
        ));
    }
    let marker = home.join(PRIVATE_MARKER);
    let home_was_private = private_fs::is_private(home).unwrap_or(false);
    if home_was_private
        && std::fs::symlink_metadata(&marker).is_ok_and(|meta| meta.is_file())
        && private_fs::is_private(&marker).unwrap_or(false)
    {
        return Ok(());
    }
    if let Err(error) = std::fs::remove_file(&marker)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    // Before the home is tightened: a refused home stays as it was found and is checked again.
    #[cfg(unix)]
    if !home_was_private && std::fs::symlink_metadata(home).is_ok() {
        refuse_links_below(home)?;
    }
    private_fs::create_private_dir_all(home)?;
    #[cfg(windows)]
    private_fs::secure_existing_tree(home)?;
    match private_fs::create_private_file(&marker) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}

/// A symlink, or on Windows any reparse point (a junction included). A missing path is not a link.
fn is_link(path: &Path) -> io::Result<bool> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(true);
        }
    }
    Ok(meta.file_type().is_symlink())
}

/// Unix: an error on the first symlink anywhere below `dir`, which is never followed.
#[cfg(unix)]
fn refuse_links_below(dir: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "a link inside GOAT 2's Claude home",
            ));
        }
        if file_type.is_dir() {
            refuse_links_below(&entry.path())?;
        }
    }
    Ok(())
}

/// Lane P2-A's Claude driver with the host's program, home and attachment lookup. It does not touch
/// the disk: the host registers it through [claude_engine], which makes the home private first.
/// `claude_bin` is `GOAT2_CLAUDE_BIN`; without it `claude` is looked up on the host's PATH, which the
/// desktop shell sets from the person's login shell.
pub fn claude_factory(data_dir: &Path, claude_bin: Option<&Path>) -> ClaudeEngineFactory {
    let home = claude_home(data_dir);
    let threads = data_dir.join("threads");
    let mut options = ClaudeEngineOptions::default();
    if let Some(bin) = claude_bin {
        options.launch.binary = bin.to_path_buf();
    }
    options.launch.env.push((
        "CLAUDE_CONFIG_DIR".to_owned(),
        home.to_string_lossy().into_owned(),
    ));
    // Claude reads attachments itself: the driver only needs the saved file's path.
    let blobs_root = threads.clone();
    options.attachments = Some(Arc::new(move |thread_id, attachment| {
        super::codex::attachment_path(&threads, thread_id, attachment)
    }));
    // v1 passes the thread's attachments folder as `--add-dir` so Claude can read attached files
    // (ClaudeAdapterV2.ts:737-743); only an existing, plain folder of a valid thread id.
    options.attachments_dir = Some(Arc::new(move |thread_id| {
        attachments_dir(&blobs_root, thread_id)
    }));
    ClaudeEngineFactory::new(options)
}

/// `<threads>/<id>/blobs` when the id is one path component and both folders are plain folders.
fn attachments_dir(threads: &Path, thread_id: &goat2_contracts::ThreadId) -> Option<PathBuf> {
    let id = thread_id.as_str();
    if id.is_empty() || id == "." || id == ".." || id.contains(['/', '\\', '\0']) {
        return None;
    }
    let thread_dir = threads.join(id);
    let blobs = thread_dir.join("blobs");
    let plain_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    (plain_dir(&thread_dir) && plain_dir(&blobs)).then_some(blobs)
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{BlobRef, ChatAttachment, ChatAttachmentType, ThreadId};
    use goat2_engine_api::private_fs::{self, is_private};
    use goat2_engine_api::{EngineError, EngineFactory, ProviderTarget};
    use std::path::Path;

    fn attachment(path: &str) -> ChatAttachment {
        ChatAttachment {
            kind: ChatAttachmentType::Image,
            id: "a".into(),
            name: "a.png".into(),
            mime_type: "image/png".into(),
            size_bytes: 1,
            blob: Some(BlobRef {
                path: path.into(),
                size_bytes: 1,
            }),
        }
    }

    #[test]
    fn claude_runs_in_goat2s_own_home_with_the_configured_program() {
        let dir = tempfile::tempdir().unwrap();
        let factory = super::claude_factory(dir.path(), Some(std::path::Path::new("/opt/claude")));
        let home = dir.path().join("claude-home");
        assert_eq!(
            factory.options.launch.binary,
            std::path::PathBuf::from("/opt/claude")
        );
        assert_eq!(
            factory.options.launch.env.last(),
            Some(&(
                "CLAUDE_CONFIG_DIR".to_owned(),
                home.to_string_lossy().into_owned()
            ))
        );
        assert!(!home.exists(), "the factory alone does not touch the disk");
        assert_eq!(
            super::claude_factory(dir.path(), None)
                .options
                .launch
                .binary,
            std::path::PathBuf::from("claude")
        );
    }

    /// Lets every account read `path` (Unix 0755 or 0644; Windows an Everyone read entry, inherited by
    /// what is created in a folder later).
    fn widen(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if path.is_dir() { 0o755 } else { 0o644 };
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        #[cfg(windows)]
        {
            let grant = if path.is_dir() {
                "*S-1-1-0:(OI)(CI)R"
            } else {
                "*S-1-1-0:R"
            };
            let out = std::process::Command::new("icacls")
                .arg(path)
                .args(["/grant", grant])
                .output()
                .unwrap();
            assert!(out.status.success(), "icacls /grant failed");
        }
    }

    /// A directory link at `link` to `target`: a symlink on Unix, a junction on Windows (no privilege
    /// needed).
    fn link_dir(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let out = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(out.status.success(), "mklink /J failed");
        }
    }

    /// Claude is off: no sign-in offered, and a probe or sign-in answers why, without a path.
    async fn assert_refused(engine: &dyn EngineFactory, dir: &Path) {
        assert!(!engine.setup().can_authenticate, "a sign-in is offered");
        let err = engine.probe().await.unwrap_err();
        assert!(
            matches!(&err, EngineError::Unavailable(message) if message.contains("Claude home")),
            "{err}"
        );
        assert!(!err.to_string().contains(&*dir.to_string_lossy()), "{err}");
        let target = ProviderTarget {
            instance_id: "claudeAgent".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let err = engine.auth_methods(&target).await.unwrap_err();
        assert!(err.to_string().contains("Claude home"), "{err}");
    }

    /// #5548: the engine the host registers makes the home this user's alone before Claude runs, also
    /// inside a folder every account may read.
    #[test]
    fn the_registered_engine_makes_a_new_home_private() {
        let dir = tempfile::tempdir().unwrap();
        widen(dir.path());
        let engine = super::claude_engine(dir.path(), None);
        let home = dir.path().join("claude-home");
        assert!(is_private(&home).unwrap(), "claude-home is not private");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&home).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }
        assert!(is_private(&home.join(super::PRIVATE_MARKER)).unwrap());
        assert!(engine.setup().can_authenticate, "Claude is off");
    }

    /// #5548: a home made before (Windows: inherited entries; Unix: a wider mode) is made private, with
    /// what it holds on Windows; a home found wider again later is walked again.
    #[test]
    fn an_existing_wider_home_and_what_it_holds_become_private() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("claude-home");
        std::fs::create_dir(&home).unwrap();
        let credentials = home.join(".credentials.json");
        std::fs::write(&credentials, b"{}").unwrap();
        for round in 0..2 {
            widen(&home);
            widen(&credentials);
            assert!(!is_private(&home).unwrap(), "round {round}");
            let engine = super::claude_engine(dir.path(), None);
            assert!(
                engine.setup().can_authenticate,
                "round {round}: Claude is off"
            );
            assert!(is_private(&home).unwrap(), "round {round}");
            assert!(is_private(&home.join(super::PRIVATE_MARKER)).unwrap());
            #[cfg(windows)]
            assert!(is_private(&credentials).unwrap(), "round {round}");
        }
    }

    /// Only a marker this user holds alone ends the walk: a home already private but never walked (one
    /// a person tightened by hand) or holding a marker others could have written is walked again.
    #[test]
    fn only_a_private_marker_ends_the_walk() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("claude-home");
        private_fs::create_private_dir_all(&home).unwrap();
        let credentials = home.join(".credentials.json");
        std::fs::write(&credentials, b"{}").unwrap();
        widen(&credentials);
        let marker = home.join(super::PRIVATE_MARKER);
        std::fs::write(&marker, b"").unwrap();
        widen(&marker);
        assert!(is_private(&home).unwrap());
        assert!(!is_private(&marker).unwrap());
        assert!(
            super::claude_engine(dir.path(), None)
                .setup()
                .can_authenticate
        );
        assert!(
            is_private(&marker).unwrap(),
            "the marker is written again after the walk"
        );
        #[cfg(windows)]
        assert!(is_private(&credentials).unwrap());
    }

    /// A link at the home is refused on every platform, never followed or made private, and Claude
    /// stays off.
    #[tokio::test]
    async fn a_link_at_the_home_turns_claude_off_and_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        widen(&outside);
        link_dir(&outside, &dir.path().join("claude-home"));
        assert_refused(super::claude_engine(dir.path(), None).as_ref(), dir.path()).await;
        assert!(!is_private(&outside).unwrap(), "the link was followed");
        assert!(!outside.join(super::PRIVATE_MARKER).exists());
    }

    /// Windows: a link inside a home being walked turns Claude off, is never followed, and leaves no
    /// marker; once it is gone the next start finishes the walk.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_link_inside_a_walked_home_turns_claude_off_until_it_is_gone_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("claude-home");
        std::fs::create_dir(&home).unwrap();
        widen(&home);
        let credentials = home.join(".credentials.json");
        std::fs::write(&credentials, b"{}").unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        widen(&outside);
        link_dir(&outside, &home.join("projects"));
        for _ in 0..2 {
            assert_refused(super::claude_engine(dir.path(), None).as_ref(), dir.path()).await;
            assert!(!is_private(&outside).unwrap(), "the link was followed");
            assert!(!home.join(super::PRIVATE_MARKER).exists());
        }
        std::fs::remove_dir(home.join("projects")).unwrap();
        assert!(
            super::claude_engine(dir.path(), None)
                .setup()
                .can_authenticate
        );
        assert!(is_private(&credentials).unwrap());
        assert!(is_private(&home.join(super::PRIVATE_MARKER)).unwrap());
    }

    /// Unix: a symlink below a home that was not private (someone else could have put it there) turns
    /// Claude off, is never followed, and the home is left as found, so it is refused again; one below
    /// a home this user kept 0700 (Claude's own, a plugin clone's say) is left alone.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_below_a_home_that_was_wider_turns_claude_off_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("claude-home");
        std::fs::create_dir_all(home.join("plugins")).unwrap();
        let outside = dir.path().join("outside.json");
        std::fs::write(&outside, b"{}").unwrap();
        widen(&outside);
        std::os::unix::fs::symlink(&outside, home.join("plugins/.credentials.json")).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            super::claude_engine(dir.path(), None)
                .setup()
                .can_authenticate
        );
        std::fs::remove_file(home.join(super::PRIVATE_MARKER)).unwrap();
        widen(&home);
        for _ in 0..2 {
            assert_refused(super::claude_engine(dir.path(), None).as_ref(), dir.path()).await;
            assert!(!is_private(&home).unwrap(), "the refused home was changed");
            assert!(!home.join(super::PRIVATE_MARKER).exists());
        }
        let mode = std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644, "the link was followed");
    }

    #[test]
    fn attachments_resolve_only_to_saved_blobs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("threads/t1/blobs")).unwrap();
        std::fs::write(dir.path().join("threads/t1/blobs/a.png"), b"png").unwrap();
        let factory = super::claude_factory(dir.path(), None);
        let resolve = factory.options.attachments.clone().unwrap();
        let t1 = ThreadId::new("t1");
        assert_eq!(
            resolve(&t1, &attachment("blobs/a.png")),
            Some(dir.path().join("threads/t1/blobs/a.png"))
        );
        assert_eq!(resolve(&t1, &attachment("../secret")), None);
        assert_eq!(
            resolve(&ThreadId::new("../t1"), &attachment("blobs/a.png")),
            None
        );
    }

    #[test]
    fn the_attachments_folder_is_only_a_plain_blobs_folder_of_a_valid_thread() {
        let dir = tempfile::tempdir().unwrap();
        let threads = dir.path().join("threads");
        let blobs = threads.join("t1").join("blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        assert_eq!(
            super::attachments_dir(&threads, &ThreadId::from("t1")),
            Some(blobs)
        );
        std::fs::create_dir_all(threads.join("t2")).unwrap();
        assert_eq!(
            super::attachments_dir(&threads, &ThreadId::from("t2")),
            None,
            "no blobs yet"
        );
        for bad in ["", ".", "..", "a/b"] {
            assert_eq!(
                super::attachments_dir(&threads, &ThreadId::from(bad)),
                None,
                "{bad:?}"
            );
        }
        #[cfg(unix)]
        {
            let elsewhere = dir.path().join("elsewhere");
            std::fs::create_dir_all(elsewhere.join("blobs")).unwrap();
            std::os::unix::fs::symlink(&elsewhere, threads.join("t3")).unwrap();
            assert_eq!(
                super::attachments_dir(&threads, &ThreadId::from("t3")),
                None,
                "symlinked thread"
            );
        }
    }
}
