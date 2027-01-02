//! Test helpers shared by goat2-host and the goat2-host-* crates (dev-dependency only, PART_HOT Wave 0a).
//! The plain form of a verbatim Windows path moved to `goat2_host_worktree::verbatim` (the host's
//! background fetch needs it too).

#[cfg(windows)]
pub mod held_git;

/// The running test binary, for tests that re-run one test of it in a child process. On Linux it
/// is /proc/self/exe, which still executes the binary after the file was deleted mid-run (kache's
/// auto_clean_superseded_executables, or another build in the same target/, deletes superseded test
/// executables; std::env::current_exe then names a missing path and the spawn fails NotFound).
pub fn test_self_exe() -> std::path::PathBuf {
    if cfg!(target_os = "linux") {
        std::path::PathBuf::from("/proc/self/exe")
    } else {
        std::env::current_exe().unwrap()
    }
}

/// A temp folder only this user can change, whatever the umask: tempfile's folders follow
/// it (0775 under Ubuntu's default 0002), and host.json refuses a group-writable data dir.
pub fn private_tempdir() -> tempfile::TempDir {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }
    #[cfg(not(unix))]
    tempfile::tempdir().unwrap()
}
/// The user name every test git run commits as, from [`test_git_config`]. A test's own `-c user.name=...`
/// or repository config still wins: the file is git's global scope, the lowest one.
pub const TEST_GIT_USER_NAME: &str = "GOAT Test";
/// The email every test git run commits as, from [`test_git_config`].
pub const TEST_GIT_USER_EMAIL: &str = "test@goat.invalid";

/// The whole global git config of a test process: an identity, no signing, and no ignore or attributes
/// file of the user's (unset, git reads `$XDG_CONFIG_HOME/git/ignore` / `attributes`, or
/// `~/.config/git/...`, even with `GIT_CONFIG_GLOBAL` set: a Mac whose ignore lists `*.png` failed a
/// checkpoint test, 2026-12-04). Nothing else of the user's global or system config (signing, hooks,
/// templates, aliases, credential helpers) reaches a test.
const TEST_GIT_CONFIG: &str = "[user]\n\tname = GOAT Test\n\temail = test@goat.invalid\n[commit]\n\tgpgsign = false\n[tag]\n\tgpgsign = false\n[core]\n\texcludesFile = /dev/null\n\tattributesFile = /dev/null\n";

/// The file a test process uses as git's global config (`GIT_CONFIG_GLOBAL`):
/// `~/.cache/goat2/scratch/testkit/gitconfig-<hash of its content>` (AGENTS.md scratch root), or
/// `/dev/null` when it cannot be written, which still keeps the user's config out. One file per content:
/// test processes of other builds on the machine (other lanes' worktrees) write their own content to their
/// own file, never over this one (a shared `gitconfig` rewritten by an older build mid-run turned a
/// checkpoint test red 1 run in 3 on macmini, 2026-12-04).
///
/// Why: tests used to inherit the user's global git config. A machine that signs every commit with an SSH
/// key literal (`user.signingkey = key::...`) makes git write `.git_signing_key_tmp*` into TMPDIR for each
/// signature and leave it when git is killed; tests kill git on purpose (timeouts, dropped hosts), and
/// 1,011 such files filled /tmp on one lane machine (2026-12-04). Hooks, templates and aliases also made
/// tests machine-dependent.
pub fn test_git_config() -> &'static std::path::Path {
    static PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| match write_test_git_config() {
        Ok(path) => path,
        Err(err) => {
            eprintln!("goat2-host-testkit: cannot write the test git config ({err}); tests run git with no global config");
            std::path::PathBuf::from("/dev/null")
        }
    })
}

/// Names the home folder that [isolate_home] made. A test program that finds it was started by another one.
const OWN_HOME: &str = "GOAT2_TESTKIT_HOME";

/// The variable that names the home folder first (goat2_engine_api::home).
const HOME: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

/// What [isolate_home] did.
struct OwnHome {
    folder: std::path::PathBuf,
    made_by: u32,
    before: Option<std::ffi::OsString>,
}
static OWN: std::sync::OnceLock<OwnHome> = std::sync::OnceLock::new();

#[cfg(unix)]
unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> std::ffi::c_int;
}

extern "C" fn remove_own_home() {
    // A fork of the process that made it ends through here as well.
    if let Some(own) = OWN.get().filter(|own| own.made_by == std::process::id()) {
        let _ = std::fs::remove_dir_all(&own.folder);
    }
}

/// Windows calls the functions of this table whenever a process ends. Its `atexit` misses `std::process::exit`, with
/// which every test program ends that has a failed test.
#[cfg(windows)]
#[used]
#[unsafe(link_section = ".CRT$XLC")]
static AT_PROCESS_END: extern "system" fn(*mut std::ffi::c_void, u32, *mut std::ffi::c_void) =
    at_process_end;

#[cfg(windows)]
extern "system" fn at_process_end(
    _module: *mut std::ffi::c_void,
    reason: u32,
    _reserved: *mut std::ffi::c_void,
) {
    const DLL_PROCESS_DETACH: u32 = 0;
    if reason == DLL_PROCESS_DETACH {
        remove_own_home();
    }
}

/// The home folder this program was started with. Only for a test that compares it with what the system itself says.
pub fn home_before_isolation() -> Option<std::path::PathBuf> {
    let own = OWN.get();
    own.map_or_else(|| std::env::var_os(HOME), |own| own.before.clone())
        .map(Into::into)
}

/// For a test that starts a test program again with nothing but a home: clears the environment of `cmd` and names
/// `home`. Without this, [isolate_home] gives the program a home of its own.
pub fn with_only_home<'a>(
    cmd: &'a mut std::process::Command,
    home: &std::path::Path,
) -> &'a mut std::process::Command {
    cmd.env_clear()
        .envs([OWN_HOME, "HOME"].map(|name| (name, home)))
}

/// Gives this process, and every program it starts, an empty home folder of its own, and removes inherited names of a
/// person's folders (XDG_*, GOAT2_DATA_DIR, GOAT2_HOME). The folder goes when the process ends, unless it is killed. A
/// program that a test started finds GOAT2_TESTKIT_HOME and keeps the home it was given. Whoever wants a test to run in
/// a home they prepared names it there. If the folder cannot be made, no test runs.
///
/// On Linux the folder is the runtime folder in any case, and nobody's session bus is passed on. Without a private
/// runtime folder the host looks for the account's own, and the systemd it finds there names the account's real home
/// whatever HOME says.
///
/// On macOS temp folders go to /private/tmp. A Mac's own one is behind a link and below /var, a system folder that the
/// host takes as a workspace only after a question, so tests that open a workspace passed on Linux alone.
///
/// Why: tests held the update and install locks of whoever ran them, left lock files among their systemd units, and on
/// Linux a launcher switch in a temp folder asked that person's running hosts to end their fenced agent sessions
/// (2027-01-01).
///
/// Like [isolate_git_config], it already ran before `main` in every test binary that links this crate.
pub fn isolate_home() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: as in isolate_git_config, the first call runs before main, while the process has one thread.
        #[cfg(target_os = "macos")]
        unsafe {
            std::env::set_var("TMPDIR", "/private/tmp");
        }
        let given = std::env::var_os(OWN_HOME).map(std::path::PathBuf::from);
        let is_given = given.is_some_and(|home| home.is_dir());
        if is_given && !cfg!(target_os = "linux") {
            return;
        }
        let before = std::env::var_os(HOME);
        let folder = private_tempdir().keep();
        // The host compares resolved paths, and a temp folder can be behind a link.
        #[cfg(unix)]
        let folder = std::fs::canonicalize(folder).unwrap();
        // SAFETY: as in isolate_git_config, the first call runs before main, while the process has one thread.
        unsafe {
            if !is_given {
                for name in [
                    "USERPROFILE",
                    "XDG_CONFIG_HOME",
                    "XDG_DATA_HOME",
                    "XDG_STATE_HOME",
                    "XDG_CACHE_HOME",
                    "GOAT2_DATA_DIR",
                    "GOAT2_HOME",
                ] {
                    std::env::remove_var(name);
                }
                for name in [OWN_HOME, "HOME", HOME] {
                    std::env::set_var(name, &folder);
                }
                // The host asks pnpm for its store folder before a setup script, and a pnpm that keeps its own files in the
                // home folder first downloads them into an empty one.
                std::env::set_var("PNPM_STORE_DIR", folder.join("pnpm-store"));
            }
            for name in ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
                std::env::remove_var(name);
            }
            if cfg!(target_os = "linux") {
                std::env::set_var("XDG_RUNTIME_DIR", &folder);
            }
            let made_by = std::process::id();
            let _ = OWN.set(OwnHome {
                folder,
                made_by,
                before,
            });
            #[cfg(unix)]
            atexit(remove_own_home);
        }
    });
}

/// This crate's folder in the lanes' scratch root (AGENTS.md).
fn testkit_scratch() -> std::path::PathBuf {
    isolate_home();
    let root = match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => {
            std::path::PathBuf::from(home).join(".cache/goat2/scratch")
        }
        _ => std::env::temp_dir(),
    };
    root.join("testkit")
}

fn write_test_git_config() -> std::io::Result<std::path::PathBuf> {
    let dir = testkit_scratch();
    let path = dir.join(format!(
        "gitconfig-{:016x}",
        fnv1a(TEST_GIT_CONFIG.as_bytes())
    ));
    if std::fs::read_to_string(&path).ok().as_deref() == Some(TEST_GIT_CONFIG) {
        return Ok(path);
    }
    std::fs::create_dir_all(&dir)?;
    // Test processes start in parallel: each writes its own file and renames it into place.
    let tmp = dir.join(format!("gitconfig.{}.tmp", std::process::id()));
    std::fs::write(&tmp, TEST_GIT_CONFIG)?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// FNV-1a, 64 bit: a name for the config's content that every build computes the same way.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Points every git this process starts at [`test_git_config`] (`GIT_CONFIG_GLOBAL`) and turns off the
/// system config (`GIT_CONFIG_NOSYSTEM=1`), including git that product code under test runs (checkpoint
/// `commit-tree`, worktree snapshots) and child processes such as the `goat2-host` binary.
///
/// First it removes every inherited `GIT_*` variable, as GOAT 1's test setup does
/// (packages/v1/shared/src/testing/gitEnv.setup.ts): a test run started from a git hook, `git rebase
/// --exec` or `git bisect run` inherits `GIT_DIR`, `GIT_INDEX_FILE` and friends, which make fixture git act
/// on the invoking checkout, and `GIT_CONFIG_COUNT`/`GIT_CONFIG_PARAMETERS` (command scope) would override
/// the test config, signing included. Tests that need a `GIT_*` variable set it on their own command.
///
/// It already ran before `main` in every test binary that links this crate (see
/// `BEFORE_MAIN`), so tests need not call it; calling it again changes nothing.
pub fn isolate_git_config() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let path = test_git_config();
        let inherited: Vec<std::ffi::OsString> = std::env::vars_os()
            .map(|(name, _)| name)
            .filter(|name| name.as_encoded_bytes().starts_with(b"GIT_"))
            .collect();
        // SAFETY: the first call runs before main (BEFORE_MAIN), while the process has one
        // thread and nothing reads the environment concurrently. Later calls do nothing.
        unsafe {
            for name in inherited {
                std::env::remove_var(name);
            }
            std::env::set_var("GIT_CONFIG_GLOBAL", path);
            std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        }
    });
}

extern "C" fn before_main() {
    // A fake CLI that a test just wrote can wait for macOS's check of new files longer than GOAT lets a version check take.
    // SAFETY: as in isolate_git_config, the process has one thread.
    unsafe { std::env::set_var("GOAT2_PROVIDER_PROBE_SECS", "60") };
    // First: the others write below it.
    isolate_home();
    isolate_git_config();
    isolate_pen();
    isolate_vault();
    keep_tracing_callsites_live();
}

/// Runs [`before_main`] before `main` (and so before the test harness starts any thread) in every
/// binary that links this crate: the platform's initializer table, as the `ctor` crate does.
#[used]
#[cfg_attr(
    any(target_os = "linux", target_os = "android", target_os = "freebsd"),
    unsafe(link_section = ".init_array")
)]
#[cfg_attr(
    target_vendor = "apple",
    unsafe(link_section = "__DATA,__mod_init_func")
)]
#[cfg_attr(windows, unsafe(link_section = ".CRT$XCU"))]
static BEFORE_MAIN: extern "C" fn() = before_main;

/// Keeps this process, and every host or goat2-pen it starts, away from the user's Pen node and ssh files:
/// GOAT2_MANAGED_PEN=off (a test host starts no goat2-pen it finds on the machine), and for the release and the Dev
/// node a scratch GOAT2_PEN_SSH_DIR and GOAT2_PEN_HOSTKEYS=none (no sshd key of this machine in a test mesh). An
/// inherited GOAT2_PEN_HOME, which would name the user's node, is removed. A test of a real or fake Pen sets what it
/// needs on its own command.
///
/// Why: a test host found the installed goat2-pen and started it with only GOAT2_PEN_HOME in the test's folder, and
/// that node replaced the owner's ~/.ssh/goat2-pen/config and known_hosts (P0 2026-12-22, live SSH to three machines
/// broke).
///
/// Like [isolate_git_config], it already ran before `main` in every test binary that links this crate.
pub fn isolate_pen() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let ssh = testkit_scratch().join("pen-ssh");
        // SAFETY: as in isolate_git_config, the first call runs before main, while the process has one thread.
        unsafe {
            std::env::set_var("GOAT2_MANAGED_PEN", "off");
            for pen in ["GOAT2_PEN", "GOAT2_DEV_PEN"] {
                std::env::remove_var(format!("{pen}_HOME"));
                std::env::set_var(format!("{pen}_SSH_DIR"), &ssh);
                std::env::set_var(format!("{pen}_HOSTKEYS"), "none");
            }
        }
    });
}

/// Gives this process, and every host it starts, a secret vault that lives in memory only
/// (GOAT2_VAULT_BACKEND=ephemeral-memory-only), and removes inherited vault keys. A test of another backend passes it
/// to ManagedSecretsVault::open_with_backend, or sets the variable on its own command.
///
/// Why: the default backend is the system keyring. Tests that open a vault would fill the developer's real macOS
/// keychain with test keys and raise its dialogs, and would find no keyring at all on headless Linux CI.
///
/// Like [isolate_git_config], it already ran before `main` in every test binary that links this crate. `cargo run`
/// and the packaged host do not link it and keep the real backend.
pub fn isolate_vault() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: as in isolate_git_config, the first call runs before main, while the process has one thread.
        unsafe {
            for name in [
                "GOAT2_VAULT_KEY_SECRET",
                "GOAT2_VAULT_PASSPHRASE_SECRET",
                "GOAT2_KEYCHAIN_MASTER_KEY_HEX",
                "GOAT2_REQUIRE_OS_KEYCHAIN",
            ] {
                std::env::remove_var(name);
            }
            std::env::set_var("GOAT2_VAULT_BACKEND", "ephemeral-memory-only");
        }
    });
}

/// `git` for test code that makes or changes a repository: the test git config (see
/// [`isolate_git_config`]) on the command itself, so it holds whatever the process environment says.
/// A test that needs its own global config sets `GIT_CONFIG_GLOBAL` on the returned command.
pub fn git() -> std::process::Command {
    isolate_git_config();
    let mut cmd = std::process::Command::new("git");
    cmd.env("GIT_CONFIG_GLOBAL", test_git_config())
        .env("GIT_CONFIG_NOSYSTEM", "1");
    cmd
}

/// Runs before `main` in every binary that links this crate (see [`BEFORE_MAIN`]), so no test thread can register a
/// callsite before the dispatchers that keep tracing-core on its locked path exist; a test
/// whose crate links this crate only for it calls it before installing a scoped log-capture subscriber
/// (`tracing::subscriber::with_default` or `set_default`). Later calls do nothing. Without it a capture can miss its
/// own thread's events when tests run in parallel (CI 47276337750: `goat2-host-cua` audit_log empty `logs`).
///
/// Why: while at most one dispatcher is live, tracing-core 0.1 (`callsite.rs`, `has_just_one`) registers a
/// callsite without its dispatcher lock and takes its interest from the registering thread's own default alone.
/// A test with no subscriber that first reaches a log line while another test's capture is live caches
/// `Interest::never` for that line, racing the capture's registration, and the capture's event is then dropped.
/// Two dispatchers that stay registered for the whole process keep tracing-core on its locked path, which orders
/// every callsite registration against every capture's registration. They are never enabled, so they record
/// nothing; they answer "sometimes" (each event asks its own thread's dispatcher) and hint `OFF` (the max level
/// stays the captures').
pub fn keep_tracing_callsites_live() {
    static KEEP: std::sync::OnceLock<[tracing::Dispatch; 2]> = std::sync::OnceLock::new();
    KEEP.get_or_init(|| {
        [
            tracing::Dispatch::new(InertSubscriber),
            tracing::Dispatch::new(InertSubscriber),
        ]
    });
}

/// A subscriber that is never enabled; see [`keep_tracing_callsites_live`].
struct InertSubscriber;

impl tracing::Subscriber for InertSubscriber {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        false
    }
    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::OFF)
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[cfg(test)]
mod tracing_keeper_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts the events it is given; enabled for everything.
    struct Count(Arc<AtomicUsize>);

    impl tracing::Subscriber for Count {
        fn register_callsite(
            &self,
            _: &'static tracing::Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            tracing::subscriber::Interest::always()
        }
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, _: &tracing::Event<'_>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    fn shared_line() {
        tracing::warn!("a log line two threads reach");
    }

    /// No explicit call here: the dispatchers registered before `main` must already be there. Without them the
    /// other thread, which has no subscriber, registers the line first while this capture is the only live
    /// dispatcher, tracing-core caches `never` for it, and the capture misses its own event.
    #[test]
    fn a_capture_sees_its_line_after_a_thread_without_subscriber_reached_it_first() {
        let seen = Arc::new(AtomicUsize::new(0));
        tracing::subscriber::with_default(Count(seen.clone()), || {
            std::thread::spawn(shared_line).join().unwrap();
            shared_line();
        });
        assert_eq!(seen.load(Ordering::SeqCst), 1);
    }
}
