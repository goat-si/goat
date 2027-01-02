//! What an app takes of the place its code lies in: a repository archive or a folder of this machine. A stranger
//! wrote it, so its names, sizes and links are checked before a byte is kept.

use std::collections::HashSet;

use goat2_contracts::goat_app::{
    GOAT_APP_MANIFEST_FILE, GOAT_APP_MAX_FILES, GOAT_APP_MAX_MANIFEST_BYTES, GoatAppInvalid,
    GoatAppManifest,
};
use goat2_host_store::apps::{AppFile, folders};

/// Files a place may list, the ones an app does not use included.
pub(super) const MAX_ENTRIES: usize = 20_000;
/// Files named to the person as left out.
const MAX_SKIPPED: usize = 20;

#[derive(Debug)]
pub struct Unpacked {
    pub manifest: GoatAppManifest,
    /// The manifest as its author wrote it, with fields this build does not know.
    pub manifest_text: String,
    pub files: Vec<AppFile>,
    /// The first files of the app's folders that are of no kind an app may hold.
    pub skipped: Vec<String>,
}

pub(super) fn invalid(message: impl Into<String>) -> GoatAppInvalid {
    GoatAppInvalid(message.into())
}

/// Files by their path from the root of the place, with `/` between the parts.
pub(super) trait Place {
    /// The files under `folders`. A folder is empty for the whole place, else it ends in `/`.
    fn names(&mut self, folders: &[String]) -> Result<Vec<String>, GoatAppInvalid>;
    /// One regular file of at most `most` bytes, never the target of a link.
    fn read(&mut self, path: &str, most: u64) -> Result<Vec<u8>, GoatAppInvalid>;
}

pub(super) fn collect(place: &mut impl Place) -> Result<Unpacked, GoatAppInvalid> {
    let manifest = place.read(GOAT_APP_MANIFEST_FILE, GOAT_APP_MAX_MANIFEST_BYTES as u64);
    let manifest =
        manifest.map_err(|_| invalid("there is no readable goat-app.json at the root"))?;
    let manifest_text =
        String::from_utf8(manifest).map_err(|_| invalid("goat-app.json is not UTF-8 text"))?;
    let manifest = GoatAppManifest::parse(manifest_text.as_bytes())?;

    let mut seen = HashSet::new();
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    let mut left = manifest.runtime.bundle_max_bytes;
    for path in place.names(&folders(&manifest))? {
        if !manifest.may_hold(&path) {
            if skipped.len() < MAX_SKIPPED && path != GOAT_APP_MANIFEST_FILE {
                skipped.push(path);
            }
            continue;
        }
        // One file on a Mac or on Windows, two elsewhere.
        if !seen.insert(path.to_lowercase()) {
            return Err(invalid("two files differ only in upper and lower case"));
        }
        if files.len() == GOAT_APP_MAX_FILES {
            return Err(invalid(format!(
                "an app has at most {GOAT_APP_MAX_FILES} files"
            )));
        }
        let bytes = place.read(&path, left)?;
        left -= bytes.len() as u64;
        files.push(AppFile { path, bytes });
    }
    let held = |page: &&str| files.iter().any(|file| file.path == *page);
    if let Some(page) = manifest.pages().find(|page| !held(page)) {
        return Err(invalid(format!("{NO_PAGE}{page}")));
    }
    Ok(Unpacked {
        manifest,
        manifest_text,
        files,
        skipped,
    })
}

const NO_PAGE: &str = "this page of the app is missing: ";

/// Whether the code does not hold a page of the app. Many repositories have the built pages only in their releases.
pub fn is_without_page(error: &GoatAppInvalid) -> bool {
    error.0.starts_with(NO_PAGE)
}
