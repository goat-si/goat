//! Memory v3 external read-only markdown folders (docs/design/memory-v3-personal-assistant.md §6):
//! fail-closed validation, deny policy during the walk, read-only proof, incremental indexing,
//! search and read, forget, and removal purge.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use goat2_contracts::{MemoryExternalSourceState, MemoryFileKind, MemoryMatchKind};
use goat2_memory::external::{
    self, ExternalIndex, ExternalSource, RootPolicy, load_registry, save_registry, validate_root,
};
use goat2_memory::forget::read_tombstones;
use goat2_memory::{ForgetRequest, MemoryStore};

struct Fixture {
    _base: tempfile::TempDir,
    base: PathBuf,
    vault: PathBuf,
    outside: PathBuf,
    memory: PathBuf,
}

fn fixture() -> Fixture {
    let base_dir = tempfile::Builder::new()
        .prefix("memv3-ext-")
        .tempdir()
        .unwrap();
    let base = fs::canonicalize(base_dir.path()).unwrap();
    let vault = base.join("vault");
    let outside = base.join("outside");
    let memory = base.join("data").join("memory");
    for d in [&vault, &outside, &memory] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(
        vault.join("people.md"),
        "# People\n\nDana Kim prefers morning meetings.\n",
    )
    .unwrap();
    fs::create_dir_all(vault.join("travel")).unwrap();
    fs::write(
        vault.join("travel/passport.md"),
        "# 여권\n\n여권 갱신은 온라인으로 예약한다.\n",
    )
    .unwrap();
    fs::create_dir_all(vault.join(".private")).unwrap();
    fs::write(vault.join(".private/hidden.md"), "hidden zebra text\n").unwrap();
    fs::create_dir_all(vault.join("Library/Keychains")).unwrap();
    fs::write(
        vault.join("Library/Keychains/keys.md"),
        "keychain zebra text\n",
    )
    .unwrap();
    let token = ["token ", "ghp", "_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"].concat();
    fs::write(vault.join("secret.md"), format!("deploy notes {token}\n")).unwrap();
    fs::write(vault.join("big.md"), "x".repeat(300 * 1024)).unwrap();
    fs::write(vault.join("notes.txt"), "plain zebra text\n").unwrap();
    fs::write(outside.join("outside.md"), "outside zebra text\n").unwrap();
    symlink(outside.join("outside.md"), vault.join("link.md")).unwrap();
    symlink(&outside, vault.join("linked-dir")).unwrap();
    Fixture {
        _base: base_dir,
        base: base.clone(),
        vault,
        outside,
        memory,
    }
}

fn policy(f: &Fixture) -> RootPolicy {
    RootPolicy {
        home: Some(f.base.join("home")),
        data_dirs: vec![f.base.join("data")],
    }
}

fn source(f: &Fixture) -> ExternalSource {
    let canonical = validate_root(f.vault.to_str().unwrap(), &policy(f), &[]).unwrap();
    ExternalSource {
        id: external::new_source_id(),
        path: canonical.to_string_lossy().into_owned(),
        label: external::clean_label(Some("Vault <b>"), &canonical),
        added_at: "2026-12-12T00:00:00Z".to_owned(),
    }
}

/// Every entry under `dir` (no symlink following) with its bytes and mtime.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let m = fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                stack.push(p.clone());
                out.insert(p, (Vec::new(), m.modified().unwrap()));
            } else if m.file_type().is_symlink() {
                out.insert(
                    p.clone(),
                    (
                        fs::read_link(&p)
                            .unwrap()
                            .into_os_string()
                            .into_encoded_bytes(),
                        m.modified().unwrap(),
                    ),
                );
            } else {
                out.insert(p.clone(), (fs::read(&p).unwrap(), m.modified().unwrap()));
            }
        }
    }
    out
}

fn sources(s: &ExternalSource) -> Vec<(String, String)> {
    vec![(s.id.clone(), s.label.clone())]
}

#[test]
fn validation_refuses_unsafe_roots() {
    let f = fixture();
    let p = policy(&f);
    let code =
        |raw: &str, existing: &[ExternalSource]| validate_root(raw, &p, existing).unwrap_err().code;
    assert_eq!(code("relative/notes", &[]), "external_source_not_absolute");
    assert_eq!(
        code(f.base.join("missing").to_str().unwrap(), &[]),
        "external_source_not_found"
    );
    assert_eq!(
        code(f.vault.join("people.md").to_str().unwrap(), &[]),
        "external_source_not_directory"
    );
    let link = f.base.join("vault-link");
    symlink(&f.vault, &link).unwrap();
    assert_eq!(code(link.to_str().unwrap(), &[]), "external_source_symlink");
    assert_eq!(code("/", &[]), "external_source_denied");
    // macOS exposes /etc through a symlink. Exercise both the link refusal and
    // the denied system directory itself, which is the subject of this check.
    let etc = fs::canonicalize("/etc").unwrap();
    if Path::new("/etc").is_symlink() {
        assert_eq!(code("/etc", &[]), "external_source_symlink");
    }
    assert_eq!(code(etc.to_str().unwrap(), &[]), "external_source_denied");
    fs::create_dir_all(f.base.join("home")).unwrap();
    assert_eq!(
        code(f.base.join("home").to_str().unwrap(), &[]),
        "external_source_home"
    );
    assert_eq!(
        code(f.vault.join(".private").to_str().unwrap(), &[]),
        "external_source_denied"
    );
    assert_eq!(
        code(f.vault.join("Library/Keychains").to_str().unwrap(), &[]),
        "external_source_denied"
    );
    assert_eq!(
        code(f.memory.to_str().unwrap(), &[]),
        "external_source_overlaps_data"
    );
    assert_eq!(
        code(f.base.to_str().unwrap(), &[]),
        "external_source_overlaps_data"
    );
    let existing = source(&f);
    assert_eq!(
        code(f.vault.to_str().unwrap(), std::slice::from_ref(&existing)),
        "external_source_duplicate"
    );
    assert_eq!(
        code(
            f.vault.join("travel").to_str().unwrap(),
            std::slice::from_ref(&existing)
        ),
        "external_source_duplicate"
    );
    let many: Vec<ExternalSource> = (0..external::EXTERNAL_MAX_SOURCES)
        .map(|i| ExternalSource {
            path: format!("/nowhere/{i}"),
            ..existing.clone()
        })
        .collect();
    assert_eq!(
        code(f.outside.to_str().unwrap(), &many),
        "external_source_limit"
    );
    assert!(validate_root(f.outside.to_str().unwrap(), &p, &[existing]).is_ok());
}

#[test]
fn index_search_read_and_never_touch_the_folder() {
    let f = fixture();
    let before = snapshot(&f.vault);
    let src = source(&f);
    assert_eq!(src.label, "Vault b", "markup stripped from the label");
    let mut idx = ExternalIndex::open(&f.memory).unwrap();
    let report = idx.index_source(&src, &[]).unwrap();
    assert_eq!(report.files, 2, "{report:?}");
    assert_eq!(report.skipped.secret, 1, "{report:?}");
    assert_eq!(report.skipped.too_large, 1, "{report:?}");
    assert_eq!(report.skipped.symlink, 2, "{report:?}");
    assert!(
        report.skipped.denied >= 2,
        "hidden + Library/Keychains: {report:?}"
    );

    let hits = idx
        .search("morning meetings", &sources(&src), 10, &[])
        .unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    let hit = &hits[0];
    assert_eq!(hit.path, format!("external/{}/people.md", src.id));
    assert_eq!(hit.kind, MemoryFileKind::External);
    assert_eq!(hit.line, 3);
    assert!(hit.excerpt.contains("Dana Kim prefers morning meetings"));
    let ext = hit.external_source.as_ref().unwrap();
    assert_eq!(
        (ext.source_id.as_str(), ext.label.as_str()),
        (src.id.as_str(), "Vault b")
    );

    let ko = idx.search("여권", &sources(&src), 10, &[]).unwrap();
    assert_eq!(ko.len(), 1, "{ko:?}");
    assert_eq!(ko[0].match_kind, MemoryMatchKind::Exact);
    for q in ["zebra", "ghp_ABCDEF", "deploy notes"] {
        assert!(
            idx.search(q, &sources(&src), 10, &[]).unwrap().is_empty(),
            "{q} must not be indexed"
        );
    }
    assert!(
        idx.search("morning", &[], 10, &[]).unwrap().is_empty(),
        "no active source, no hits"
    );

    let (content, revision, _) = idx
        .read(&hit.path, std::slice::from_ref(&src.id), &[])
        .unwrap()
        .unwrap();
    assert!(content.contains("morning meetings"));
    assert!(revision.starts_with("sha256:"));
    assert_eq!(idx.read(&hit.path, &[], &[]).unwrap(), None);
    assert_eq!(
        idx.read(
            &format!("external/{}/../x.md", src.id),
            std::slice::from_ref(&src.id),
            &[]
        )
        .unwrap(),
        None
    );

    let status = idx.status(&src).unwrap();
    assert_eq!(status.state, MemoryExternalSourceState::Ready);
    assert_eq!(status.file_count, 2);

    idx.index_source(&src, &[]).unwrap();
    idx.remove_source(&src.id).unwrap();
    assert_eq!(
        snapshot(&f.vault),
        before,
        "the folder is byte- and mtime-identical"
    );
}

#[test]
fn incremental_reindex_and_removal_purge() {
    let f = fixture();
    let src = source(&f);
    let mut idx = ExternalIndex::open(&f.memory).unwrap();
    idx.index_source(&src, &[]).unwrap();
    let again = idx.index_source(&src, &[]).unwrap();
    assert_eq!(
        (again.updated, again.unchanged, again.removed),
        (0, 2, 0),
        "{again:?}"
    );

    fs::write(
        f.vault.join("people.md"),
        "# People\n\nDana Kim now prefers afternoon calls.\n",
    )
    .unwrap();
    fs::remove_file(f.vault.join("travel/passport.md")).unwrap();
    let third = idx.index_source(&src, &[]).unwrap();
    assert_eq!((third.updated, third.removed), (1, 1), "{third:?}");
    assert!(
        idx.search("afternoon calls", &sources(&src), 10, &[])
            .unwrap()
            .len()
            == 1
    );
    assert!(
        idx.search("morning meetings", &sources(&src), 10, &[])
            .unwrap()
            .is_empty()
    );

    let removed = idx.remove_source(&src.id).unwrap();
    assert_eq!(removed, 1);
    assert!(
        idx.search("afternoon", &sources(&src), 10, &[])
            .unwrap()
            .is_empty()
    );
    assert_eq!(idx.status(&src).unwrap().file_count, 0);
}

#[test]
fn forget_suppresses_files_and_sentences() {
    let f = fixture();
    let src = source(&f);
    let mut idx = ExternalIndex::open(&f.memory).unwrap();
    idx.index_source(&src, &[]).unwrap();
    let path = format!("external/{}/people.md", src.id);
    assert!(idx.suppress_path(&path).unwrap());
    assert!(
        idx.search("morning", &sources(&src), 10, &[])
            .unwrap()
            .is_empty()
    );
    let report = idx.index_source(&src, &[]).unwrap();
    assert_eq!(
        report.skipped.forgotten, 1,
        "a forgotten file stays out: {report:?}"
    );
    assert!(
        idx.search("morning", &sources(&src), 10, &[])
            .unwrap()
            .is_empty()
    );
    assert!(
        f.vault.join("people.md").exists(),
        "the file on disk is untouched"
    );

    // Sentence forget through the memory store applies to external text too.
    let mut store = MemoryStore::open(&f.memory, "dev-a").unwrap();
    store
        .forget(ForgetRequest {
            sentence: Some("여권 갱신은 온라인으로 예약한다.".to_owned()),
            actor: "tester".to_owned(),
            ..ForgetRequest::default()
        })
        .unwrap();
    let tombstones = read_tombstones(&f.memory).unwrap();
    assert!(!tombstones.is_empty());
    assert!(
        idx.search("온라인으로", &sources(&src), 10, &tombstones)
            .unwrap()
            .is_empty(),
        "query-time filter"
    );
    assert!(idx.apply_tombstones(&tombstones).unwrap() >= 1);
    assert!(
        idx.search("온라인으로", &sources(&src), 10, &[])
            .unwrap()
            .is_empty(),
        "cache purged"
    );
}

#[test]
fn root_replaced_by_symlink_indexes_nothing() {
    let f = fixture();
    let src = source(&f);
    let mut idx = ExternalIndex::open(&f.memory).unwrap();
    idx.index_source(&src, &[]).unwrap();
    let moved = f.base.join("vault-moved");
    fs::rename(&f.vault, &moved).unwrap();
    symlink(&f.outside, &f.vault).unwrap();
    let err = idx.index_source(&src, &[]).unwrap_err();
    assert_eq!(err.code, "external_source_missing");
    assert_eq!(
        idx.status(&src).unwrap().state,
        MemoryExternalSourceState::Missing
    );
    assert!(
        idx.search("zebra", &sources(&src), 10, &[])
            .unwrap()
            .is_empty(),
        "outside text never indexed"
    );
}

/// Gives a folder its permissions back when the test ends, so the temp dir can be removed even
/// after a failed assertion.
struct Unlock(PathBuf);

impl Drop for Unlock {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

/// Makes `dir` unreadable; None when permissions do not apply (running as root).
fn lock(dir: &Path) -> Option<Unlock> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
    let unlock = Unlock(dir.to_path_buf());
    fs::read_dir(dir).is_err().then_some(unlock)
}

/// #5758: a folder that cannot be read keeps its indexed rows; the root reports an error instead of
/// an empty Ready pass, and the next readable pass succeeds.
#[test]
fn unreadable_folder_keeps_its_rows_and_reports_an_error() {
    let f = fixture();
    let src = source(&f);
    let mut idx = ExternalIndex::open(&f.memory).unwrap();
    idx.index_source(&src, &[]).unwrap();
    assert_eq!(idx.status(&src).unwrap().file_count, 2);

    // A subfolder that cannot be listed: its file stays indexed, nothing is removed.
    let Some(travel) = lock(&f.vault.join("travel")) else {
        // Running as root: permissions cannot make the folder unreadable.
        return;
    };
    let partial = idx.index_source(&src, &[]).unwrap();
    drop(travel);
    assert_eq!(partial.removed, 0, "{partial:?}");
    let status = idx.status(&src).unwrap();
    assert_eq!(status.file_count, 2);
    assert_eq!(status.state, MemoryExternalSourceState::Ready);
    assert_eq!(status.skipped.unreadable, 1);

    // A changed file that cannot be opened: its row and old text stay until it can be read.
    let people = f.vault.join("people.md");
    fs::write(&people, "# People\n\nDana Kim now prefers evening calls.\n").unwrap();
    let locked_file = {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&people, fs::Permissions::from_mode(0o000)).unwrap();
        Unlock(people.clone())
    };
    let changed = idx.index_source(&src, &[]).unwrap();
    drop(locked_file);
    assert_eq!((changed.removed, changed.updated), (0, 0), "{changed:?}");
    assert_eq!(idx.status(&src).unwrap().file_count, 2);
    assert_eq!(
        idx.search("morning meetings", &sources(&src), 10, &[])
            .unwrap()
            .len(),
        1
    );
    fs::write(&people, "# People\n\nDana Kim prefers morning meetings.\n").unwrap();

    // The whole folder cannot be listed: the pass fails, rows and search stay, state is error.
    let before = idx.index_source(&src, &[]).unwrap();
    assert_eq!(before.removed, 0, "{before:?}");
    let vault = lock(&f.vault).expect("the root locks like its subfolder");
    let err = idx.index_source(&src, &[]).unwrap_err();
    drop(vault);
    assert_eq!(err.code, "external_source_unreadable");
    let status = idx.status(&src).unwrap();
    assert_eq!(status.state, MemoryExternalSourceState::Error);
    assert_eq!(status.error.as_deref(), Some("external_source_unreadable"));
    assert_eq!(status.file_count, 2);
    assert!(
        status.skipped.secret > 0,
        "the last pass's counts stay: {status:?}"
    );
    assert_eq!(
        idx.search("morning meetings", &sources(&src), 10, &[])
            .unwrap()
            .len(),
        1
    );

    // Readable again: the next pass succeeds and a real deletion is still removed.
    fs::remove_file(f.vault.join("travel/passport.md")).unwrap();
    let again = idx.index_source(&src, &[]).unwrap();
    assert_eq!(again.removed, 1, "{again:?}");
    let status = idx.status(&src).unwrap();
    assert_eq!(status.state, MemoryExternalSourceState::Ready);
    assert_eq!(status.error, None);
    assert_eq!(status.file_count, 1);
}

#[test]
fn registry_round_trip_and_corrupt_file_is_an_error() {
    let f = fixture();
    assert!(load_registry(&f.memory).unwrap().is_empty());
    let src = source(&f);
    save_registry(&f.memory, std::slice::from_ref(&src)).unwrap();
    assert_eq!(load_registry(&f.memory).unwrap(), vec![src]);
    fs::write(f.memory.join(external::REGISTRY_REL_PATH), "{not json").unwrap();
    assert_eq!(
        load_registry(&f.memory).unwrap_err().code,
        "external_registry_corrupt"
    );
}
