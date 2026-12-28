//! What real build tools leave, measured on a busy Mac on 2026-12-28 (docs/design/devlog/2026-12-29-storage-diet-wave-4.md):
//! programs Cargo copied out of "deps", target folders inside a target folder, profiles with a name of
//! their own, and SwiftPM's newer layout.

use std::fs;
use std::path::Path;

use super::producers::find;
use super::remove::Kept;
use super::tests::{MIB, TAG, Tree, asides, manifests, put, remove};

const MANIFEST: &str = "[package]\nname = \"my-app\"\nversion = \"0.1.0\"\n\n[lib]\ncrate-type = [\"lib\", \"staticlib\", \"cdylib\"]\n\n[[bin]]\nname = \"tool\"\npath = \"src/tool.rs\"\n";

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

fn release_with(name: &str, bytes: &[u8]) -> (Tree, std::path::PathBuf) {
    let t = project();
    let release = t.root.join("target/release");
    parts(&release);
    put(&release.join("build/my-app-1/out/big"), 2 * MIB);
    put(&release.join("my-app"), 10);
    let path = release.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    let found = cargo(&t.root);
    assert_eq!(found.len(), 1, "{found:?}");
    remove(&t.root, &found[0]).unwrap();
    assert!(release.join("my-app").exists());
    (t, release)
}

/// On macOS a release with debug info but no ".dSYM" keeps that info in the object files (Cargo's default),
/// and the program only says where they are.
#[test]
fn debug_info_in_the_object_files_of_a_release_stays() {
    let object = b"\xcf\xfa\xed\xfe....__debug_info\0\0\0\0__DWARF\0\0";
    for (name, bytes) in [
        ("deps/my_app-1.my_app.cgu.0.rcgu.o", &object[..]),
        ("deps/my_app-1.dwo", b"x"),
        ("deps/my_app-1.dwp", b"x"),
    ] {
        let (_t, release) = release_with(name, bytes);
        assert!(release.join(name).exists(), "{name}");
        assert!(
            release.join("deps/my_app-0123456789abcdef").exists(),
            "{name}"
        );
        assert!(!release.join("build").exists(), "{name}");
    }
    let (_t, release) = release_with("deps/my_app-1.rcgu.o", b"\xcf\xfa\xed\xfe....__text");
    assert!(
        !release.join("deps").exists(),
        "no debug info, no reason to stay"
    );
}

/// A finished program can load these when it starts.
#[test]
fn libraries_a_release_program_loads_stay() {
    for name in ["libnative.dylib", "libnative.so", "libnative.so.3"] {
        let name = format!("build/native-1/out/lib/{name}");
        let (_t, release) = release_with(&name, b"x");
        assert!(release.join(&name).exists(), "{name}");
        assert!(!release.join("deps").exists(), "{name}");
    }
    // A Rust library linked dynamically lies in "deps".
    let t = project();
    let manifest = MANIFEST.replace("cdylib", "dylib");
    fs::write(t.root.join("Cargo.toml"), manifest).unwrap();
    let release = t.root.join("target/release");
    parts(&release);
    put(&release.join("build/my-app-1/out/big"), 2 * MIB);
    let found = cargo(&t.root);
    remove(&t.root, &found[0]).unwrap();
    assert!(release.join("deps/my_app-0123456789abcdef").exists());
    assert!(!release.join("build").exists());
}

#[test]
fn finished_examples_of_a_release_stay() {
    let (_t, release) = release_with("examples/demo", b"x");
    assert!(release.join("examples/demo").exists());
    assert!(!release.join("deps").exists());
}

/// Which files stay in "target/debug" when the project has these manifests.
fn left_with(manifests_of: &[(&str, &str)], names: &[&str]) -> Vec<String> {
    let t = project();
    let mut listed = Vec::new();
    for (folder, text) in manifests_of {
        let folder = t.root.join(folder);
        fs::create_dir_all(folder.join("src")).unwrap();
        fs::write(folder.join("Cargo.toml"), text).unwrap();
        fs::write(folder.join("src/main.rs"), "fn main() {}").unwrap();
        let at = folder.join("Cargo.toml");
        let at = at.strip_prefix(&t.root).unwrap().to_str().unwrap();
        listed.push(at.trim_start_matches("./").to_owned());
    }
    let debug = t.root.join("target/debug");
    parts(&debug);
    for name in names {
        put(&debug.join(name), 10);
    }
    let found = find(&t.root, &listed);
    assert_eq!(found.len(), 1, "{found:?}");
    remove(&t.root, &found[0]).unwrap();
    let mut left: Vec<String> = names
        .iter()
        .filter(|name| debug.join(name).exists())
        .map(|name| (*name).to_owned())
        .collect();
    left.sort();
    left
}

#[test]
fn only_names_cargo_really_writes_count() {
    // The program made from "src/main.rs" has a name of its own.
    let renamed = "[package]\nname = \"my-tool\"\n[[bin]]\nname = \"mt\"\npath = \"src/main.rs\"\n";
    assert_eq!(
        left_with(&[(".", renamed)], &["my-tool", "mt"]),
        ["my-tool"]
    );
    // Cargo looks for no programs by itself.
    let off = "[package]\nname = \"my-tool\"\nautobins = false\n";
    assert_eq!(
        left_with(&[(".", off)], &["my-tool", "extra"]),
        ["extra", "my-tool"]
    );
    // Only the kinds of library the manifest asks for.
    let plain = "[package]\nname = \"my-tool\"\n[lib]\n";
    let kinds = [
        "libmy_tool.rlib",
        "libmy_tool.a",
        "libmy_tool.dylib",
        "libmy_tool.so",
    ];
    assert_eq!(
        left_with(&[(".", plain)], &kinds),
        ["libmy_tool.a", "libmy_tool.dylib", "libmy_tool.so"]
    );
}

#[test]
fn packages_that_build_elsewhere_do_not_count() {
    let package = |name: &str| format!("[package]\nname = \"{name}\"\n");
    let root = "[workspace]\nmembers = [\"in\"]\nexclude = [\"out\"]\n";
    let (inside, outside) = (package("in"), package("out"));
    let own = format!("{}[workspace]\n", package("own"));
    let below = package("below");
    let all = [
        (".", root),
        ("in", inside.as_str()),
        ("out", outside.as_str()),
        ("own", own.as_str()),
        ("own/below", below.as_str()),
    ];
    // Those three have a "target" of their own.
    assert_eq!(
        left_with(&all, &["in", "out", "own", "below"]),
        ["below", "out", "own"]
    );
    // Without a workspace only the package itself builds there.
    let alone = package("alone");
    assert_eq!(
        left_with(&[(".", &alone), ("in", &inside)], &["alone", "in"]),
        ["in"]
    );
}

/// Git lists a manifest with a merge conflict three times.
#[test]
fn a_manifest_listed_twice_is_one_output() {
    let t = project();
    parts(&t.root.join("target/debug"));
    let found = find(
        &t.root,
        &manifests(&["Cargo.toml", "Cargo.toml", "Cargo.toml"]),
    );
    assert_eq!(found.len(), 1);
}

/// A build that starts and ends while the output is read has nothing open at either look.
#[test]
fn a_change_while_it_was_read_puts_everything_back() {
    for in_place in [false, true] {
        let t = project();
        let debug = t.root.join("target/debug");
        parts(&debug);
        programs(&debug);
        let found = cargo(&t.root);
        let looks = std::cell::Cell::new(0);
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        let touch = |path: &Path| {
            let file = fs::File::options().write(true).open(path).unwrap();
            file.set_modified(later).unwrap();
        };
        let look = || {
            looks.set(looks.get() + 1);
            if looks.get() == 2 && in_place {
                touch(&debug.join("tool"));
            } else if looks.get() == 2 {
                for entry in fs::read_dir(&debug).unwrap().flatten() {
                    let made = entry.path().join("my_app-0123456789abcdef");
                    if made.exists() {
                        touch(&made);
                    }
                }
            }
            Some(Vec::new())
        };
        let kept = super::tests::remove_with(&t.root, &found[0], &look, &|| false);
        assert_eq!(kept, Err(Kept::Changed), "in place {in_place}");
        assert!(debug.join("deps/my_app-0123456789abcdef").exists());
        assert!(debug.join("tool").exists() && debug.join("my-app").exists());
        assert_eq!(asides(&found[0]), 0);
    }
}

/// An example built alone keeps its own debug info in "examples", and the rest of it in "deps".
#[test]
fn debug_info_of_a_release_example_keeps_deps() {
    let object = b"\xcf\xfa\xed\xfe....__debug_info\0\0\0\0__DWARF\0\0";
    let (_t, release) = release_with("examples/demo-1.demo.cgu.0.rcgu.o", object);
    assert!(release.join("deps/my_app-0123456789abcdef").exists());
    assert!(!release.join("build").exists());
}

/// Whether "deps" of a release stays when the project has these manifests.
fn keeps_release_deps(manifests_of: &[(&str, &str)]) -> bool {
    let t = project();
    let mut listed = Vec::new();
    for (folder, text) in manifests_of {
        fs::create_dir_all(t.root.join(folder)).unwrap();
        let name = format!("{folder}/Cargo.toml");
        fs::write(t.root.join(&name), text).unwrap();
        listed.push(name.trim_start_matches("./").to_owned());
    }
    let release = t.root.join("target/release");
    parts(&release);
    put(&release.join("build/my-app-1/out/big"), 2 * MIB);
    let found = find(&t.root, &listed);
    assert_eq!(found.len(), 1, "{found:?}");
    remove(&t.root, &found[0]).unwrap();
    assert!(!release.join("build").exists());
    release.join("deps").exists()
}

#[test]
fn what_a_manifest_says_or_does_not_say_can_keep_the_deps_of_a_release() {
    let alone = "[package]\nname = \"alone\"\n";
    assert!(!keeps_release_deps(&[(".", alone)]));
    // A library of a package that is no member of a workspace, but may be a dependency.
    let dynamic = "[package]\nname = \"helper\"\n[lib]\ncrate-type = [\"dylib\"]\n";
    assert!(keeps_release_deps(&[(".", alone), ("helper", dynamic)]));
    // With a merge conflict nobody can tell.
    assert!(keeps_release_deps(&[
        (".", alone),
        ("helper", "<<<<<<< ours\n")
    ]));
    // Debug info for some packages only: their object files are inside the libraries in "deps".
    let some = format!("{alone}[profile.release.package.serde]\ndebug = 1\n");
    assert!(keeps_release_deps(&[(".", &some)]));
    let dev = format!("{alone}[profile.dev.package.serde]\ndebug = 1\n");
    assert!(!keeps_release_deps(&[(".", &dev)]));
}

/// A manifest in the worktree that no workspace has as a member, such as one a test reads.
#[test]
fn only_members_and_what_they_depend_on_count() {
    let root = "[workspace]\nmembers = [\"crates/*\", \"tools/one\"]\n\
                [workspace.dependencies]\nshared = { path = \"libs/shared\" }\n";
    let package = |name: &str| format!("[package]\nname = \"{name}\"\n");
    let member = format!(
        "{}[dependencies]\nnear = {{ path = \"../../libs/near\" }}\nshared.workspace = true\n\
         [target.'cfg(unix)'.dev-dependencies]\nfar = {{ path = \"../../libs/far\" }}\n",
        package("a")
    );
    let names = ["a", "one", "near", "far", "shared", "report", "two"];
    let texts = names.map(package);
    let all = [
        (".", root),
        ("crates/a", member.as_str()),
        ("tools/one", texts[1].as_str()),
        ("libs/near", texts[2].as_str()),
        ("libs/far", texts[3].as_str()),
        ("libs/shared", texts[4].as_str()),
        ("crates/a/tests/fixtures/demo", texts[5].as_str()),
        ("tools/two", texts[6].as_str()),
    ];
    assert_eq!(left_with(&all, &names), ["report", "two"]);
}
