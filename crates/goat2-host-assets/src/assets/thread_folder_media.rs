//! Images, video, audio and PDF that another live thread on this host keeps, opened from the asking
//! thread's chat.
//!
//! An assistant reply can embed or link a file by its absolute path in another thread's folder. Every
//! thread here belongs to the same owner, and the owner's app can already ask for any thread's
//! blobs by naming that thread, so opening the file adds no reach. What is served stays narrow:
//! - a media file directly in `threads/<owner>/blobs/`, or anywhere in `threads/<owner>/artifacts/`;
//! - the asking thread and the owning thread both have a live card, checked again for the owner
//!   when the URL is served;
//! - blobs go through [AssetSource::ThreadMediaFile] as the owning thread's own files do, artifacts
//!   through [AssetSource::HostMediaFile] under the owning thread's scope: sensitive names, links,
//!   extra hard links and bytes that are not the named type are refused.
//!
//! The rest of the data folder (cards, logs, databases, secrets, provider state) keeps the refusal of
//! [crate::files::policy]. `can_serve_viewed_image_path` does not use this module: an engine's image
//! that lives in another thread is still copied into the thread that shows it.

use std::path::{Path, PathBuf};

use goat2_contracts::ThreadId;
use goat2_contracts::mcp_app::AssetUrl;

use crate::files::{paths, thread_refs};

use super::agent_files::strip_verbatim;
use super::link_count::link_count;
use super::{AssetService, AssetSource, content_type_for_path, thread_folder};

/// Who may open another thread's media.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OtherThreads {
    /// The owner's own app or paired phone.
    Any,
    /// A paired machine: only a path that the asking thread's own assistant or tool output names in
    /// full. Naming a folder above it is not enough.
    Named,
}

enum Area {
    Blobs,
    Artifacts,
}

struct Located {
    owner: ThreadId,
    area: Area,
    path: PathBuf,
    /// The names of `path` below the threads folder.
    names: Vec<String>,
}

/// A type a chat shows or plays. The bytes are checked against it when the file is opened.
fn is_media(content_type: &str) -> bool {
    content_type == "application/pdf"
        || ["image/", "video/", "audio/"]
            .iter()
            .any(|kind| content_type.starts_with(kind))
}

fn same_name(a: &str, b: &str, windows: bool) -> bool {
    a == b || (windows && a.to_lowercase() == b.to_lowercase())
}

/// The names of `path` below `base`, or `None` when it is not below it. Windows compares without case
/// and without a verbatim prefix, and refuses a `:` in a name (an alternate data stream).
pub(super) fn names_below(path: &str, base: &str, windows: bool) -> Option<Vec<String>> {
    let split = |raw: &str| -> Vec<String> {
        if windows {
            strip_verbatim(&raw.replace('/', "\\"))
                .split('\\')
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect()
        } else {
            raw.split('/')
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect()
        }
    };
    let (path, base) = (split(path), split(base));
    if base.is_empty()
        || path.len() <= base.len()
        || !path
            .iter()
            .zip(&base)
            .all(|(a, b)| same_name(a, b, windows))
    {
        return None;
    }
    let below = path[base.len()..].to_vec();
    (!windows || below.iter().all(|name| !name.contains(':'))).then_some(below)
}

/// Whether `resolved` below `base` is the very file that `asked` names: no link on the way, not even to
/// another file of the same folder.
pub(super) fn is_asked_file(asked: &[String], resolved: &str, base: &str, windows: bool) -> bool {
    names_below(resolved, base, windows).is_some_and(|names| {
        names.len() == asked.len()
            && names
                .iter()
                .zip(asked)
                .all(|(a, b)| same_name(a, b, windows))
    })
}

impl AssetService {
    /// A URL for a media file another live thread keeps, or `None` when `requested` is no such file: the
    /// caller then answers with its own refusal.
    pub(super) fn mint_other_thread_media(
        &self,
        viewer: &ThreadId,
        requested: &str,
        rule: OtherThreads,
    ) -> Option<AssetUrl> {
        self.store.card(viewer)?;
        let Located {
            owner,
            area,
            path,
            names,
        } = self.locate_thread_media(requested)?;
        if rule == OtherThreads::Named && owner != *viewer {
            let home = paths::home_dir();
            let exact = std::slice::from_ref(&path);
            if self
                .thread_referenced_roots(viewer, exact, home.as_deref())
                .is_empty()
            {
                return None;
            }
        }
        let path = path.to_str()?;
        match area {
            Area::Blobs => self
                .mint(AssetSource::ThreadMediaFile {
                    thread_id: owner,
                    path: path.to_owned(),
                })
                .ok(),
            Area::Artifacts => self.mint_artifact_media(&owner, path, &names),
        }
    }

    /// [Self::mint_other_thread_media] for a path that a client shortened because it lies below the
    /// thread's working folder (a bot often works in the home folder, which holds GOAT's data). The
    /// asking thread's own media is found this way too.
    pub(super) fn mint_shortened_thread_media(
        &self,
        viewer: &ThreadId,
        cwd: &str,
        relative: &str,
        rule: OtherThreads,
    ) -> Option<AssetUrl> {
        if paths::has_raw_parent_dir_segment(relative) {
            return None;
        }
        let root = paths::normalize_root(cwd).ok()?;
        let (absolute, _) = paths::resolve_within_root(&root, relative)?;
        let absolute = absolute.to_str()?;
        self.mint_thread_media_file(viewer, absolute)
            .ok()
            .or_else(|| self.mint_other_thread_media(viewer, absolute, rule))
    }

    /// The live thread and the folder in it that `requested` names, decided by its text alone.
    fn locate_thread_media(&self, requested: &str) -> Option<Located> {
        let path = thread_refs::lexical_absolute(requested, paths::home_dir().as_deref())?;
        if !is_media(content_type_for_path(&path)) {
            return None;
        }
        let text = path.to_str()?;
        let below = |base: &Path| names_below(text, base.to_str()?, cfg!(windows));
        let names = below(&paths::lexical(&self.threads_dir))
            .or_else(|| below(&std::fs::canonicalize(&self.threads_dir).ok()?))?;
        let area = match names.get(1)?.as_str() {
            "blobs" if names.len() == 3 => Area::Blobs,
            "artifacts" if names.len() >= 3 => Area::Artifacts,
            _ => return None,
        };
        let owner = ThreadId::new(names[0].as_str());
        thread_folder(&self.threads_dir, &owner)?;
        self.store.card(&owner)?;
        Some(Located {
            owner,
            area,
            path,
            names,
        })
    }

    fn mint_artifact_media(
        &self,
        owner: &ThreadId,
        path: &str,
        names: &[String],
    ) -> Option<AssetUrl> {
        let (source, file, name, mime) =
            self.prepare_host_media_source("", path, Some(owner)).ok()?;
        let AssetSource::HostMediaFile { canonical_path, .. } = &source else {
            return None;
        };
        let threads = std::fs::canonicalize(&self.threads_dir).ok()?;
        let resolved = canonical_path.to_str()?;
        if !is_asked_file(names, resolved, threads.to_str()?, cfg!(windows))
            || link_count(&file).ok()? != 1
        {
            return None;
        }
        self.mint_opened(source, file, name, mime).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::{is_asked_file, names_below};

    #[test]
    fn names_below_compares_whole_names() {
        let below = |path, base| names_below(path, base, false);
        assert_eq!(
            below("/d/threads/t/blobs/a.png", "/d/threads").unwrap(),
            ["t", "blobs", "a.png"]
        );
        assert_eq!(below("/d/threads2/t/blobs/a.png", "/d/threads"), None);
        assert_eq!(below("/D/threads/t/blobs/a.png", "/d/threads"), None);
        assert_eq!(below("/d/threads", "/d/threads"), None);
        assert_eq!(below("/d/threads/t", ""), None);
    }

    #[test]
    fn names_below_reads_windows_spellings() {
        let below = |path, base| names_below(path, base, true);
        let want = ["t", "blobs", "a.png"];
        for path in [
            r"C:\Data\threads\t\blobs\a.png",
            r"c:\data\THREADS\t\blobs\a.png",
            "C:/Data/threads/t/blobs/a.png",
            r"\\?\C:\Data\threads\t\blobs\a.png",
        ] {
            for base in [r"C:\Data\threads", r"\\?\C:\Data\threads"] {
                assert_eq!(below(path, base).unwrap(), want, "{path} below {base}");
            }
        }
        for path in [
            r"C:\Data\threads2\t\blobs\a.png",
            r"D:\Data\threads\t\blobs\a.png",
            r"\\server\Data\threads\t\blobs\a.png",
            r"C:\Data\threads\t\blobs\card.json:a.png",
        ] {
            assert_eq!(below(path, r"C:\Data\threads"), None, "{path}");
        }
    }

    #[test]
    fn a_link_to_a_file_beside_it_is_another_file() {
        let base = r"C:\Data\threads";
        let asked = names_below(r"c:\data\threads\t\blobs\a.png", base, true).unwrap();
        let is = |resolved| is_asked_file(&asked, resolved, base, true);
        assert!(is(r"\\?\C:\Data\threads\T\blobs\A.png"));
        assert!(!is(r"C:\Data\threads\t\blobs\b.pdf"));
        assert!(!is(r"C:\Data\threads\t\blobs\sub\a.png"));
        assert!(!is(r"C:\Data\secrets\a.png"));
        assert!(!is_asked_file(&["a.png".into()], "/d/A.png", "/d", false));
    }
}
