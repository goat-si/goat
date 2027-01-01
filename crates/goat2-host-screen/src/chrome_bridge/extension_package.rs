//! The packaged browser extension: the ZIP a release carries, checked, and unpacked where a person can pick it with
//! "Load unpacked" (apps/chrome-extension/scripts/package-cws.mjs writes it).

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use super::installer::write_file_atomic;

pub const PACKAGE_FILE: &str = "goat-browser-bridge.zip";
/// The one folder, inside the person's Downloads, that [ExtensionPackage::unpack] writes to.
pub const UNPACKED_FOLDER: &str = "goat-browser-bridge-extension";
/// The packager's own limit (zip-utils.mjs MAX_ARCHIVE_BYTES).
pub const MAX_PACKAGE_BYTES: u64 = 5 * 1024 * 1024;

const MAX_UNPACKED_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 128;
const MANIFEST: &str = "manifest.json";
const EXTENSION_NAME: &str = "GOAT Browser Bridge";

pub struct ExtensionPackage {
    zip: Vec<u8>,
    version: String,
    files: Vec<(String, Vec<u8>)>,
}

impl ExtensionPackage {
    /// The package shipped with `host_binary`: beside it, in the app's resources, or built in this checkout.
    pub fn bundled(host_binary: &Path) -> Option<Self> {
        let binary = std::fs::canonicalize(host_binary).ok()?;
        let dir = binary.parent()?;
        let built = Path::new("apps/chrome-extension/dist-cws");
        let places = [
            Some(dir.to_path_buf()),
            dir.parent().map(Path::to_path_buf),
            dir.parent().and_then(Path::parent).map(|r| r.join(built)),
        ];
        places.into_iter().flatten().find_map(|place| {
            let file = std::fs::File::open(place.join(PACKAGE_FILE)).ok()?;
            let mut zip = Vec::new();
            file.take(MAX_PACKAGE_BYTES + 1)
                .read_to_end(&mut zip)
                .ok()?;
            Self::parse(zip).ok()
        })
    }

    /// Reads every file into memory, so nothing is written from a package that is damaged or not the extension.
    pub fn parse(zip: Vec<u8>) -> Result<Self, String> {
        if zip.len() as u64 > MAX_PACKAGE_BYTES {
            return Err("the extension package is too large".into());
        }
        let damaged = |_| "the extension package is damaged".to_owned();
        let mut archive = zip::ZipArchive::new(Cursor::new(&zip)).map_err(damaged)?;
        if archive.len() > MAX_ENTRIES {
            return Err("the extension package has too many files".into());
        }
        let mut files = Vec::with_capacity(archive.len());
        let mut left = MAX_UNPACKED_BYTES;
        for index in 0..archive.len() {
            let entry = archive.by_index(index).map_err(damaged)?;
            let name = String::from_utf8_lossy(entry.name_raw()).into_owned();
            if !entry.is_file() || entry.is_symlink() || !is_plain_relative(&name) {
                return Err("the extension package holds an unexpected entry".into());
            }
            let mut bytes = Vec::new();
            // The size an entry declares is not believed.
            entry
                .take(left + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "the extension package is damaged".to_owned())?;
            left = left
                .checked_sub(bytes.len() as u64)
                .ok_or("the extension package is too large")?;
            files.push((name, bytes));
        }
        let manifest = files.iter().find(|(name, _)| name == MANIFEST);
        let version = manifest
            .and_then(|(_, bytes)| extension_version(bytes))
            .ok_or("the package is not the GOAT browser extension")?;
        Ok(Self {
            zip,
            version,
            files,
        })
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn into_zip(self) -> Vec<u8> {
        self.zip
    }

    /// Writes the extension to `<home>/Downloads/goat-browser-bridge-extension` and returns that folder. Files of an
    /// earlier download are replaced in place, because the browser keeps loading from there. Nothing is deleted, and
    /// no link inside Downloads is followed.
    pub fn unpack(&self, home: &Path) -> Result<PathBuf, String> {
        let downloads = home.join("Downloads");
        std::fs::create_dir_all(&downloads).map_err(|e| cannot_write(&downloads, &e))?;
        let folder = downloads.join(UNPACKED_FOLDER);
        ensure_real_dir(&folder)?;
        if let Ok(existing) = std::fs::read(folder.join(MANIFEST))
            && extension_version(&existing).is_none()
        {
            return Err(format!("{} holds another extension", folder.display()));
        }
        // The manifest goes last: until it is there the browser refuses the folder.
        let (manifest, rest): (Vec<_>, Vec<_>) =
            self.files.iter().partition(|(name, _)| name == MANIFEST);
        for (name, bytes) in rest.into_iter().chain(manifest) {
            let mut dir = folder.clone();
            let mut parts = name.split('/').peekable();
            while let Some(part) = parts.next() {
                if parts.peek().is_none() {
                    write_file_atomic(&dir.join(part), bytes, 0o644)?;
                } else {
                    dir.push(part);
                    ensure_real_dir(&dir)?;
                }
            }
        }
        Ok(folder)
    }
}

fn is_plain_relative(name: &str) -> bool {
    name.split('/').all(|part| {
        !part.is_empty()
            && !part.starts_with('.')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    })
}

fn extension_version(manifest: &[u8]) -> Option<String> {
    let manifest: serde_json::Value = serde_json::from_slice(manifest).ok()?;
    (manifest["name"] == EXTENSION_NAME)
        .then(|| manifest["version"].as_str().map(str::to_owned))
        .flatten()
}

fn ensure_real_dir(dir: &Path) -> Result<(), String> {
    match std::fs::create_dir(dir) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(cannot_write(dir, &e)),
    }
    let meta = std::fs::symlink_metadata(dir).map_err(|e| cannot_write(dir, &e))?;
    if meta.is_dir() {
        return Ok(());
    }
    Err(format!("{} is not a folder", dir.display()))
}

fn cannot_write(path: &Path, error: &std::io::Error) -> String {
    format!("could not write {}: {error}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn package(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    const OURS: &str = r#"{"name":"GOAT Browser Bridge","version":"0.1.1"}"#;

    #[test]
    fn refuses_packages_that_leave_their_folder_or_are_not_the_extension() {
        for name in ["../evil.js", "/evil.js", "a/../../evil.js", "a\\evil.js"] {
            let zip = package(&[(MANIFEST, OURS), (name, "x")]);
            assert!(ExtensionPackage::parse(zip).is_err(), "{name}");
        }
        let other = package(&[(MANIFEST, r#"{"name":"Other","version":"1"}"#)]);
        assert!(ExtensionPackage::parse(other).is_err());
        assert!(ExtensionPackage::parse(b"not a zip".to_vec()).is_err());
    }

    #[test]
    fn an_unpacked_extension_is_updated_in_place_without_touching_anything_else() {
        let home = tempfile::tempdir().unwrap();
        let files = [(MANIFEST, OURS), ("chunks/a.js", "new")];
        let extension = ExtensionPackage::parse(package(&files)).unwrap();
        let folder = extension.unpack(home.path()).unwrap();
        assert_eq!(folder, home.path().join("Downloads").join(UNPACKED_FOLDER));
        std::fs::write(folder.join("chunks/a.js"), "old").unwrap();
        std::fs::write(folder.join("note.txt"), "mine").unwrap();
        extension.unpack(home.path()).unwrap();
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
        assert_eq!(
            (read("chunks/a.js"), read("note.txt")),
            ("new".into(), "mine".into())
        );

        std::fs::write(folder.join(MANIFEST), r#"{"name":"Other","version":"1"}"#).unwrap();
        assert!(extension.unpack(home.path()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_folder_is_not_followed() {
        let home = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let downloads = home.path().join("Downloads");
        std::fs::create_dir(&downloads).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), downloads.join(UNPACKED_FOLDER)).unwrap();
        let extension = ExtensionPackage::parse(package(&[(MANIFEST, OURS)])).unwrap();
        assert!(extension.unpack(home.path()).is_err());
        assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    }
}
