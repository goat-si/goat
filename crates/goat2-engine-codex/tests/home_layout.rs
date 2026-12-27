//! Per-instance Codex homes (v1 CodexHomeLayout.ts), on temporary folders only.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::Path;

use goat2_engine_api::private_fs;
use goat2_engine_codex::home_layout::{
    FallbackMode, HomeLayout, HomeLayoutError, OVERLAY_MANIFEST_NAME,
    materialize_overlay_simulated, resolve,
};

/// A fresh folder under the system temp dir, removed on drop (no tempfile dev-dependency).
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tempdir() -> TempDir {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "goat2-codex-homes-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // Canonical, so symlink targets compare equal on macOS (/var -> /private/var), and plain on
    // Windows so junctions see local drive paths.
    let canonical = dir.canonicalize().unwrap();
    TempDir(goat2_engine_api::verbatim::plain_path(&canonical).into_owned())
}

#[cfg(unix)]
fn link_target(p: &Path) -> Option<std::path::PathBuf> {
    fs::symlink_metadata(p)
        .ok()
        .filter(|m| m.file_type().is_symlink())
        .and_then(|_| fs::read_link(p).ok())
}

fn overlay(root: &Path) -> HomeLayout {
    resolve(
        Some(&root.join("shared")),
        Some(&root.join("instance")),
        root,
    )
}

#[test]
fn the_default_instance_uses_the_shared_home_directly() {
    let dir = tempdir();
    let layout = resolve(None, None, dir.path());
    assert_eq!(
        layout,
        HomeLayout::Direct {
            shared: dir.path().join(".codex"),
            effective: None
        }
    );
    assert_eq!(layout.codex_home(), None);
    assert!(layout.launch_args().is_empty());
    layout.materialize().unwrap();
    assert!(
        !dir.path().join(".codex").exists(),
        "a direct layout creates nothing"
    );
    // A shared home named in settings is set as CODEX_HOME.
    let named = resolve(Some(&dir.path().join("h/../h2")), None, dir.path());
    assert_eq!(named.codex_home(), Some(dir.path().join("h2").as_path()));
    assert_eq!(
        named.continuation_key(),
        format!("codex:home:{}", dir.path().join("h2").display())
    );
}

/// GOAT 1 #3261 (in #3733): a `..` after a symlink in CODEX_HOME names the link target's parent,
/// as the Codex CLI (which canonicalizes CODEX_HOME) and the shell see it; folding it lexically
/// made GOAT read and link a different account folder than the person's own `codex`.
#[cfg(unix)]
#[test]
fn a_dot_dot_after_a_symlink_follows_the_link_like_the_codex_cli() {
    let dir = tempdir();
    let root = dir.path();
    fs::create_dir_all(root.join("y/sub")).unwrap();
    fs::create_dir_all(root.join("y/account")).unwrap();
    // The folder lexical folding would pick instead.
    fs::create_dir_all(root.join("x/account")).unwrap();
    symlink(root.join("y/sub"), root.join("x/link")).unwrap();
    let given = root.join("x/link/../account");
    let codex_cli = fs::canonicalize(&given).unwrap();
    assert_eq!(codex_cli, root.join("y/account"));

    let direct = resolve(Some(&given), None, root);
    assert_eq!(direct.codex_home(), Some(codex_cli.as_path()));
    let overlay = resolve(Some(&given), Some(&root.join("instance")), root);
    assert_eq!(overlay.shared(), codex_cli.as_path());
    // A tail that does not exist yet still resolves through the link.
    let later = resolve(Some(&root.join("x/link/../later")), None, root);
    assert_eq!(later.codex_home(), Some(root.join("y/later").as_path()));
    // So does an instance's own home.
    let instance = resolve(
        Some(&codex_cli),
        Some(&root.join("x/link/../instance")),
        root,
    );
    assert_eq!(
        instance.codex_home(),
        Some(root.join("y/instance").as_path())
    );
}

#[cfg(unix)]
#[test]
fn an_instance_overlay_shares_everything_but_the_account_files() {
    let dir = tempdir();
    let shared = dir.path().join("shared");
    fs::create_dir_all(shared.join("sessions")).unwrap();
    fs::create_dir_all(shared.join("rules")).unwrap();
    fs::create_dir_all(shared.join("log")).unwrap();
    fs::write(shared.join("config.toml"), "model = \"x\"").unwrap();
    fs::write(shared.join("auth.json"), "{\"person\": 1}").unwrap();
    fs::write(shared.join("models_cache.json"), "{}").unwrap();
    fs::write(shared.join("auth.json.lock"), "").unwrap();
    fs::write(shared.join(".DS_Store"), "").unwrap();
    let layout = overlay(dir.path());
    let instance = dir.path().join("instance");
    assert_eq!(layout.codex_home(), Some(instance.as_path()));
    assert!(!layout.materialize().unwrap().kept_local_thread_writer_locks);

    for name in [
        "config.toml",
        "sessions",
        "rules",
        "skills",
        "plugins",
        "thread-writer-locks",
    ] {
        assert_eq!(
            link_target(&instance.join(name)),
            Some(shared.join(name)),
            "{name}"
        );
    }
    // Known shared folders are created in the shared home.
    assert!(shared.join("skills").is_dir() && shared.join("archived_sessions").is_dir());
    for name in [
        "auth.json",
        "models_cache.json",
        "auth.lock",
        "auth.json.lock",
        "log",
        ".DS_Store",
    ] {
        assert!(
            fs::symlink_metadata(instance.join(name)).is_err(),
            "{name} must not be shared"
        );
    }
    // The instance's own sign-in stays its own across setups (idempotent).
    fs::write(instance.join("auth.json"), "{\"second\": 2}").unwrap();
    layout.materialize().unwrap();
    assert_eq!(
        fs::read_to_string(instance.join("auth.json")).unwrap(),
        "{\"second\": 2}"
    );
    assert_eq!(
        fs::read_to_string(shared.join("auth.json")).unwrap(),
        "{\"person\": 1}"
    );
    // The continuation key is the shared home, so native threads resume under either instance.
    assert_eq!(
        layout.continuation_key(),
        resolve(Some(&shared), None, dir.path()).continuation_key()
    );
}

#[cfg(unix)]
#[test]
fn stale_links_and_local_runtime_folders_are_repaired() {
    let dir = tempdir();
    let shared = dir.path().join("shared");
    let instance = dir.path().join("instance");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("config.toml"), "").unwrap();
    fs::create_dir_all(&instance).unwrap();
    fs::create_dir_all(dir.path().join("elsewhere")).unwrap();
    symlink(dir.path().join("elsewhere"), instance.join("config.toml")).unwrap();
    fs::create_dir_all(instance.join("mcp-oauth-locks")).unwrap();
    fs::write(instance.join("mcp-oauth-locks/x"), "").unwrap();
    fs::create_dir_all(instance.join("thread-writer-locks")).unwrap();
    fs::write(instance.join("thread-writer-locks/.coordination.lock"), "").unwrap();
    // Private files that are symlinks are dropped (the account keeps its own).
    symlink(
        shared.join("models_cache.json"),
        instance.join("models_cache.json"),
    )
    .unwrap();
    symlink(shared.join("auth.lock"), instance.join("auth.lock")).unwrap();
    symlink(
        shared.join("auth.json.lock"),
        instance.join("auth.json.lock"),
    )
    .unwrap();

    overlay(dir.path()).materialize().unwrap();
    assert_eq!(
        link_target(&instance.join("config.toml")),
        Some(shared.join("config.toml"))
    );
    assert_eq!(
        link_target(&instance.join("mcp-oauth-locks")),
        Some(shared.join("mcp-oauth-locks"))
    );
    assert_eq!(
        link_target(&instance.join("thread-writer-locks")),
        Some(shared.join("thread-writer-locks"))
    );
    assert!(fs::symlink_metadata(instance.join("models_cache.json")).is_err());
    assert!(fs::symlink_metadata(instance.join("auth.lock")).is_err());
    assert!(fs::symlink_metadata(instance.join("auth.json.lock")).is_err());
}

#[cfg(unix)]
#[test]
fn a_live_local_thread_lock_is_kept_until_a_later_setup() {
    let dir = tempdir();
    let instance = dir.path().join("instance");
    fs::create_dir_all(instance.join("thread-writer-locks")).unwrap();
    fs::write(instance.join("thread-writer-locks/t1.lock"), "").unwrap();
    let layout = overlay(dir.path());
    assert!(layout.materialize().unwrap().kept_local_thread_writer_locks);
    assert!(instance.join("thread-writer-locks/t1.lock").exists());
    fs::remove_file(instance.join("thread-writer-locks/t1.lock")).unwrap();
    assert!(!layout.materialize().unwrap().kept_local_thread_writer_locks);
    assert!(link_target(&instance.join("thread-writer-locks")).is_some());
}

#[cfg(unix)]
#[test]
fn conflicts_fail_instead_of_overwriting() {
    // A real file where a shared entry belongs is never replaced.
    let dir = tempdir();
    fs::create_dir_all(dir.path().join("shared")).unwrap();
    fs::write(dir.path().join("shared/config.toml"), "").unwrap();
    fs::create_dir_all(dir.path().join("instance")).unwrap();
    fs::write(dir.path().join("instance/config.toml"), "mine").unwrap();
    assert!(matches!(
        overlay(dir.path()).materialize(),
        Err(HomeLayoutError::EntryConflict { entry, .. }) if entry == "config.toml"
    ));
    assert_eq!(
        fs::read_to_string(dir.path().join("instance/config.toml")).unwrap(),
        "mine"
    );

    // A shared auth.json would mix accounts.
    let dir = tempdir();
    fs::create_dir_all(dir.path().join("instance")).unwrap();
    symlink(
        dir.path().join("shared/auth.json"),
        dir.path().join("instance/auth.json"),
    )
    .unwrap();
    assert!(matches!(
        overlay(dir.path()).materialize(),
        Err(HomeLayoutError::PrivateEntrySymlink { .. })
    ));

    // The overlay cannot be the shared home itself.
    let dir = tempdir();
    let same = resolve(
        Some(&dir.path().join("h")),
        Some(&dir.path().join("h/./")),
        dir.path(),
    );
    assert!(matches!(
        same.materialize(),
        Err(HomeLayoutError::PathConflict { .. })
    ));
}

#[test]
fn an_overlay_points_bundled_plugins_at_its_own_tmp() {
    let dir = tempdir();
    let args: Vec<String> = overlay(dir.path())
        .launch_args()
        .into_iter()
        .map(|a| a.into_string().unwrap())
        .collect();
    let source = dir
        .path()
        .join("instance")
        .join(".tmp")
        .join("bundled-marketplaces")
        .join("openai-bundled");
    assert_eq!(
        args,
        vec![
            "-c".to_string(),
            format!(
                "marketplaces.openai-bundled.source={}",
                serde_json::to_string(source.to_str().unwrap()).unwrap()
            )
        ]
    );
}

#[test]
fn layouts_and_their_errors_never_print_paths() {
    let dir = tempdir();
    let layout = overlay(dir.path());
    let shown = format!("{layout:?}");
    assert!(!shown.contains(dir.path().to_str().unwrap()), "{shown}");
    fs::create_dir_all(dir.path().join("shared")).unwrap();
    fs::write(dir.path().join("shared/config.toml"), "").unwrap();
    fs::create_dir_all(dir.path().join("instance")).unwrap();
    fs::write(dir.path().join("instance/config.toml"), "").unwrap();
    let error = layout.materialize().unwrap_err();
    for shown in [error.to_string(), format!("{error:?}")] {
        assert!(!shown.contains(dir.path().to_str().unwrap()), "{shown}");
        assert!(shown.contains("config.toml"), "{shown}");
    }
}

#[test]
fn hard_linked_auth_json_is_refused_to_preserve_account_isolation() {
    let dir = tempdir();
    let shared = dir.path().join("shared");
    let instance = dir.path().join("instance");
    fs::create_dir_all(&shared).unwrap();
    fs::create_dir_all(&instance).unwrap();
    fs::write(shared.join("auth.json"), "{\"primary\": 1}").unwrap();
    fs::hard_link(shared.join("auth.json"), instance.join("auth.json")).unwrap();
    assert!(
        matches!(
            overlay(dir.path()).materialize(),
            Err(HomeLayoutError::PrivateEntryShared { entry, .. }) if entry == "auth.json"
        ),
        "a hard-linked auth.json would leak credentials across accounts"
    );
}

#[test]
fn no_symlink_hardlink_fallback_shares_config_and_isolates_auth() {
    let dir = tempdir();
    let shared = dir.path().join("shared");
    let instance = dir.path().join("instance");
    fs::create_dir_all(shared.join("sessions")).unwrap();
    fs::create_dir_all(shared.join("rules")).unwrap();
    fs::create_dir_all(shared.join("log")).unwrap();
    fs::write(shared.join("config.toml"), "model = \"gpt-5\"").unwrap();
    fs::write(shared.join("auth.json"), "{\"primary\": 1}").unwrap();
    fs::write(shared.join("models_cache.json"), "{\"primary\": true}").unwrap();
    fs::write(shared.join("auth.lock"), "lock1").unwrap();
    fs::write(shared.join("auth.json.lock"), "lock2").unwrap();
    fs::write(shared.join(".DS_Store"), "").unwrap();

    // Seed a hard-linked models_cache.json in instance: must be detached so accounts stay isolated.
    fs::create_dir_all(&instance).unwrap();
    fs::hard_link(
        shared.join("models_cache.json"),
        instance.join("models_cache.json"),
    )
    .unwrap();

    let result =
        materialize_overlay_simulated(&shared, &instance, FallbackMode::NoSymlinksHardLink)
            .unwrap();
    assert!(!result.kept_local_thread_writer_locks);
    assert!(private_fs::is_private(&instance).unwrap());

    // config.toml is hard-linked (same underlying file) and directories are linked.
    assert!(
        private_fs::same_file_identity(&shared.join("config.toml"), &instance.join("config.toml"))
            .unwrap()
    );
    assert!(instance.join("sessions").is_dir());
    assert!(instance.join("rules").is_dir());
    assert!(instance.join("skills").is_dir());

    // Private and shadow-local entries are never shared.
    for name in [
        "auth.json",
        "models_cache.json",
        "auth.lock",
        "auth.json.lock",
        "log",
        ".DS_Store",
    ] {
        assert!(
            fs::symlink_metadata(instance.join(name)).is_err(),
            "{name} must not be shared"
        );
    }

    // Manifest never leaks filesystem paths.
    let manifest_text = fs::read_to_string(instance.join(OVERLAY_MANIFEST_NAME)).unwrap();
    assert!(!manifest_text.contains(dir.path().to_str().unwrap()));

    // Private auth.json stays isolated across repeated materializations.
    fs::write(instance.join("auth.json"), "{\"secondary\": 2}").unwrap();
    materialize_overlay_simulated(&shared, &instance, FallbackMode::NoSymlinksHardLink).unwrap();
    assert_eq!(
        fs::read_to_string(instance.join("auth.json")).unwrap(),
        "{\"secondary\": 2}"
    );
    assert_eq!(
        fs::read_to_string(shared.join("auth.json")).unwrap(),
        "{\"primary\": 1}"
    );

    // Atomic replacement of shared/config.toml breaks the old hard link; next materialize re-links it.
    let tmp = shared.join("config.toml.new");
    fs::write(&tmp, "model = \"gpt-6\"").unwrap();
    fs::rename(&tmp, shared.join("config.toml")).unwrap();
    assert!(
        !private_fs::same_file_identity(&shared.join("config.toml"), &instance.join("config.toml"))
            .unwrap()
    );
    materialize_overlay_simulated(&shared, &instance, FallbackMode::NoSymlinksHardLink).unwrap();
    assert!(
        private_fs::same_file_identity(&shared.join("config.toml"), &instance.join("config.toml"))
            .unwrap()
    );
    assert_eq!(
        fs::read_to_string(instance.join("config.toml")).unwrap(),
        "model = \"gpt-6\""
    );

    // Hard-linked auth.json is refused fail-closed.
    fs::remove_file(instance.join("auth.json")).unwrap();
    fs::hard_link(shared.join("auth.json"), instance.join("auth.json")).unwrap();
    assert!(matches!(
        materialize_overlay_simulated(&shared, &instance, FallbackMode::NoSymlinksHardLink),
        Err(HomeLayoutError::PrivateEntryShared { entry, .. }) if entry == "auth.json"
    ));
}

#[test]
fn no_symlink_copy_fallback_syncs_updates_preserves_local_edits_and_cleans_stale() {
    let dir = tempdir();
    let shared = dir.path().join("shared");
    let instance = dir.path().join("instance");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("config.toml"), "model = \"v1\"").unwrap();
    fs::write(shared.join("AGENTS.md"), "shared rules v1").unwrap();
    fs::write(shared.join("ephemeral.md"), "temp note").unwrap();
    fs::write(shared.join("auth.json"), "{\"primary\": 1}").unwrap();

    // Live local thread lock is retained until released.
    fs::create_dir_all(instance.join("thread-writer-locks")).unwrap();
    fs::write(instance.join("thread-writer-locks/t1.lock"), "").unwrap();

    let first = materialize_overlay_simulated(&shared, &instance, FallbackMode::NoSymlinksCopyOnly)
        .unwrap();
    assert!(first.kept_local_thread_writer_locks);
    assert!(private_fs::is_private(&instance.join("config.toml")).unwrap());
    assert!(
        !private_fs::same_file_identity(&shared.join("config.toml"), &instance.join("config.toml"))
            .unwrap(),
        "copy fallback creates an independent private file"
    );
    assert_eq!(
        fs::read_to_string(instance.join("config.toml")).unwrap(),
        "model = \"v1\""
    );
    assert!(fs::symlink_metadata(instance.join("auth.json")).is_err());

    // Release local thread lock, update shared/config.toml, locally edit instance/AGENTS.md,
    // and remove shared/ephemeral.md.
    fs::remove_file(instance.join("thread-writer-locks/t1.lock")).unwrap();
    fs::write(shared.join("config.toml"), "model = \"v2\"").unwrap();
    fs::write(instance.join("AGENTS.md"), "local override").unwrap();
    fs::remove_file(shared.join("ephemeral.md")).unwrap();

    let second =
        materialize_overlay_simulated(&shared, &instance, FallbackMode::NoSymlinksCopyOnly)
            .unwrap();
    assert!(!second.kept_local_thread_writer_locks);
    assert_eq!(
        fs::read_to_string(instance.join("config.toml")).unwrap(),
        "model = \"v2\""
    );
    assert_eq!(
        fs::read_to_string(instance.join("AGENTS.md")).unwrap(),
        "local override"
    );
    assert!(
        fs::symlink_metadata(instance.join("ephemeral.md")).is_err(),
        "untouched stale managed copy is removed when deleted from shared"
    );

    // Subsequent materializations keep the locally edited file detached without EntryConflict.
    fs::write(shared.join("AGENTS.md"), "shared rules v2").unwrap();
    materialize_overlay_simulated(&shared, &instance, FallbackMode::NoSymlinksCopyOnly).unwrap();
    assert_eq!(
        fs::read_to_string(instance.join("AGENTS.md")).unwrap(),
        "local override"
    );

    // Pre-existing unmanaged file still fails with EntryConflict instead of overwriting.
    fs::write(shared.join("custom.toml"), "shared").unwrap();
    fs::write(instance.join("custom.toml"), "mine").unwrap();
    assert!(matches!(
        materialize_overlay_simulated(&shared, &instance, FallbackMode::NoSymlinksCopyOnly),
        Err(HomeLayoutError::EntryConflict { entry, .. }) if entry == "custom.toml"
    ));
    assert_eq!(
        fs::read_to_string(instance.join("custom.toml")).unwrap(),
        "mine"
    );

    // No unpublished temp files remain in the shadow home.
    for entry in fs::read_dir(&instance).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".goat-overlay.tmp-"),
            "leaked temp file: {name}"
        );
    }
}

#[cfg(unix)]
#[test]
fn fallback_refuses_symlinked_effective_home_and_symlinked_manifest() {
    let dir = tempdir();
    let shared = dir.path().join("shared");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("config.toml"), "x").unwrap();

    // 1. Symlink at effective home is refused.
    let real_target = dir.path().join("elsewhere");
    fs::create_dir_all(&real_target).unwrap();
    let linked_instance = dir.path().join("linked-instance");
    symlink(&real_target, &linked_instance).unwrap();
    assert!(matches!(
        materialize_overlay_simulated(&shared, &linked_instance, FallbackMode::NoSymlinksCopyOnly),
        Err(HomeLayoutError::FileSystem {
            operation: "makeDirectory",
            ..
        })
    ));

    // 2. Symlink at manifest path is refused and never written through.
    let instance = dir.path().join("instance");
    fs::create_dir_all(&instance).unwrap();
    let outside = dir.path().join("outside-manifest.json");
    symlink(&outside, instance.join(OVERLAY_MANIFEST_NAME)).unwrap();
    assert!(matches!(
        materialize_overlay_simulated(&shared, &instance, FallbackMode::NoSymlinksCopyOnly),
        Err(HomeLayoutError::FileSystem {
            operation: "readManifest",
            ..
        })
    ));
    assert!(!outside.exists());
}

#[cfg(windows)]
#[test]
fn windows_native_overlay_materializes_without_developer_mode() {
    let dir = tempdir();
    let shared = dir.path().join("shared");
    let instance = dir.path().join("instance");
    fs::create_dir_all(shared.join("sessions")).unwrap();
    fs::write(shared.join("config.toml"), "model = \"gpt-5\"").unwrap();
    fs::write(shared.join("auth.json"), "{\"primary\": 1}").unwrap();

    let layout = overlay(dir.path());
    layout.materialize().unwrap();
    assert!(private_fs::is_private(&instance).unwrap());
    assert!(instance.join("sessions").is_dir());
    assert_eq!(
        fs::read_to_string(instance.join("config.toml")).unwrap(),
        "model = \"gpt-5\""
    );
    assert!(fs::symlink_metadata(instance.join("auth.json")).is_err());

    // Case-insensitive PathConflict on Windows.
    let upper = std::path::PathBuf::from(shared.to_string_lossy().to_uppercase());
    let conflict = resolve(Some(&shared), Some(&upper), dir.path());
    assert!(matches!(
        conflict.materialize(),
        Err(HomeLayoutError::PathConflict { .. })
    ));
}
