//! Git's own folder of a worktree, with real repositories in a scratch folder.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::*;

/// Run git without the settings of this machine.
fn git(folder: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .current_dir(folder)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?}: {said}");
}

const MANAGED: &str = ".goat2/repos/github.com/owner/tool--0123456789ab.git";
const WORKTREE: &str = ".goat2/worktrees/p/tool-1";

/// A repository with one commit at `code`, GOAT's bare copy of it, and a managed worktree of that copy.
fn repositories() -> Home {
    let home = Home::new();
    let code = home.at("code");
    std::fs::create_dir_all(&code).unwrap();
    git(&code, &["init", "-q"]);
    home.put("code/file.txt", "one");
    git(&code, &["add", "."]);
    git(&code, &["commit", "-q", "-m", "one"]);
    let managed = home.at(MANAGED);
    std::fs::create_dir_all(managed.parent().unwrap()).unwrap();
    git(
        &home.path,
        &[
            "clone",
            "-q",
            "--bare",
            code.to_str().unwrap(),
            managed.to_str().unwrap(),
        ],
    );
    let worktree = home.at(WORKTREE);
    git(
        &managed,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "work",
            worktree.to_str().unwrap(),
        ],
    );
    home
}

fn git_folder(
    home: &Home,
    work_tree: &str,
    repository: Option<&str>,
) -> Result<PathBuf, FolderRefusal> {
    let guard = home.guard();
    let root = guard.check_root(&home.at(work_tree))?;
    let repository = repository.map(|repository| home.at(repository));
    let folder = guard.git_folder(&root, repository.as_deref())?;
    Ok(folder.path().to_path_buf())
}

/// Copy the index of a work tree as a snapshot does.
fn copy_of_the_index(home: &Home, work_tree: &str) -> PathBuf {
    let guard = home.guard();
    let root = guard.check_root(&home.at(work_tree)).unwrap();
    let folder = guard.git_folder(&root, None).unwrap();
    let mut index = guard
        .open_in(&folder, Path::new("index"), Access::Read)
        .unwrap();
    let copy = home.at("ws/index-copy");
    let _ = std::fs::remove_file(&copy);
    std::io::copy(index.file(), &mut std::fs::File::create(&copy).unwrap()).unwrap();
    copy
}

#[test]
fn the_index_of_a_managed_worktree_is_found_and_copied() {
    let home = repositories();
    let own = home.at(MANAGED).join("worktrees/tool-1");
    assert_eq!(git_folder(&home, WORKTREE, None).unwrap(), own);
    assert_eq!(git_folder(&home, WORKTREE, Some(MANAGED)).unwrap(), own);
    home.put(&format!("{WORKTREE}/new.txt"), "new");
    git(&home.at(WORKTREE), &["add", "new.txt"]);
    let copy = copy_of_the_index(&home, WORKTREE);
    assert_eq!(
        std::fs::read(&copy).unwrap(),
        std::fs::read(own.join("index")).unwrap()
    );
    // Git can use it.
    let listed = Command::new("git")
        .current_dir(home.at(WORKTREE))
        .env("GIT_INDEX_FILE", &copy)
        .args(["ls-files"])
        .output()
        .unwrap();
    assert_eq!(listed.stdout, b"file.txt\nnew.txt\n");
}

#[test]
fn an_ordinary_repository_and_its_worktree_work_too() {
    let home = repositories();
    assert_eq!(
        git_folder(&home, "code", Some("code")).unwrap(),
        home.at("code/.git")
    );
    copy_of_the_index(&home, "code");
    let own = home.at("code/.git/worktrees/side");
    git(
        &home.at("code"),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            home.at("side").to_str().unwrap(),
        ],
    );
    for repository in [None, Some("code"), Some("code/.git")] {
        assert_eq!(git_folder(&home, "side", repository).unwrap(), own);
    }
    refused!(
        git_folder(&home, "side", Some(MANAGED)),
        FolderRefusal::NotItsGitFolder
    );
    refused!(
        git_folder(&home, "code", Some(MANAGED)),
        FolderRefusal::NotItsGitFolder
    );
    refused!(git_folder(&home, "ws", None), FolderRefusal::Missing);
    // Git can write relative paths.
    home.put("side/.git", "gitdir: ../code/.git/worktrees/side\n");
    home.put("code/.git/worktrees/side/gitdir", "../../../../side/.git\n");
    assert_eq!(git_folder(&home, "side", None).unwrap(), own);
}

#[test]
fn a_git_file_that_leads_into_a_data_folder_is_refused() {
    let home = repositories();
    // Complete, so that only the place speaks against it.
    let hidden = home.at(".goat2/checkpoints/x.git/worktrees/tool-1");
    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(hidden.join("index"), CANARY).unwrap();
    std::fs::write(hidden.join("commondir"), "../..\n").unwrap();
    let back = format!("{}\n", home.at(WORKTREE).join(".git").display());
    std::fs::write(hidden.join("gitdir"), back).unwrap();
    for target in [
        hidden.display().to_string(),
        "../../../checkpoints/x.git/worktrees/tool-1".to_owned(),
        home.at(".goat2/secrets").display().to_string(),
        home.at(".goat2").display().to_string(),
    ] {
        std::fs::create_dir_all(home.at(".goat2/secrets")).unwrap();
        home.put(&format!("{WORKTREE}/.git"), &format!("gitdir: {target}\n"));
        refused!(
            git_folder(&home, WORKTREE, None),
            FolderRefusal::InDataFolder
        );
    }
}

#[test]
fn a_git_file_that_leads_to_another_repository_is_refused() {
    let home = repositories();
    git(
        &home.at("code"),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            home.at("side").to_str().unwrap(),
        ],
    );
    let point_to = |target: &Path| {
        home.put(
            &format!("{WORKTREE}/.git"),
            &format!("gitdir: {}\n", target.display()),
        );
        git_folder(&home, WORKTREE, None)
    };
    // The repository itself, its bare copy and the worktree of somebody else.
    for target in ["code/.git", MANAGED, "code/.git/worktrees/side", "ws"] {
        refused!(point_to(&home.at(target)), FolderRefusal::NotItsGitFolder);
    }
    // An agent can prepare a repository of its own that names this worktree. Only who knows the right one can tell.
    let other = "code/.git/worktrees/side";
    let back = format!("{}\n", home.at(WORKTREE).join(".git").display());
    home.put(&format!("{other}/gitdir"), &back);
    point_to(&home.at(other)).unwrap();
    refused!(
        git_folder(&home, WORKTREE, Some(MANAGED)),
        FolderRefusal::NotItsGitFolder
    );
    // A folder that says it belongs to a repository in which it does not lie.
    home.put(
        &format!("{other}/commondir"),
        &format!("{}\n", home.at(MANAGED).display()),
    );
    refused!(
        git_folder(&home, WORKTREE, None),
        FolderRefusal::NotItsGitFolder
    );
}

#[test]
fn a_git_file_that_is_no_such_file_is_refused() {
    let home = repositories();
    let long = format!("gitdir: {}\n", "x/".repeat(10_000));
    for text in ["", "gitdir:\n", "somewhere\n", "gitdir: a\nb\n", &long] {
        home.put(&format!("{WORKTREE}/.git"), text);
        refused!(
            git_folder(&home, WORKTREE, None),
            FolderRefusal::NotItsGitFolder
        );
    }
    home.put(
        &format!("{WORKTREE}/.git"),
        "gitdir: /nonexistent/repository\n",
    );
    refused!(git_folder(&home, WORKTREE, None), FolderRefusal::Missing);
    #[cfg(unix)]
    {
        let link = home.at(WORKTREE).join(".git");
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(home.at("code/.git"), link).unwrap();
        refused!(git_folder(&home, WORKTREE, None), FolderRefusal::Link);
    }
}
