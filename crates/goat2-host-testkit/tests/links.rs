//! Every integration test of a crate that dev-depends on goat2-host-testkit names the testkit, and so does the root
//! of the crate, for its unit tests. That makes the testkit's pre-main isolation (`isolate_home`, `isolate_git_config`,
//! `isolate_pen`) part of each test binary: a Rust test binary links only the crates its source names. Without it,
//! product code under test in that binary writes into the user's home, runs git with
//! the user's global config (signing, hooks), which is how .git_signing_key_tmp* files piled up in /tmp,
//! and a test host starts the user's own goat2-pen, which replaced the owner's ~/.ssh/goat2-pen (P0 2026-12-22).
//! Keep the PR hygiene mirror in scripts/check-testkit-links.mjs in sync with this source of truth.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .collect();
    files.sort();
    files
}

#[test]
fn every_test_program_of_a_testkit_crate_links_the_testkit() {
    let testkit = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates = testkit.parent().unwrap();
    let mut checked = Vec::new();
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let krate = entry.unwrap().path();
        let Ok(manifest) = std::fs::read_to_string(krate.join("Cargo.toml")) else {
            continue;
        };
        let uses_testkit = manifest
            .lines()
            .any(|line| line.trim_start().starts_with("goat2-host-testkit"));
        if krate == testkit || !uses_testkit {
            continue;
        }
        let mut files = vec![krate.join("src/lib.rs")];
        if krate.join("tests").is_dir() {
            files.extend(rust_files(&krate.join("tests")));
        }
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            if !source.contains("goat2_host_testkit") {
                missing.push(file.strip_prefix(crates).unwrap().display().to_string());
            }
            checked.push(file);
        }
    }
    assert!(
        checked
            .iter()
            .any(|file| file.starts_with(crates.join("goat2-host/tests"))),
        "the check must see goat2-host's integration tests"
    );
    assert!(
        missing.is_empty(),
        "these test programs do not link goat2-host-testkit, so they run in the user's home and with the \
         user's global git config; add `use goat2_host_testkit as _;` (under #[cfg(test)] in a lib.rs): {missing:#?}"
    );
}
