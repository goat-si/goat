//! Test helpers shared by goat2-host and the goat2-host-* crates (dev-dependency only, PART_HOT Wave 0a).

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

/// The whole global git config of a test process: an identity and no signing. Nothing else of the
/// user's global or system config (signing, hooks, templates, aliases, credential helpers) reaches a test.
const TEST_GIT_CONFIG: &str = "[user]\n\tname = GOAT Test\n\temail = test@goat.invalid\n[commit]\n\tgpgsign = false\n[tag]\n\tgpgsign = false\n";

/// The file a test process uses as git's global config (`GIT_CONFIG_GLOBAL`):
/// `~/.cache/goat2/scratch/testkit/gitconfig` (AGENTS.md scratch root, one per user, overwritten in place),
/// or `/dev/null` when it cannot be written, which still keeps the user's config out.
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

fn write_test_git_config() -> std::io::Result<std::path::PathBuf> {
    let root = match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => {
            std::path::PathBuf::from(home).join(".cache/goat2/scratch")
        }
        _ => std::env::temp_dir(),
    };
    let dir = root.join("testkit");
    let path = dir.join("gitconfig");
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
/// `ISOLATE_GIT_BEFORE_MAIN`), so tests need not call it; calling it again changes nothing.
pub fn isolate_git_config() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let path = test_git_config();
        let inherited: Vec<std::ffi::OsString> = std::env::vars_os()
            .map(|(name, _)| name)
            .filter(|name| name.as_encoded_bytes().starts_with(b"GIT_"))
            .collect();
        // SAFETY: the first call runs before main (ISOLATE_GIT_BEFORE_MAIN), while the process has one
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

extern "C" fn isolate_git_before_main() {
    isolate_git_config();
}

/// Runs [`isolate_git_config`] before `main` (and so before the test harness starts any thread) in every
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
static ISOLATE_GIT_BEFORE_MAIN: extern "C" fn() = isolate_git_before_main;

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
