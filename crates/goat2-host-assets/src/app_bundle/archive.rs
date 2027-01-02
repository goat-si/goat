// discipline-allow: test-bloat-ratio each way a stranger can make an unsafe archive is refused by a case of its own
//! Repository archives (`git archive` zip files) and release files of GOAT apps. An archive is written by a stranger: its
//! names, sizes and links are checked before a byte is kept, and nothing is unpacked onto the disk.

use std::collections::HashSet;
use std::io::{Cursor, Read as _, Write as _};

use goat2_contracts::goat_app::{GOAT_APP_MANIFEST_FILE, GoatAppInvalid};
use goat2_host_kit::primitives::sha256_hex;
use goat2_host_store::apps::AppFile;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::collect::{MAX_ENTRIES, Place, Unpacked, collect, invalid};

fn damaged<E>(_: E) -> GoatAppInvalid {
    invalid("the archive is damaged")
}

/// The files of an archive under `root`: `<repo>-<sha>/`, the one folder of a release file, or nothing.
struct Repository<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    root: String,
    names: Vec<String>,
}

/// The app in the archive of `commit_sha`. git writes the commit an archive was made of into its
/// comment, so an archive of another commit is refused.
pub fn unpack(bytes: &[u8], commit_sha: &str) -> Result<Unpacked, GoatAppInvalid> {
    let archive = ZipArchive::new(Cursor::new(bytes)).map_err(damaged)?;
    if archive.comment() != commit_sha.as_bytes() {
        return Err(invalid("the archive is not of the pinned commit"));
    }
    if archive.len() > MAX_ENTRIES {
        return Err(invalid("the repository has too many files"));
    }
    let names = archive
        .file_names()
        .map(|name| name.map(|name| name.into_owned()).map_err(damaged))
        .collect::<Result<Vec<_>, _>>()?;
    // git writes no such name, so somebody made this archive to write outside its folder.
    let escapes = |name: &String| {
        name.starts_with('/') || name.contains(['\\', '\0']) || name.split('/').any(|p| p == "..")
    };
    if names.iter().any(escapes) {
        return Err(invalid("the archive holds a path that leaves its folder"));
    }
    // Every entry lies in one folder, `<repo>-<sha>/`.
    let root = (names.first())
        .and_then(|name| name.split_once('/'))
        .map(|(root, _)| format!("{root}/"))
        .ok_or_else(|| invalid("the archive is empty"))?;
    collect(&mut Repository {
        archive,
        root,
        names,
    })
}

/// The app in a release file, of exactly these bytes and in the version its tag names.
pub fn unpack_release(
    bytes: &[u8],
    expected_sha256: &str,
    expected_tag: &str,
) -> Result<Unpacked, GoatAppInvalid> {
    if sha256_hex(bytes) != expected_sha256 {
        return Err(invalid("the release file does not have its SHA-256"));
    }
    let archive = ZipArchive::new(Cursor::new(bytes)).map_err(damaged)?;
    if archive.len() > MAX_ENTRIES {
        return Err(invalid("the release file holds too many files"));
    }
    let names = checked_names(&archive)?;
    let root = release_root(&names)?;
    let app = collect(&mut Repository {
        archive,
        root,
        names,
    })?;
    let version = expected_tag.strip_prefix('v').unwrap_or(expected_tag);
    if app.manifest.version != version {
        return Err(invalid(format!(
            "goat-app.json has the version {:?}, and the release has {version:?}",
            app.manifest.version
        )));
    }
    Ok(app)
}

/// The name of every entry, once all of them are known to be one plain file or folder of their own on every system.
fn checked_names(archive: &ZipArchive<Cursor<&[u8]>>) -> Result<Vec<String>, GoatAppInvalid> {
    const TYPE: u32 = 0o170_000;
    const LINK: u32 = 0o120_000;
    let twice = || invalid("the archive holds a path twice, if upper and lower case are the same");
    // The reader keeps the last of several entries with one name, where another reader takes the first.
    if archive.has_duplicate_names() {
        return Err(twice());
    }
    let mut seen = HashSet::new();
    let mut names = Vec::with_capacity(archive.len());
    for at in 0..archive.len() {
        let entry = archive.by_index_data(at).map_err(damaged)?;
        let name = entry.name().map_err(damaged)?.into_owned();
        if name.starts_with('/')
            || name.contains(['\\', '\0', ':'])
            || name.split('/').any(|part| part == "..")
        {
            return Err(invalid("the archive holds a path that leaves its folder"));
        }
        // The mode counts whatever system the archive says it comes from.
        if entry.is_symlink() || (entry.external_attributes() >> 16) & TYPE == LINK {
            return Err(invalid("an app may not hold links"));
        }
        if !seen.insert(name.trim_end_matches('/').to_lowercase()) {
            return Err(twice());
        }
        names.push(name);
    }
    Ok(names)
}

/// Nothing when the manifest is at the top of the archive, or else the one folder that holds it and everything else.
fn release_root(names: &[String]) -> Result<String, GoatAppInvalid> {
    let holds = |path: &str| names.iter().any(|name| name == path);
    if holds(GOAT_APP_MANIFEST_FILE) {
        return Ok(String::new());
    }
    let folder = (names.first()).and_then(|name| name.split_once('/'));
    let root = folder.map(|(folder, _)| format!("{folder}/"));
    root.filter(|root| names.iter().all(|name| name.starts_with(root)))
        .filter(|root| holds(&format!("{root}{GOAT_APP_MANIFEST_FILE}")))
        .ok_or_else(|| {
            invalid("goat-app.json must be at the top of the archive, or in the one folder that holds everything")
        })
}

impl Place for Repository<'_> {
    fn names(&mut self, folders: &[String]) -> Result<Vec<String>, GoatAppInvalid> {
        let of_app = |path: &&str| {
            !path.ends_with('/') && folders.iter().any(|folder| path.starts_with(folder))
        };
        let paths = (self.names.iter()).filter_map(|name| name.strip_prefix(&self.root));
        Ok(paths.filter(of_app).map(str::to_owned).collect())
    }

    /// What the archive says about the size of a file is not believed.
    fn read(&mut self, path: &str, most: u64) -> Result<Vec<u8>, GoatAppInvalid> {
        let name = format!("{}{path}", self.root);
        let file = self.archive.by_name(&name).map_err(damaged)?;
        if !file.is_file() || file.is_symlink() {
            return Err(invalid("an app may not hold links"));
        }
        let mut bytes = Vec::new();
        file.take(most + 1)
            .read_to_end(&mut bytes)
            .map_err(damaged)?;
        if bytes.len() as u64 > most {
            return Err(invalid("the app is larger than its limit"));
        }
        Ok(bytes)
    }
}

/// The app as the files of a repository: its manifest and its code, nothing else.
pub fn pack(manifest_text: &str, files: &[AppFile]) -> std::io::Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let manifest = AppFile {
        path: GOAT_APP_MANIFEST_FILE.into(),
        bytes: manifest_text.into(),
    };
    for file in std::iter::once(&manifest).chain(files) {
        zip.start_file(&file.path, SimpleFileOptions::default())
            .map_err(std::io::Error::other)?;
        zip.write_all(&file.bytes)?;
    }
    Ok(zip.finish().map_err(std::io::Error::other)?.into_inner())
}

/// The archive GitHub would make of `files` at `commit_sha`, for tests.
#[cfg(any(test, feature = "test-support"))]
pub fn repository_zip(commit_sha: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.set_comment(commit_sha).unwrap();
    for (path, bytes) in files {
        zip.start_file(
            format!("app-{commit_sha}/{path}"),
            SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A release file with these entries, for tests.
#[cfg(any(test, feature = "test-support"))]
pub fn release_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, bytes) in entries {
        let options = SimpleFileOptions::default();
        zip.start_file(*path, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// The names and texts in a [pack]ed archive, for tests.
#[cfg(any(test, feature = "test-support"))]
pub fn names_and_text(zip: &[u8]) -> Vec<(String, String)> {
    let mut zip = ZipArchive::new(Cursor::new(zip)).unwrap();
    (0..zip.len())
        .map(|at| {
            let mut file = zip.by_index(at).unwrap();
            let mut text = String::new();
            file.read_to_string(&mut text).unwrap();
            (file.name().unwrap().into_owned(), text)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn manifest(most: u64) -> Vec<u8> {
        serde_json::json!({
            "schemaVersion": 1, "id": "app", "slug": "app", "name": "App", "level": 1,
            "runtime": {"entry": "dist/index.html", "bundleMaxBytes": most},
            "ui": {"slots": ["tab"], "defaultSlot": "tab"}
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn an_archive_gives_the_folder_of_the_page_and_packs_back() {
        let manifest = manifest(100);
        let zip = repository_zip(
            SHA,
            &[
                ("goat-app.json", &manifest),
                ("dist/index.html", b"<p>app</p>"),
                ("dist/engine.wasm", b"\0asm"),
                ("dist/index.js.map", b"{}"),
                ("src/main.js", b"source"),
            ],
        );
        let app = unpack(&zip, SHA).unwrap();
        let paths: Vec<_> = app.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["dist/index.html", "dist/engine.wasm"]);
        assert_eq!(app.skipped, ["dist/index.js.map"]);

        let packed = pack(&app.manifest_text, &app.files).unwrap();
        let mut packed = ZipArchive::new(Cursor::new(packed)).unwrap();
        let mut names: Vec<_> = (packed.file_names())
            .map(|name| name.unwrap().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["dist/engine.wasm", "dist/index.html", "goat-app.json"]
        );
        assert!(packed.by_name("goat-app.json").is_ok());
    }

    #[test]
    fn an_archive_of_another_commit_or_over_the_limit_is_refused() {
        let page: (&str, &[u8]) = ("dist/index.html", b"12345678");
        let refused = |zip: &[u8]| unpack(zip, SHA).unwrap_err().0;
        let small = manifest(4);
        let zip = repository_zip(SHA, &[("goat-app.json", &small), page]);
        assert!(refused(&zip).contains("larger"));
        let fits = manifest(8);
        let zip = repository_zip(&"f".repeat(40), &[("goat-app.json", &fits), page]);
        assert!(refused(&zip).contains("pinned commit"));
        let zip = repository_zip(SHA, &[("goat-app.json", &fits)]);
        assert!(refused(&zip).contains("missing"));
        for escape in ["dist/../../../up.js", "dist\\..\\up.js", "docs/../../up.md"] {
            let zip = repository_zip(SHA, &[("goat-app.json", &fits), page, (escape, b"x")]);
            assert!(refused(&zip).contains("leaves its folder"), "{escape}");
        }

        let mut linked = ZipWriter::new(Cursor::new(Vec::new()));
        linked.set_comment(SHA).unwrap();
        let options = SimpleFileOptions::default();
        linked.start_file("a/goat-app.json", options).unwrap();
        linked.write_all(&fits).unwrap();
        linked
            .add_symlink("a/dist/index.html", "/etc/hosts", options)
            .unwrap();
        let zip = linked.finish().unwrap().into_inner();
        assert!(refused(&zip).contains("links"));
    }
    fn released(version: &str) -> Vec<u8> {
        let mut manifest: serde_json::Value = serde_json::from_slice(&manifest(100)).unwrap();
        manifest["version"] = version.into();
        manifest.to_string().into_bytes()
    }

    fn read(zip: &[u8], tag: &str) -> Result<Unpacked, String> {
        unpack_release(zip, &sha256_hex(zip), tag).map_err(|e| e.0)
    }

    #[test]
    fn a_release_file_has_the_app_at_its_top_or_in_its_one_folder() {
        let (app, page) = (released("1.2.0"), b"<p>app</p>".as_slice());
        for root in ["", "app/"] {
            let path = |name: &str| format!("{root}{name}");
            let zip = release_zip(&[
                (&path("goat-app.json"), &app),
                (&path("dist/index.html"), page),
                (&path("README.md"), b"read me"),
            ]);
            for tag in ["v1.2.0", "1.2.0"] {
                let unpacked = read(&zip, tag).unwrap();
                let paths: Vec<_> = unpacked.files.iter().map(|f| f.path.as_str()).collect();
                assert_eq!(paths, ["dist/index.html"]);
            }
            for other in ["v1.2.1", "vv1.2.0"] {
                assert!(read(&zip, other).unwrap_err().contains("version"));
            }
            let moved = unpack_release(&zip, &"0".repeat(64), "v1.2.0").unwrap_err();
            assert!(moved.0.contains("SHA-256"));
        }
        // Refused for its digest, before it is read as an archive.
        let broken = unpack_release(b"no zip", &"0".repeat(64), "v1.2.0").unwrap_err();
        assert!(broken.0.contains("SHA-256"));
        assert!(read(b"no zip", "v1.2.0").unwrap_err().contains("damaged"));
    }

    #[test]
    fn a_release_file_with_an_unsafe_or_ambiguous_entry_is_refused() {
        let (app, page) = (released("1.0.0"), b"<p>app</p>".as_slice());
        let good: [(&str, &[u8]); 2] = [("goat-app.json", &app), ("dist/index.html", page)];
        let with = |path: &str| {
            let mut entries = good.to_vec();
            entries.push((path, b"x"));
            read(&release_zip(&entries), "v1.0.0")
        };
        assert!(with("docs/help.md").is_ok());
        for (path, why) in [
            ("/etc/x.js", "leaves its folder"),
            ("dist/../../x.js", "leaves its folder"),
            ("docs\\x.js", "leaves its folder"),
            ("C:x.js", "leaves its folder"),
            ("docs/a\0.js", "leaves its folder"),
            ("GOAT-app.json", "twice"),
            ("Dist/Index.html", "twice"),
            ("dist/index.html/", "twice"),
        ] {
            assert!(with(path).unwrap_err().contains(why), "{path}");
        }

        // The writer makes no such archive, so the name of an entry is changed afterwards.
        for (path, twin) in [
            ("goat-app.jsoX", "goat-app.json"),
            ("dist/index.htmX", "dist/index.html"),
        ] {
            let mut entries = good.to_vec();
            entries.push((path, b"x"));
            let mut zip = release_zip(&entries);
            let at = |zip: &[u8]| zip.windows(path.len()).position(|w| w == path.as_bytes());
            while let Some(at) = at(&zip) {
                zip[at..at + twin.len()].copy_from_slice(twin.as_bytes());
            }
            assert!(
                read(&zip, "v1.0.0").unwrap_err().contains("twice"),
                "{twin}"
            );
        }

        for (entries, why) in [
            (
                vec![("app/goat-app.json", app.as_slice()), ("other/x.js", b"x")],
                "one folder",
            ),
            (
                vec![("app/goat-app.json", app.as_slice()), ("x.js", b"x")],
                "one folder",
            ),
            (
                vec![("app/sub/goat-app.json", app.as_slice())],
                "one folder",
            ),
            (vec![], "one folder"),
        ] {
            let refused = read(&release_zip(&entries), "v1.0.0");
            assert!(refused.unwrap_err().contains(why), "{entries:?}");
        }

        let mut linked = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        for (path, bytes) in good {
            linked.start_file(path, options).unwrap();
            linked.write_all(bytes).unwrap();
        }
        linked
            .add_symlink("docs/hosts", "/etc/hosts", options)
            .unwrap();
        let mut zip = linked.finish().unwrap().into_inner();
        assert!(read(&zip, "v1.0.0").unwrap_err().contains("links"));
        // The same link in an archive that says it was made on Windows.
        let central = zip.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        zip[central + 5] = 0;
        assert!(read(&zip, "v1.0.0").unwrap_err().contains("links"));

        let many: Vec<_> = (0..=MAX_ENTRIES).map(|at| format!("docs/{at}")).collect();
        let many: Vec<_> = many
            .iter()
            .map(|path| (path.as_str(), b"".as_slice()))
            .collect();
        assert!(
            read(&release_zip(&many), "v1.0.0")
                .unwrap_err()
                .contains("too many")
        );
    }
}
