//! Title-only project creation: v1 `ManagedProjectFolders.createNamedProject`
//! (`apps/server/src/project/ManagedProjectFolders.ts:151-218, 449-565` @ 916b5ccc1b2) and
//! `packages/shared/src/path.ts:104-169` (`isWindowsReservedFileName`, `foldLatinDiacritics`,
//! `newProjectFolderName`).
//!
//! Claims a free folder under `<dataDir>/projects/<slug>`, runs `git init`, writes `README.md` and
//! `assets/icon.svg`, stages them, and attempts an initial commit. A failing commit never fails
//! creation: it is returned as `commit_error` so the caller can tell the person while keeping the
//! registered project.

use goat2_host_kit::fenced_start::{
    NEVER_RAN, fenced_like, find_for_work_blocking, log_refusal, never_ran,
};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::ProcessTree;
use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use super::service::ProjectsError;

/// Maximum collision suffixes tried when claiming `<dataDir>/projects/<slug>` (`-2` .. `-100`).
pub const MAX_NAMED_FOLDER_ATTEMPTS: usize = 100;

/// Subfolder under `<dataDir>` that holds title-only projects (v1 `ManagedProjectFolders.ts:449`).
pub const NAMED_PROJECTS_DIR_NAME: &str = "projects";

const GIT_QUICK_TIMEOUT: Duration = Duration::from_secs(10);
const GIT_COMMIT_TIMEOUT: Duration = Duration::from_secs(30);

const ICON_BACKGROUNDS: [&str; 15] = [
    "#dc2626", "#ea580c", "#d97706", "#16a34a", "#059669", "#0d9488", "#0891b2", "#0284c7",
    "#2563eb", "#4f46e5", "#7c3aed", "#9333ea", "#c026d3", "#db2777", "#e11d48",
];

static WINDOWS_RESERVED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(con|prn|aux|nul|com[1-9]|lpt[1-9])$").expect("valid pattern"));
static COMMIT_IDENTITY_ERROR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)identity unknown|tell me who you are|no (name|email) was given")
        .expect("valid pattern")
});

/// v1 `isWindowsReservedFileName` (`packages/shared/src/path.ts:108-110`).
pub fn is_windows_reserved_file_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end();
    WINDOWS_RESERVED.is_match(&stem.to_ascii_lowercase())
}

/// v1 `foldLatinDiacritics` (`packages/shared/src/path.ts:112-151`): folds accented and special
/// Latin letters to ASCII; other scripts pass through.
pub fn fold_latin_diacritics(text: &str) -> String {
    let mut pre = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            'Ŀ' => pre.push('L'),
            'ŀ' => pre.push('l'),
            'ŉ' => pre.push('n'),
            'Đ' => pre.push('D'),
            'đ' => pre.push('d'),
            'Ð' => pre.push('D'),
            'ð' => pre.push('d'),
            'ß' => pre.push_str("ss"),
            'ẞ' => pre.push_str("SS"),
            'Ł' => pre.push('L'),
            'ł' => pre.push('l'),
            'Ø' => pre.push('O'),
            'ø' => pre.push('o'),
            'Æ' => pre.push_str("AE"),
            'æ' => pre.push_str("ae"),
            'Œ' => pre.push_str("OE"),
            'œ' => pre.push_str("oe"),
            'Þ' => pre.push_str("TH"),
            'þ' => pre.push_str("th"),
            'Ħ' => pre.push('H'),
            'ħ' => pre.push('h'),
            'ı' => pre.push('i'),
            'ĸ' => pre.push('q'),
            'Ŋ' => pre.push('N'),
            'ŋ' => pre.push('n'),
            'Ŧ' => pre.push('T'),
            'ŧ' => pre.push('t'),
            other => pre.push(other),
        }
    }
    pre.nfkd()
        .filter(|&c| !('\u{0300}'..='\u{036f}').contains(&c))
        .collect()
}

/// v1 `newProjectFolderName` (`packages/shared/src/path.ts:153-163`).
pub fn new_project_folder_name(name: &str) -> String {
    let folded = fold_latin_diacritics(name).to_lowercase();
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in folded.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            slug.push(ch);
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    if slug.len() > 64 {
        slug.truncate(64);
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        return "project".to_owned();
    }
    if is_windows_reserved_file_name(&slug) {
        format!("{slug}-project")
    } else {
        slug
    }
}

fn escape_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// v1 `namedProjectIconSvg` (`ManagedProjectFolders.ts:183-200`).
pub fn named_project_icon_svg(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let initials_from_words: String = words
        .iter()
        .take(2)
        .filter_map(|w| w.chars().next())
        .flat_map(char::to_uppercase)
        .collect();
    let initials = if !initials_from_words.is_empty() {
        initials_from_words
    } else if let Some(first) = name.trim().chars().next() {
        first.to_string()
    } else {
        "?".to_owned()
    };
    let mut hash: u32 = 0;
    for ch in name.chars() {
        hash = hash.wrapping_mul(31).wrapping_add(ch as u32);
    }
    let background = ICON_BACKGROUNDS[(hash as usize) % ICON_BACKGROUNDS.len()];
    let font_size = if initials.chars().count() > 1 { 26 } else { 32 };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 64 64\">\n  <rect width=\"64\" height=\"64\" rx=\"14\" fill=\"{background}\"/>\n  <text x=\"32\" y=\"32\" dy=\"0.35em\" text-anchor=\"middle\" font-family=\"ui-sans-serif, system-ui, -apple-system, sans-serif\" font-size=\"{font_size}\" font-weight=\"600\" fill=\"#ffffff\">{}</text>\n</svg>\n",
        escape_xml(&initials)
    )
}

/// v1 `namedProjectReadme` (`ManagedProjectFolders.ts:202-211`).
pub fn named_project_readme(name: &str) -> String {
    format!(
        "<img src=\"assets/icon.svg\" width=\"64\" height=\"64\" alt=\"\">\n\n# {name}\n\nCreated in GOAT.\n"
    )
}

/// v1 `describeCommitFailure` (`ManagedProjectFolders.ts:213-222`).
pub fn describe_commit_failure(stderr: &str) -> String {
    if COMMIT_IDENTITY_ERROR.is_match(stderr) {
        return "Git has no name or email on this machine. Set user.name and user.email, then commit."
            .to_owned();
    }
    stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("Git could not make the first commit.")
        .to_owned()
}

/// Result of claiming and scaffolding a title-only project folder.
#[derive(Debug, Clone)]
pub struct ScaffoldOutcome {
    pub workspace_root: PathBuf,
    pub commit_error: Option<String>,
}

fn folder_err(detail: impl Into<String>) -> ProjectsError {
    ProjectsError::Operation {
        operation: "create-named-project",
        project_id: None,
        detail: detail.into(),
    }
}

/// Atomically claim a free directory `<root>/<slug>` (or `<slug>-2` .. `<slug>-100`).
pub fn claim_named_folder(
    named_projects_root: &Path,
    name: &str,
) -> Result<PathBuf, ProjectsError> {
    fs::create_dir_all(named_projects_root)
        .map_err(|e| folder_err(format!("Failed to create the project folder: {e}")))?;
    let slug = new_project_folder_name(name);
    for attempt in 1..=MAX_NAMED_FOLDER_ATTEMPTS {
        let candidate_name = if attempt == 1 {
            slug.clone()
        } else {
            format!("{slug}-{attempt}")
        };
        let candidate = named_projects_root.join(&candidate_name);
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(folder_err(format!(
                    "Failed to create the project folder: {e}"
                )));
            }
        }
    }
    Err(folder_err(format!(
        "Every folder name for \"{slug}\" is taken."
    )))
}

struct GitOutput {
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
}

enum GitRunError {
    MissingExecutable,
    Failed(String),
}

/// Inherited Git repository selectors that would redirect `git init/add/commit` away from the new
/// managed project folder (v1 `VcsProcess.ts:159-181`, `worktree/git.rs:44-52`).
const REPOSITORY_SELECTORS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_QUARANTINE_PATH",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

fn run_git(
    git_bin: Option<&Path>,
    cwd: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<GitOutput, GitRunError> {
    let program = git_bin.unwrap_or_else(|| Path::new("git"));
    let not_started = |e: io::Error| {
        log_refusal("git", &e);
        if e.kind() == io::ErrorKind::NotFound {
            GitRunError::MissingExecutable
        } else {
            GitRunError::Failed(format!("Failed to start git: {e}"))
        }
    };
    let found = find_for_work_blocking(program, cwd, &[]).map_err(not_started)?;
    let is_fenced = found.fence.is_some();
    let mut cmd = Command::new(&found.path);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    cmd.no_console_window();
    for var in REPOSITORY_SELECTORS {
        cmd.env_remove(var);
    }
    cmd.args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LANGUAGE", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let (child, tree) = match found.fence {
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        None => ProcessTree::spawn_std(&mut cmd, |cmd| {
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
        }),
        Some(request) => fenced_like(request, &found.path, false, &cmd)
            .spawn_std()
            .and_then(goat2_engine_api::vault_fence::StartingStdChild::confirm_blocking)
            .map(|child| (child, ProcessTree::default())),
    }
    .map_err(not_started)?;
    let output = finish_git(child, &tree, timeout)?;
    if never_ran(is_fenced, output.exit_code) {
        return Err(GitRunError::Failed(format!(
            "Failed to start git: {NEVER_RAN}"
        )));
    }
    Ok(output)
}

/// Reads a started git to its end, and stops it at `timeout`. `tree` is its process tree on Windows,
/// where there are no process groups.
fn finish_git(
    mut child: std::process::Child,
    tree: &ProcessTree,
    timeout: Duration,
) -> Result<GitOutput, GitRunError> {
    #[cfg(unix)]
    let group_guard = crate::worktree::git::GroupGuard::new(Some(child.id()));
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    #[cfg(unix)]
                    drop(group_guard);
                    tree.close();
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_reader.join();
                    let _ = err_reader.join();
                    return Err(GitRunError::Failed(format!(
                        "Git timed out after {} seconds.",
                        timeout.as_secs()
                    )));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                #[cfg(unix)]
                drop(group_guard);
                tree.close();
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(GitRunError::Failed(format!("Failed to wait for git: {e}")));
            }
        }
    };
    // Kill any lingering helper processes in the group so pipe readers cannot hang after git exits.
    #[cfg(unix)]
    drop(group_guard);
    tree.close();
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok(GitOutput {
        exit_code: status.code(),
        stdout,
        stderr,
    })
}

fn map_git_error(err: GitRunError) -> ProjectsError {
    match err {
        GitRunError::MissingExecutable => {
            folder_err("Git isn't installed on this machine. Install Git to create a project.")
        }
        GitRunError::Failed(msg) => folder_err(msg),
    }
}

const GIT_MISSING_FALLBACK_WARNING: &str = "Git isn't installed on this machine. Created the project folder without Git; install Git later for branches and commits.";

fn scaffold_repository(
    cwd: &Path,
    name: &str,
    git_bin: Option<&Path>,
) -> Result<Option<String>, ProjectsError> {
    fs::write(cwd.join("README.md"), named_project_readme(name))
        .map_err(|e| folder_err(format!("Failed to write README.md: {e}")))?;
    let assets_dir = cwd.join("assets");
    fs::create_dir_all(&assets_dir)
        .map_err(|e| folder_err(format!("Failed to create assets folder: {e}")))?;
    fs::write(assets_dir.join("icon.svg"), named_project_icon_svg(name))
        .map_err(|e| folder_err(format!("Failed to write assets/icon.svg: {e}")))?;

    let branch = match run_git(
        git_bin,
        cwd,
        &["config", "--get", "init.defaultBranch"],
        GIT_QUICK_TIMEOUT,
    ) {
        Ok(out) if out.exit_code == Some(0) => {
            let trimmed = out.stdout.trim();
            if trimmed.is_empty() {
                "main".to_owned()
            } else {
                trimmed.to_owned()
            }
        }
        Ok(_) => "main".to_owned(),
        Err(GitRunError::MissingExecutable) => {
            return Ok(Some(GIT_MISSING_FALLBACK_WARNING.to_owned()));
        }
        Err(_) => "main".to_owned(),
    };

    let init_flag = format!("--initial-branch={branch}");
    let init = match run_git(git_bin, cwd, &["init", &init_flag], GIT_QUICK_TIMEOUT) {
        Ok(out) => out,
        Err(GitRunError::MissingExecutable) => {
            return Ok(Some(GIT_MISSING_FALLBACK_WARNING.to_owned()));
        }
        Err(err) => return Err(map_git_error(err)),
    };
    if init.exit_code != Some(0) {
        return Err(folder_err(format!(
            "Failed to initialize Git repository: {}",
            init.stderr.trim()
        )));
    }

    let add = run_git(
        git_bin,
        cwd,
        &[
            "-c",
            "core.safecrlf=false",
            "add",
            "--force",
            "--",
            "README.md",
            "assets/icon.svg",
        ],
        GIT_QUICK_TIMEOUT,
    )
    .map_err(map_git_error)?;
    if add.exit_code != Some(0) {
        return Err(folder_err(format!(
            "Failed to stage initial project files: {}",
            add.stderr.trim()
        )));
    }

    let commit_error = match run_git(
        git_bin,
        cwd,
        &["commit", "--message", "Initial commit"],
        GIT_COMMIT_TIMEOUT,
    ) {
        Ok(out) if out.exit_code == Some(0) => None,
        Ok(out) => Some(describe_commit_failure(&out.stderr)),
        Err(GitRunError::MissingExecutable) => Some(GIT_MISSING_FALLBACK_WARNING.to_owned()),
        Err(GitRunError::Failed(msg)) => Some(msg),
    };
    Ok(commit_error)
}

/// Claim a free folder under `named_projects_root` and scaffold a Git repository in it.
/// Cleans up the newly created folder if scaffolding fails.
pub fn claim_and_scaffold(
    named_projects_root: &Path,
    title: &str,
    git_bin: Option<&Path>,
) -> Result<ScaffoldOutcome, ProjectsError> {
    let workspace_root = claim_named_folder(named_projects_root, title)?;
    match scaffold_repository(&workspace_root, title, git_bin) {
        Ok(commit_error) => Ok(ScaffoldOutcome {
            workspace_root,
            commit_error,
        }),
        Err(err) => {
            let _ = fs::remove_dir_all(&workspace_root);
            Err(err)
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use goat2_host_testkit::held_git::HeldGit;

    fn start(held: &HeldGit) -> (std::process::Child, ProcessTree) {
        let mut git = Command::new("git");
        git.args(held.args())
            .current_dir(held.dir())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        ProcessTree::spawn_std(&mut git, |git| git.spawn()).unwrap()
    }
    #[test]
    fn a_timed_out_git_returns_and_leaves_nothing_running() {
        let held = HeldGit::waiting();
        let (git, tree) = start(&held);
        let pid = held.started();
        let began = Instant::now();
        assert!(finish_git(git, &tree, Duration::from_millis(200)).is_err());
        assert!(
            began.elapsed() < Duration::from_secs(20),
            "the limit did not hold"
        );
        assert!(held.ends(pid), "git's process outlived its limit");
    }

    #[test]
    fn a_process_holding_the_output_does_not_hold_the_project() {
        let held = HeldGit::leaving(true);
        let (git, tree) = start(&held);
        held.started();
        let began = Instant::now();
        assert!(finish_git(git, &tree, Duration::from_secs(30)).is_ok());
        assert!(
            began.elapsed() < Duration::from_secs(20),
            "the project waited for it"
        );
    }
}
