//! Repository archives (`git archive` zip files) of GOAT apps. An archive is written by a stranger: its
//! names, sizes and links are checked before a byte is kept, and nothing is unpacked onto the disk.

use std::io::{Cursor, Read as _, Write as _};

use goat2_contracts::goat_app::{GOAT_APP_MANIFEST_FILE, GoatAppInvalid};
use goat2_host_store::apps::AppFile;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::collect::{MAX_ENTRIES, Place, Unpacked, collect, invalid};

fn damaged<E>(_: E) -> GoatAppInvalid {
    invalid("the archive is damaged")
}

/// The files under the one folder of an archive, `<repo>-<sha>/`.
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
}
