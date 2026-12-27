//! Only the authenticated screen.run entry point grants screenshot destinations.
//! A relay, code cell, REPL or unbound task has no filesystem authority by default.

use goat2_host_kit::data_folders::{DataFolderGuard, GuardedFolders};
use std::io::Write;
use std::path::{Path, PathBuf};

struct Roots {
    workspace: Option<PathBuf>,
    scratch: Option<PathBuf>,
}

tokio::task_local! { static ROOTS: Roots; }

/// Reuse only already admitted canonical directories. In particular, the
/// thread's agent-downloads bucket is never selected by list position.
pub async fn scope<F: Future>(
    workspace: Option<&Path>,
    scratch: Option<&Path>,
    admitted: &[PathBuf],
    run: F,
) -> F::Output {
    let checked = |candidate: Option<&Path>| {
        let path = candidate?.canonicalize().ok()?;
        #[cfg(windows)]
        let path = PathBuf::from(super::upload_guard::strip_verbatim(&path.to_string_lossy()));
        admitted.contains(&path).then_some(path)
    };
    let roots = Roots {
        workspace: checked(workspace),
        scratch: checked(scratch),
    };
    ROOTS.scope(roots, run).await
}

pub(super) struct Destination {
    root: PathBuf,
    relative: PathBuf,
    pub(super) jpeg: bool,
}

impl Destination {
    pub(super) fn resolve(name: &str) -> Option<Self> {
        let jpeg = name.ends_with(".jpg") || name.ends_with(".jpeg");
        if name.is_empty()
            || name.len() > 4096
            || name.chars().any(char::is_control)
            || !(jpeg || name.ends_with(".png"))
        {
            return None;
        }
        let path = Path::new(name);
        ROOTS
            .try_with(|roots| {
                let (root, relative) = if path.is_absolute() {
                    [roots.workspace.as_ref(), roots.scratch.as_ref()]
                        .into_iter()
                        .flatten()
                        .find_map(|dir| Some((dir, path.strip_prefix(dir).ok()?)))?
                } else {
                    (roots.workspace.as_ref()?, path)
                };
                let parts = goat2_host_kit::anchored::plain_names(relative)?;
                if parts.is_empty()
                    || parts.iter().any(|part| part.eq_ignore_ascii_case(".git"))
                    || super::upload_guard::is_sensitive_upload_path(relative)
                {
                    return None;
                }
                Some(Self {
                    root: root.clone(),
                    relative: relative.to_owned(),
                    jpeg,
                })
            })
            .ok()?
    }

    pub(super) fn path(&self) -> PathBuf {
        self.root.join(&self.relative)
    }

    pub(super) fn write(&self, image: &[u8]) -> Result<(), ()> {
        let guard = DataFolderGuard::new(GuardedFolders::default()).map_err(|_| ())?;
        let mut output = guard
            .create_private(&self.root, &self.relative)
            .map_err(|_| ())?;
        output.file().write_all(image).map_err(|_| ())?;
        output.commit().map_err(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_new_image_files_in_existing_admitted_directories() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("project");
        let scratch = dir.path().join("scratch");
        let downloads = dir.path().join("downloads");
        for path in [&workspace, &scratch, &downloads] {
            std::fs::create_dir(path).unwrap();
        }
        let allowed = [&workspace, &scratch, &downloads].map(|p| p.canonicalize().unwrap());
        let resolve = Destination::resolve;
        assert!(resolve("example.png").is_none());
        scope(Some(&workspace), Some(&scratch), &allowed, async {
            for name in [
                "../outside.png",
                "bad.txt",
                "bad.gif",
                "jpg",
                "../outside.jpg",
                "folder/../../bad.png",
                ".git/hidden.png",
            ] {
                assert!(resolve(name).is_none());
            }
            assert!(resolve(allowed[2].join("a.png").to_str().unwrap()).is_none());
            assert!(resolve("missing/b.png").unwrap().write(b"no").is_err());
            assert!(!workspace.join("missing").exists());
            for (name, jpeg) in [("a.png", false), ("a.jpg", true), ("a.jpeg", true)] {
                assert_eq!(resolve(name).unwrap().jpeg, jpeg, "{name}");
            }
            for path in [
                PathBuf::from("a.png"),
                PathBuf::from("a.jpg"),
                allowed[1].join("b.png"),
            ] {
                let output = resolve(path.to_str().unwrap()).unwrap();
                output.write(b"first").unwrap();
                assert!(output.write(b"second").is_err());
                assert_eq!(std::fs::read(output.path()).unwrap(), b"first");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    assert_eq!(
                        std::fs::metadata(output.path())
                            .unwrap()
                            .permissions()
                            .mode()
                            & 0o077,
                        0
                    );
                }
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                symlink(&downloads, workspace.join("link")).unwrap();
                symlink(downloads.join("out.png"), workspace.join("leaf.png")).unwrap();
                for name in ["link/out.png", "leaf.png"] {
                    assert!(resolve(name).unwrap().write(b"no").is_err());
                }
                assert!(!downloads.join("out.png").exists());
            }
        })
        .await;
    }
}
