//! What real build tools leave, measured on a busy Mac on 2026-12-28 (docs/design/devlog/2026-12-29-storage-diet-wave-4.md):
//! programs Cargo copied out of "deps", target folders inside a target folder, profiles with a name of
//! their own, and SwiftPM's newer layout.

use std::fs;
use std::path::Path;

use super::producers::find;
use super::remove::Kept;
use super::tests::{MIB, TAG, Tree, asides, manifests, put, remove};

const MANIFEST: &str = "[package]\nname = \"my-app\"\nversion = \"0.1.0\"\n\n[lib]\ncrate-type = [\"lib\", \"staticlib\"]\n\n[[bin]]\nname = \"tool\"\npath = \"src/tool.rs\"\n";

/// A tracked manifest, and a tagged target folder with nothing in it.
fn project() -> Tree {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap().join("작업 폴더");
    fs::create_dir_all(root.join("src/bin")).unwrap();
    fs::write(root.join("Cargo.toml"), MANIFEST).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(root.join("src/bin/extra.rs"), "fn main() {}").unwrap();
    tag(&root.join("target"));
    Tree { _dir: dir, root }
}

fn tag(target: &Path) {
    fs::create_dir_all(target).unwrap();
    fs::write(target.join("CACHEDIR.TAG"), TAG).unwrap();
}

/// What Cargo itself works with in a profile folder.
fn parts(profile: &Path) {
    put(&profile.join(".cargo-lock"), 0);
    put(&profile.join("deps/my_app-0123456789abcdef"), 2 * MIB);
    put(&profile.join(".fingerprint/my-app-1/dep"), 100);
    put(&profile.join("build/my-app-1/out/gen.rs"), 100);
}

/// The finished programs as Cargo 1.95 leaves them on macOS: copies, no second names of a file in "deps".
const PROGRAMS: [&str; 6] = [
    "my-app",
    "tool",
    "extra",
    "libmy_app.a",
    "libmy_app.rlib",
    "libmy_app.dylib",
];

fn programs(profile: &Path) {
    for name in PROGRAMS {
        put(&profile.join(name), 2 * MIB);
    }
}

fn cargo(root: &Path) -> Vec<super::producers::Output> {
    find(root, &manifests(&["Cargo.toml"]))
}

#[test]
fn programs_cargo_copied_out_go_with_the_build() {
    let t = project();
    let debug = t.root.join("target/debug");
    parts(&debug);
    programs(&debug);
    // No target of this project has these names.
    put(&debug.join("mine.txt"), 20);
    put(&debug.join("my-app.sqlite"), 20);
    put(&debug.join("libother.a"), 20);
    let found = cargo(&t.root);
    assert_eq!(found.len(), 1, "{found:?}");
    let freed = remove(&t.root, &found[0]).unwrap();
    for name in PROGRAMS {
        assert!(!debug.join(name).exists(), "{name}");
    }
    for stays in ["mine.txt", "my-app.sqlite", "libother.a", ".cargo-lock"] {
        assert!(debug.join(stays).exists(), "{stays}");
    }
    let all = 7 * 2 * MIB as u64;
    assert!((all..all + MIB as u64).contains(&freed), "{freed}");
    assert!(cargo(&t.root).is_empty(), "nothing is left to find");
}

/// A package without a program has no file of its name there, so one that is there is somebody's.
#[test]
fn a_file_with_the_name_of_a_library_package_stays() {
    let t = project();
    fs::remove_file(t.root.join("src/main.rs")).unwrap();
    let debug = t.root.join("target/debug");
    parts(&debug);
    programs(&debug);
    let found = cargo(&t.root);
    remove(&t.root, &found[0]).unwrap();
    assert!(debug.join("my-app").exists());
    assert!(!debug.join("tool").exists() && !debug.join("libmy_app.a").exists());
}

#[test]
fn programs_an_earlier_cleanup_left_behind_are_found() {
    let t = project();
    let debug = t.root.join("target/debug");
    put(&debug.join(".cargo-lock"), 0);
    programs(&debug);
    let found = cargo(&t.root);
    assert_eq!(found.len(), 1, "{found:?}");
    remove(&t.root, &found[0]).unwrap();
    for name in PROGRAMS {
        assert!(!debug.join(name).exists(), "{name}");
    }
    assert!(cargo(&t.root).is_empty());
}

/// "CARGO_TARGET_DIR=target/check": Cargo tags that folder like any other target folder.
#[test]
fn a_target_folder_inside_the_target_folder_is_one_too() {
    let t = project();
    let target = t.root.join("target");
    tag(&target.join("check"));
    parts(&target.join("check/debug"));
    parts(&target.join("check/aarch64-apple-ios/debug"));
    // Not tagged, so somebody else may have made it.
    parts(&target.join("mine/debug"));
    let found = cargo(&t.root);
    let folders: Vec<_> = found.iter().map(|output| output.folder.clone()).collect();
    assert_eq!(
        folders,
        [
            target.join("check/debug"),
            target.join("check/aarch64-apple-ios/debug")
        ]
    );
    for output in &found {
        assert_eq!(output.root, "target");
        remove(&t.root, output).unwrap();
    }
    assert!(!target.join("check/debug/deps").exists());
    assert!(target.join("mine/debug/deps").exists());
}

/// Any profile but "debug" keeps its finished programs: only what Cargo needs to make them goes.
#[test]
fn another_profile_gives_back_its_parts_and_keeps_its_programs() {
    let t = project();
    let target = t.root.join("target");
    let profiles = [
        target.join("release"),
        target.join("release-mobile"),
        target.join("aarch64-apple-ios/release-mobile"),
    ];
    for profile in &profiles {
        parts(profile);
        programs(profile);
        // Linked, as on Linux: a second name of a file in "deps".
        fs::hard_link(
            profile.join("deps/my_app-0123456789abcdef"),
            profile.join("linked"),
        )
        .unwrap();
        put(&profile.join("deps/other-0123456789abcdef"), 2 * MIB);
    }
    let found = cargo(&t.root);
    assert_eq!(found.len(), 3, "{found:?}");
    for output in &found {
        let freed = remove(&t.root, output).unwrap();
        // The linked file stays under its other name, so its bytes do not count.
        let two = 2 * MIB as u64;
        assert!((two..two + MIB as u64).contains(&freed), "{freed}");
    }
    for profile in &profiles {
        for gone in ["deps", ".fingerprint", "build"] {
            assert!(!profile.join(gone).exists(), "{gone}");
        }
        for stays in PROGRAMS.iter().chain(&["linked"]) {
            assert!(profile.join(stays).exists(), "{stays}");
        }
    }
    assert!(cargo(&t.root).is_empty(), "programs alone are no output");
}

/// The debug symbols of a release lie in "deps", and a link beside the program leads there.
#[test]
fn debug_symbols_of_a_release_stay() {
    let t = project();
    let release = t.root.join("target/release");
    parts(&release);
    let symbols = release.join("deps/my_app-0123456789abcdef.dSYM/Contents/Info.plist");
    put(&symbols, 20);
    put(&release.join("build/my-app-1/out/big"), 2 * MIB);
    let found = cargo(&t.root);
    assert_eq!(found.len(), 1, "{found:?}");
    remove(&t.root, &found[0]).unwrap();
    assert!(symbols.exists());
    assert!(!release.join("build").exists());
    assert_eq!(asides(&found[0]), 0);
}

/// "swift build" of Swift 6 keeps everything below "out", with a link where "debug" was.
fn swift_out(build: &Path) {
    let out = build.join("out");
    put(&build.join("workspace-state.json"), 2);
    put(&out.join("Products/Debug/App"), 2 * MIB);
    let inner = out.join("Intermediates.noindex");
    put(&inner.join("XCBuildData/build.db"), 100);
    put(&inner.join("App.build/Debug/App.o"), 2 * MIB);
    std::os::unix::fs::symlink("out/Products/Debug", build.join("debug")).unwrap();
}

#[test]
fn the_newer_swift_layout_is_found_and_its_own_database_is_no_reason_to_stay() {
    let t = project();
    let build = t.root.join("ios/.build");
    put(&t.root.join("ios/Package.swift"), 10);
    swift_out(&build);
    put(&build.join("checkouts/lib/file"), 10);
    let names = manifests(&["ios/Package.swift"]);
    let found = find(&t.root, &names);
    assert_eq!(found.len(), 1, "{found:?}");
    remove(&t.root, &found[0]).unwrap();
    assert!(!build.join("out").exists());
    assert!(build.join("checkouts/lib/file").exists());
    assert!(build.join("workspace-state.json").exists());

    // A database that is not the build system's own keeps it.
    fs::remove_file(build.join("debug")).unwrap();
    swift_out(&build);
    put(&build.join("out/Products/Debug/notes.sqlite"), 10);
    let found = find(&t.root, &names);
    assert_eq!(
        remove(&t.root, &found[0]),
        Err(Kept::Holds("a database file"))
    );
    assert!(build.join("out/Products/Debug/App").exists());
}

#[test]
fn a_swift_release_in_the_newer_layout_stays() {
    let t = project();
    let build = t.root.join("ios/.build");
    put(&t.root.join("ios/Package.swift"), 10);
    swift_out(&build);
    put(&build.join("out/Products/Release/App"), 10);
    assert!(find(&t.root, &manifests(&["ios/Package.swift"])).is_empty());
}

#[test]
fn the_index_of_the_older_swift_layout_is_the_tools_own() {
    let t = project();
    let build = t.root.join("ios/.build");
    let debug = build.join("arm64-apple-macosx/debug");
    put(&t.root.join("ios/Package.swift"), 10);
    put(&build.join("workspace-state.json"), 2);
    put(&debug.join("App.o"), 2 * MIB);
    put(&debug.join("index/db/v13/p1--1/data.mdb"), 10);
    let found = find(&t.root, &manifests(&["ios/Package.swift"]));
    remove(&t.root, &found[0]).unwrap();
    assert!(!debug.exists());
}

/// Copies share their blocks on APFS, so each one alone frees nothing. Together they are worth it.
#[cfg(target_os = "macos")]
#[test]
fn copies_of_each_other_are_worth_removing() {
    let t = project();
    let debug = t.root.join("target/debug");
    parts(&debug);
    let made = debug.join("deps/my_app-0123456789abcdef");
    fs::copy(&made, debug.join("my-app")).unwrap();
    let found = cargo(&t.root);
    remove(&t.root, &found[0]).unwrap();
    assert!(!made.exists() && !debug.join("my-app").exists());
}
