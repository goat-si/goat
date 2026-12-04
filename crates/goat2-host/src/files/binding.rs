//! Process-local, thread-scoped workspace identities.
use goat2_contracts::{ThreadCard, ThreadId, WorktreePreparation};
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub(crate) fn token(
    secret: &[u8; 32],
    thread: &ThreadId,
    generation: &str,
    identity: (u64, u64),
) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts any key");
    for part in ["goat-workspace-binding-v1", thread.as_str(), generation] {
        mac.update(&(part.len() as u64).to_be_bytes());
        mac.update(part.as_bytes());
    }
    mac.update(&identity.0.to_be_bytes());
    mac.update(&identity.1.to_be_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn matches(expected: &str, actual: &str) -> bool {
    expected.len() == actual.len()
        && expected
            .bytes()
            .zip(actual.bytes())
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

#[cfg(unix)]
pub(crate) struct Authorized {
    pub cwd: String,
    pub root: std::os::fd::OwnedFd,
    pub lease: crate::worktree::lease::SharedHold,
}

#[cfg(unix)]
pub(crate) async fn authorize(card: &ThreadCard, expected: &str) -> Result<Authorized, ()> {
    if card.kind != goat2_contracts::ThreadKind::User && card.workspace.is_none() {
        return Err(());
    }
    if card.workspace.as_ref().is_some_and(|w| {
        w.preparation.is_some() && w.preparation != Some(WorktreePreparation::Ready)
    }) {
        return Err(());
    }
    let cwd = crate::worktree::wiring::resolve_existing_thread_cwd(card).map_err(|_| ())?;
    let requested = super::paths::lexical_root(expected).ok_or(())?;
    if Some(requested) != super::paths::lexical_root(&cwd) {
        return Err(());
    }
    let workspace = card
        .workspace
        .as_ref()
        .filter(|w| w.worktree_path.is_some());
    let named = if workspace.is_some() {
        let path = std::path::Path::new(&cwd);
        std::fs::canonicalize(path.parent().ok_or(())?)
            .map_err(|_| ())?
            .join(path.file_name().ok_or(())?)
    } else {
        std::fs::canonicalize(&cwd).map_err(|_| ())?
    };
    let root = super::anchored::open_root(&named).map_err(|_| ())?;
    let lease = crate::worktree::lease::try_share(&named).map_err(|_| ())?;
    if let Some(workspace) = workspace {
        let git = crate::worktree::git::Git::default();
        let project = std::path::Path::new(&workspace.root);
        let common = git
            .stdout(
                "workspace.binding",
                project,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .await
            .map_err(|_| ())?;
        let entries = crate::worktree::list::list_worktrees(&git, "workspace.binding", project)
            .await
            .map_err(|_| ())?;
        let registered = std::fs::canonicalize(project).ok().as_ref() != Some(&named)
            && entries.into_iter().any(|entry| {
                !entry.bare
                    && !entry.prunable
                    && entry
                        .path
                        .parent()
                        .and_then(|p| std::fs::canonicalize(p).ok())
                        .zip(entry.path.file_name())
                        .is_some_and(|(p, n)| p.join(n) == named)
            });
        if !registered
            || !crate::worktree::attach::linked_checkout_backlinks(
                &root,
                &named,
                std::path::Path::new(&common),
            )
        {
            return Err(());
        }
    }
    let now = super::anchored::open_root(&named).map_err(|_| ())?;
    if !super::anchored::same_folder(&root, &now).map_err(|_| ())? {
        return Err(());
    }
    Ok(Authorized { cwd, root, lease })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn copied_git_pointer_before_first_read_is_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let worktree = dir.path().join("worktree");
        let original = dir.path().join("original");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .current_dir(&repo)
                    .args(args)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init"]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "base",
        ]);
        git(&[
            "worktree",
            "add",
            "-b",
            "fixture",
            worktree.to_str().unwrap(),
        ]);
        let pointer = std::fs::read(worktree.join(".git")).unwrap();
        std::fs::rename(&worktree, &original).unwrap();
        std::fs::create_dir(&worktree).unwrap();
        std::fs::write(worktree.join(".git"), pointer).unwrap();
        let mut card: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        card.workspace = Some(serde_json::from_value(serde_json::json!({"mode":"worktree", "root":repo,
            "worktreePath":worktree, "branch":"fixture", "baseRef":null, "managed":true, "preparation":"ready"})).unwrap());
        assert!(
            authorize(&card, worktree.to_str().unwrap()).await.is_err(),
            "a copied Git pointer is not proof of the original checkout"
        );
    }
}
