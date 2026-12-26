//! What a [VaultFencePolicy] says about one session: the folders it works in, and the startup files it must not change.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::paths::{Found, holds, real_path};
use super::plan::{cannot, deepest_above, entry_itself, find, step_path};
use super::{FenceMount, FenceRefusal, FenceUnavailable, VaultFencePolicy};

/// Most links followed from a startup file whose target is missing.
const MAX_LINKS: usize = 40;

/// What the startup files of a policy are now.
#[derive(Default)]
pub(super) struct Startup {
    /// Existing files and folders, resolved.
    pub(super) protected: BTreeSet<PathBuf>,
    /// Every name of a startup file, existing or not, below resolved folders.
    pub(super) names: BTreeSet<PathBuf>,
    /// Missing folders above a missing name.
    pub(super) parents: BTreeSet<PathBuf>,
}

/// must_stay_writable tells of a resolved folder that a session cannot do without, such as the home folder. On Linux
/// an agent can create a missing startup file as a link to one. Only the link is then protected.
pub(super) fn startup(
    policy: &VaultFencePolicy,
    must_stay_writable: impl Fn(&Path) -> bool,
) -> Result<Startup, FenceRefusal> {
    let mut out = Startup::default();
    for given in &policy.startup_paths {
        let mut next = given.clone();
        for _ in 0..MAX_LINKS {
            match find(&next)? {
                Found::Missing => match out.add_missing(&next) {
                    Some(target) => next = target,
                    None => break,
                },
                Found::At(real) => {
                    out.names.insert(entry_itself(&next)?);
                    if !must_stay_writable(&real) {
                        out.names.insert(real.clone());
                        out.protected.insert(real);
                    }
                    break;
                }
                // Whoever creates the target creates the startup file.
                Found::BrokenLink(link) => {
                    let target = std::fs::read_link(&link)
                        .map_err(|err| cannot("read the link", &link, &err))?;
                    next = link.parent().unwrap_or(Path::new("/")).join(target);
                    out.names.insert(link);
                }
            }
        }
    }
    Ok(out)
}

/// The missing folders above `given`, a place that is hidden and not there yet, and the name that is still free. Whoever makes one
/// of them as a link decides where a service that starts later puts its socket. Linux cannot keep a name free.
pub(super) fn missing_above(
    given: &Path,
) -> Result<(BTreeSet<PathBuf>, BTreeSet<PathBuf>), FenceRefusal> {
    let mut out = Startup::default();
    let mut next = given.to_path_buf();
    for _ in 0..MAX_LINKS {
        next = match find(&next)? {
            Found::Missing => match out.add_missing(&next) {
                Some(target) => target,
                None => break,
            },
            Found::BrokenLink(link) => {
                let target = std::fs::read_link(&link)
                    .map_err(|err| cannot("read the link", &link, &err))?;
                link.parent().unwrap_or(Path::new("/")).join(target)
            }
            Found::At(_) => break,
        };
    }
    Ok((out.names, out.parents))
}

impl Startup {
    /// The answer is where to go on when a folder above `path` is a link that leads to nothing. Whoever makes what it leads
    /// to makes the startup file.
    fn add_missing(&mut self, path: &Path) -> Option<PathBuf> {
        let above = (path.ancestors().skip(1))
            .find_map(|dir| Some((path.strip_prefix(dir).ok()?, real_path(dir).ok()?)));
        let (rest, folder) = above?;
        if rest.components().any(|part| part == Component::ParentDir) {
            return None;
        }
        let mut parts = rest.components();
        let link = folder.join(parts.next()?);
        if let Ok(target) = std::fs::read_link(&link) {
            self.names.insert(link);
            return Some(folder.join(target).join(parts.as_path()));
        }
        let name = folder.join(rest);
        let parents = name.ancestors().skip(1).take_while(|dir| **dir != folder);
        self.parents.extend(parents.map(Path::to_path_buf));
        self.names.insert(name);
        None
    }
}

/// A link that is, or lies in, a data folder, and a resolved path it makes the fence hide or protect.
#[derive(Clone)]
pub(super) struct Leading {
    pub(super) link: PathBuf,
    pub(super) target: PathBuf,
}

/// Refuse when the fence would take a work folder away, or something in it because a link leads there.
pub(super) fn check_workspaces(
    policy: &VaultFencePolicy,
    leading: &[Leading],
    mounts: &[FenceMount],
) -> Result<(), FenceRefusal> {
    let refused = |detail: String| {
        Err(FenceRefusal::new(
            FenceUnavailable::WorkspaceInDataFolder,
            detail,
        ))
    };
    for given in &policy.workspaces {
        let Found::At(workspace) = find(given)? else {
            continue;
        };
        if let Some(Leading { link, .. }) =
            (leading.iter()).find(|to| to.target != workspace && holds(&workspace, &to.target))
        {
            return refused(format!("{link:?} leads into the work folder {given:?}"));
        }
        let above = deepest_above(mounts, &workspace);
        let is_hidden = matches!(
            above,
            Some(FenceMount::Cover { .. } | FenceMount::Hide { .. })
        );
        let is_read_only = matches!(
            above,
            Some(
                FenceMount::Protect { .. }
                    | FenceMount::Show {
                        read_only: true,
                        ..
                    }
            )
        );
        let leads_here =
            |to: &&Leading| above.is_some_and(|step| holds(&to.target, step_path(step)));
        match leading.iter().find(leads_here) {
            Some(Leading { link, .. }) if is_hidden || is_read_only => {
                return refused(format!("{link:?} leads to the work folder {given:?}"));
            }
            _ if is_hidden => {
                return refused(format!("the work folder {given:?} is one GOAT hides"));
            }
            _ => {}
        }
    }
    Ok(())
}
