//! Libraries that programs without the fence load, in an installation of Homebrew and elsewhere. The programs and
//! libraries are made of the few bytes in which a loader reads names.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use goat2_engine_api::vault_fence::{FencedCommand, HostFence, UnfencedStart};

use super::super::binary::Format;
use super::super::keeper::Keeper;
use super::super::libraries::{Binaries, System};
use super::super::loader_cache::Cache;
use super::super::programs::Kind;
use super::super::{ProgramRefusal, SessionInput, VaultFence};
use super::binaries::Binary;
use super::sessions::start;
use super::{Host, chosen, file, is_pinned, link, policy_of, session};

const IS_MACOS: bool = cfg!(target_os = "macos");
/// The folder `lib` beside the one with the program.
const BESIDE: &str = if IS_MACOS {
    "@loader_path/../lib"
} else {
    "$ORIGIN/../lib"
};

/// How a program names a library that it looks for in its own list of folders.
fn listed(name: &str) -> String {
    if IS_MACOS {
        format!("@rpath/{name}")
    } else {
        name.to_owned()
    }
}

/// A program that names these libraries.
fn native(path: &Path, needed: &[&Path]) {
    let needed: Vec<&str> = needed.iter().map(|path| path.to_str().unwrap()).collect();
    Binary {
        needed: &needed,
        ..Binary::default()
    }
    .write(path);
}

fn on(host: &Host, folders: &[&str]) -> Arc<VaultFence> {
    let fence = host.fence();
    (fence
        .programs
        .record(&host.path(folders), host.chosen.clone()))
    .unwrap();
    fence
}

fn ask(fence: &VaultFence, name: &Path) -> Result<UnfencedStart, ProgramRefusal> {
    Ok((fence.unfenced_start(name, &[], None)?).expect("agents are held back"))
}

fn reason(refusal: &ProgramRefusal) -> &'static str {
    match refusal.cause() {
        ProgramRefusal::CannotProtect { reason, .. } => reason,
        other => panic!("{other:?}"),
    }
}

/// Node of Homebrew with a library of another package. Gives the program and the library.
fn brewed(host: &Host, prefix: &Path) -> (PathBuf, PathBuf) {
    let library = prefix.join("Cellar/libuv/1.0/lib/libuv");
    native(&library, &[]);
    link(&prefix.join("opt/libuv"), &prefix.join("Cellar/libuv/1.0"));
    link(&prefix.join("lib/libuv"), &library);
    let node = prefix.join("Cellar/node/24.1/bin/node");
    native(&node, &[&prefix.join("opt/libuv/lib/libuv")]);
    link(&prefix.join("bin/node"), &node);
    assert!(prefix.starts_with(&host.home));
    (prefix.join("bin/node"), library)
}

#[test]
fn all_packages_of_homebrew_are_read_only_and_bin_stays_open() {
    // The last one is where Homebrew lies on Linux, below another home folder.
    for name in ["brew", "opt/homebrew", ".linuxbrew"] {
        let host = Host::new();
        let prefix = host.homebrew(name);
        let (node, library) = brewed(&host, &prefix);
        let fence = on(&host, &[&format!("{name}/bin")]);
        assert_eq!(ask(&fence, Path::new("node")).unwrap().program, node);
        let plan = policy_of(&fence, &session("t1")).plan().unwrap();
        for path in [
            library,
            prefix.join("opt/libuv"),
            prefix.join("lib/libuv"),
            // What agents could add.
            prefix.join("Cellar/libuv/2.0/lib/libuv"),
            prefix.join("opt/other"),
            prefix.join("lib/libother"),
            prefix.join("etc/openssl@3/openssl.cnf"),
            prefix.join("Frameworks/Other.framework"),
        ] {
            assert!(plan.protects(&path), "{path:?}");
            assert!(fence.agent_writable(&path) != path.exists(), "{path:?}");
        }
        assert!(is_pinned(&plan, &node), "{:#?}", plan.mounts);
        assert!(!plan.protects(&prefix.join("bin/new-tool")));
        assert!(!plan.protects(&prefix.join("var/log")));
    }
}

/// Each kind of entry on the list brings the installation with it.
#[test]
fn every_recorded_program_script_and_tool_brings_its_homebrew() {
    type Put = fn(&mut Host, &Path) -> PathBuf;
    let puts: [(&str, Put); 6] = [
        ("a provider by name", |_, version| {
            native(&version.join("bin/claude"), &[]);
            version.join("bin/claude")
        }),
        ("an interpreter", |_, version| {
            native(&version.join("bin/deno"), &[]);
            version.join("bin/deno")
        }),
        ("a program from the settings", |host, version| {
            let program = version.join("bin/own");
            native(&program, &[]);
            host.chosen.programs = vec![chosen(&program)];
            program
        }),
        ("a script from the settings", |host, version| {
            let script = version.join("libexec/cli.js");
            file(&script, "run()\n");
            host.chosen.arguments = vec![chosen(&script)];
            script
        }),
        (
            "a program that starts with one of Homebrew",
            |host, version| {
                native(&version.join("bin/sh"), &[]);
                let script = host.home.join("own/tool");
                file(
                    &script,
                    &format!("#!{}\n", version.join("bin/sh").display()),
                );
                host.chosen.programs = vec![chosen(&script), chosen(&version.join("bin/sh"))];
                script
            },
        ),
        ("op", |host, version| {
            std::fs::create_dir_all(host.home.join(".config/op")).unwrap();
            native(&version.join("bin/op"), &[]);
            version.join("bin/op")
        }),
    ];
    for (what, put) in puts {
        let mut host = Host::new();
        let prefix = host.homebrew("brew");
        let program = put(&mut host, &prefix.join("Cellar/package/1.0"));
        let name = program.file_name().unwrap();
        if program.starts_with(&prefix) {
            link(&prefix.join("bin").join(name), &program);
        }
        let fence = on(&host, &["brew/bin"]);
        let plan = policy_of(&fence, &session("t1")).plan().unwrap();
        for path in ["Cellar/other/1/lib/x", "opt/x", "lib/x", "etc/x"] {
            assert!(plan.protects(&prefix.join(path)), "{what}: {path}");
        }
    }
}

/// Agents could not write there at any time.
#[test]
fn a_new_version_from_homebrew_counts_at_once() {
    let host = Host::new();
    let prefix = host.homebrew("brew");
    let (node, _) = brewed(&host, &prefix);
    let fence = on(&host, &["brew/bin"]);
    drop(start(&fence, "t1"));
    let newer = prefix.join("Cellar/node/25.0/bin/node");
    native(&newer, &[&prefix.join("opt/libuv/lib/libuv")]);
    std::fs::remove_file(&node).unwrap();
    link(&node, &newer);
    for fence in [&fence, &host.fence()] {
        assert_eq!(ask(fence, Path::new("node")).unwrap().program, node);
    }
}

#[test]
fn an_incomplete_homebrew_is_refused() {
    for name in ["opt", "lib", "etc", "Frameworks"] {
        let host = Host::new();
        let prefix = host.homebrew("brew");
        native(&prefix.join("Cellar/node/24.1/bin/node"), &[]);
        link(
            &prefix.join("bin/node"),
            &prefix.join("Cellar/node/24.1/bin/node"),
        );
        std::fs::remove_dir_all(prefix.join(name)).unwrap();
        let answer = ask(&on(&host, &["brew/bin"]), Path::new("node"));
        if name == "Frameworks" && !IS_MACOS {
            answer.unwrap();
        } else {
            let refused = answer.unwrap_err();
            assert!(
                reason(&refused).contains("brew doctor"),
                "{name}: {refused}"
            );
        }
    }
}

/// Then the folders of Homebrew cannot be read-only.
#[test]
fn a_homebrew_that_holds_a_folder_agents_need_is_refused() {
    type Change = fn(&Host, &Path);
    let cases: [(&str, Change); 3] = [
        ("the home folder", |host, folder| link(folder, &host.home)),
        ("the folder for temporary files", |_, folder| {
            link(folder, &std::env::temp_dir());
        }),
        ("worktrees", |host, folder| {
            std::fs::create_dir_all(host.data.join("worktrees")).unwrap();
            link(folder, &host.data.join("worktrees"));
        }),
    ];
    for (what, change) in cases {
        let host = Host::new();
        let prefix = host.homebrew("brew");
        brewed(&host, &prefix);
        std::fs::remove_dir(prefix.join("Frameworks")).unwrap();
        change(&host, &prefix.join("Frameworks"));
        let fence = on(&host, &["brew/bin"]);
        let refused = ask(&fence, Path::new("node")).unwrap_err();
        assert!(reason(&refused).contains("also holds"), "{what}: {refused}");
        // The others still start.
        policy_of(&fence, &session("t1")).plan().unwrap();
    }
    // People put the tools of one package on PATH. Agents do not write to them.
    let host = Host::new();
    let prefix = host.homebrew("brew");
    let (node, _) = brewed(&host, &prefix);
    link(&prefix.join("opt/node"), &prefix.join("Cellar/node/24.1"));
    let fence = on(&host, &["brew/opt/node/bin", "brew/bin"]);
    let path = host.path(&["brew/opt/node/bin", "brew/bin"]);
    let started = fence.unfenced_start(Path::new("node"), &[], Some(&path));
    assert_ne!(started.unwrap().unwrap().program, node);
}

/// GOAT learns of a work folder only when something starts in it.
#[test]
fn a_program_gives_way_to_a_work_folder_in_its_homebrew() {
    let host = Host::new();
    // The whole home folder looks like an installation.
    for folder in ["bin", "opt", "lib", "etc", "Frameworks"] {
        std::fs::create_dir_all(host.home.join(folder)).unwrap();
    }
    native(&host.home.join("Cellar/node/24.1/bin/node"), &[]);
    link(
        &host.home.join("bin/node"),
        &host.home.join("Cellar/node/24.1/bin/node"),
    );
    let work = host.home.join("lib/project");
    std::fs::create_dir_all(&work).unwrap();
    let fence = on(&host, &["bin"]);
    policy_of(&fence, &session("t1")).plan().unwrap();
    ask(&fence, Path::new("node")).unwrap();
    let input = SessionInput {
        workspaces: std::slice::from_ref(&work),
        ..session("t2")
    };
    let plan = policy_of(&fence, &input).plan().unwrap();
    assert!(!plan.protects(&work.join("main.rs")));
    // Without the folders of this machine, where the administrator can have put one that counts.
    let path = std::env::join_paths([host.home.join("bin")]).unwrap();
    for fence in [&fence, &host.fence()] {
        let answer = fence.unfenced_start(Path::new("node"), &[], Some(&path));
        let refused = answer.unwrap_err();
        assert!(!fence.programs.keep().contains(&host.home.join("lib")));
        assert!(
            matches!(
                refused.cause(),
                ProgramRefusal::CannotProtect { .. } | ProgramRefusal::NotRecorded { .. }
            ),
            "{refused:?}"
        );
    }
}

/// Claude in a folder of its own, with one library beside it, one at a full path, and one that the first one needs.
fn claude_with_libraries(host: &Host) -> (PathBuf, [PathBuf; 3]) {
    let app = host.home.join("apps/claude");
    let far = host.home.join("own/libfar");
    let (beside, inner) = (app.join("lib/libbeside"), app.join("lib/libinner"));
    Binary {
        needed: &[&listed("libbeside"), far.to_str().unwrap()],
        rpaths: &[BESIDE],
        ..Binary::default()
    }
    .write(&app.join("bin/claude"));
    Binary {
        needed: &[&listed("libinner")],
        ..Binary::default()
    }
    .write(&beside);
    native(&far, &[]);
    native(&inner, &[]);
    (app.join("bin/claude"), [beside, far, inner])
}

#[test]
fn libraries_in_other_folders_are_protected_like_the_program() {
    let host = Host::new();
    let (program, libraries) = claude_with_libraries(&host);
    let fence = on(&host, &["apps/claude/bin"]);
    assert_eq!(ask(&fence, Path::new("claude")).unwrap().program, program);
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    for library in &libraries {
        assert!(plan.protects(library), "{library:?}");
        assert!(!fence.agent_writable(library), "{library:?}");
    }
    assert!(!plan.protects(&host.home.join("own/other")));

    // A session that has ended could have put this there.
    drop(start(&fence, "t1"));
    let planted = host.home.join("planted/libfar");
    native(&planted, &[]);
    std::fs::remove_file(&libraries[1]).unwrap();
    link(&libraries[1], &planted);
    let refused = ask(&fence, Path::new("claude")).unwrap_err();
    assert!(
        reason(&refused).contains("could change before"),
        "{refused}"
    );
}

/// The library was there first, and a session that still runs did not find it read-only.
#[test]
fn a_library_that_a_running_session_could_change_does_not_count() {
    let host = Host::new();
    let fence = on(&host, &[]);
    let (_, state) = start(&fence, "t1");
    let (program, libraries) = claude_with_libraries(&host);
    // It could write to the library and not to the program.
    let own = host.data.join("tools/claude");
    native(&own, &[&libraries[1]]);
    assert!(fence.program_installed("claude", &program).is_err());
    let refused = ask(&fence, &own).unwrap_err();
    assert!(
        reason(&refused).contains("could change before"),
        "{refused}"
    );
    drop(state);
    fence.program_installed("claude", &program).unwrap();
    ask(&fence, Path::new("claude")).unwrap();
}

#[test]
fn a_library_that_cannot_be_protected_refuses_the_program() {
    type Change = fn(&Host, &[PathBuf; 3]);
    let cases: [(&str, Change); 5] = [
        ("a library it loads has a second name", |host, libraries| {
            std::fs::hard_link(&libraries[1], host.home.join("second")).unwrap();
        }),
        ("a library it loads has a second name", |host, libraries| {
            std::fs::hard_link(&libraries[2], host.home.join("second")).unwrap();
        }),
        ("looks for a library in a folder", |_, libraries| {
            std::fs::remove_file(&libraries[1]).unwrap();
        }),
        ("looks for a library in a folder", |_, libraries| {
            std::fs::remove_dir_all(libraries[0].parent().unwrap()).unwrap();
        }),
        ("cannot read which libraries", |_, libraries| {
            let whole = std::fs::read(&libraries[1]).unwrap();
            std::fs::write(&libraries[1], &whole[..20]).unwrap();
        }),
    ];
    for (expected, change) in cases {
        let host = Host::new();
        let (_, libraries) = claude_with_libraries(&host);
        change(&host, &libraries);
        let fence = on(&host, &["apps/claude/bin"]);
        let refused = ask(&fence, Path::new("claude")).unwrap_err();
        assert!(reason(&refused).contains(expected), "{expected}: {refused}");
        policy_of(&fence, &session("t1")).plan().unwrap();
    }
}

/// An earlier folder in the list does not have it, so an agent could put one there.
#[test]
fn a_folder_that_is_searched_first_must_be_closed_too() {
    let host = Host::new();
    let first = host.home.join("bin");
    Binary {
        needed: &[&listed("liba")],
        rpaths: &[first.to_str().unwrap(), BESIDE],
        ..Binary::default()
    }
    .write(&host.home.join("app/bin/claude"));
    native(&host.home.join("app/lib/liba"), &[]);
    std::fs::create_dir_all(&first).unwrap();
    let fence = on(&host, &["bin", "app/bin"]);
    let path = host.path(&["bin", "app/bin"]);
    let refused = fence
        .unfenced_start(Path::new("claude"), &[], Some(&path))
        .unwrap_err();
    // On Linux it depends on whether agents need the folder.
    if IS_MACOS
        || std::env::var_os("PATH")
            .is_some_and(|own| std::env::split_paths(&own).any(|own| own == first))
    {
        assert!(
            reason(&refused).contains("looks for a library"),
            "{refused}"
        );
    }
}

/// The one of the person's own build tool, for example, that uses OpenSSL of Homebrew.
#[test]
fn a_library_of_homebrew_brings_its_installation() {
    let host = Host::new();
    let prefix = host.homebrew("brew");
    brewed(&host, &prefix);
    native(
        &host.home.join("app/claude"),
        &[&prefix.join("opt/libuv/lib/libuv")],
    );
    let fence = on(&host, &["app"]);
    ask(&fence, Path::new("claude")).unwrap();
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&prefix.join("etc/openssl@3/openssl.cnf")));
    assert!(plan.protects(&prefix.join("Cellar/other/1.0/lib/x")));
}

/// The rules for Linux, with files of its format. Its loader takes what lies in a folder under the right name.
#[test]
fn folders_and_loaders_of_linux() {
    let system = System {
        format: Format::Elf,
        own: vec!["/usr/lib".into()],
        folders: vec!["/usr/lib".into()],
        has_cached: |_| false,
        cache: Cache::default(),
        preload: None,
    };
    let host = Host::new();
    let fence = host.fence();
    let program = host.home.join("app/bin/claude");
    let library = host.home.join("app/lib/liba.so");
    let write = |path: &Path, binary: &Binary<'_>| {
        file(path, "");
        std::fs::write(path, binary.elf()).unwrap();
    };
    let state = fence.programs.state();
    let judge = |binary: &Binary<'_>, path: &[&str], system: &System| {
        write(&program, binary);
        let look = fence.programs.look(&state, &host.path(path));
        let binaries = Binaries::default();
        let mut keeper = Keeper::new(&program, &look, &binaries);
        keeper.system = system;
        keeper.keep(&program);
        keeper.keep_libraries(&program)?;
        keeper.done()
    };
    write(&library, &Binary::default());
    let first = host.home.join("first");
    std::fs::create_dir_all(&first).unwrap();
    let folders = [first.to_str().unwrap(), "$ORIGIN/../lib"];
    let binary = Binary {
        needed: &["liba.so"],
        rpaths: &folders,
        ..Binary::default()
    };
    // Both folders as a whole: a newer one in a subfolder comes before the library.
    let parts = judge(&binary, &[], &system).unwrap();
    for folder in [&first, &host.home.join("app/lib")] {
        assert!(parts.keep.contains(folder), "{:?}", parts.keep);
    }
    // A link in one of them leads to a file that agents could make.
    link(&first.join("liba.so"), &host.home.join("later/liba.so"));
    let refused = judge(&binary, &[], &system).unwrap_err();
    assert!(
        reason(&refused).contains("looks for a library"),
        "{refused}"
    );
    std::fs::remove_file(first.join("liba.so")).unwrap();
    // One that agents need, and one that they could make.
    let refused = judge(&binary, &["first"], &system).unwrap_err();
    assert!(
        reason(&refused).contains("looks for a library"),
        "{refused}"
    );
    std::fs::remove_dir(&first).unwrap();
    let refused = judge(&binary, &[], &system).unwrap_err();
    assert!(
        reason(&refused).contains("looks for a library"),
        "{refused}"
    );
    // The administrator listed a folder of this user.
    let open = System {
        folders: vec![host.home.join("app/lib")],
        ..system
    };
    let plain = Binary {
        needed: &["liba.so"],
        ..Binary::default()
    };
    let refused = judge(&plain, &[], &open).unwrap_err();
    assert!(
        reason(&refused).contains("looks for a library"),
        "{refused}"
    );
    // Where a loader looks is written in it.
    let loader = host.home.join("glibc/lib/ld-linux.so.2");
    write(&loader, &Binary::default());
    let own = Binary {
        interpreter: loader.to_str(),
        ..Binary::default()
    };
    let refused = judge(&own, &[], &open).unwrap_err();
    assert!(reason(&refused).contains("a loader"), "{refused}");
}

/// A provider as npm or bun installs it, with many files. Gives its folder.
fn package(host: &Host) -> PathBuf {
    let package = host.home.join("npm/lib/node_modules/provider");
    file(&package.join("package.json"), "{}");
    file(&package.join("cli.js"), "#!/bin/sh\n");
    link(&host.home.join("npm/bin/gemini"), &package.join("cli.js"));
    for i in 0..3000 {
        let name = package.join(format!("node_modules/dependency{}/file{i}.js", i / 50));
        std::fs::create_dir_all(name.parent().unwrap()).unwrap();
        std::fs::write(name, "x").unwrap();
    }
    link(
        &package.join("node_modules/.bin/tool"),
        Path::new("../dependency0/file0.js"),
    );
    package
}

#[test]
fn a_package_of_npm_must_have_no_file_with_a_name_elsewhere() {
    let host = Host::new();
    let package = package(&host);
    let one = package.join("node_modules/dependency7/file350.js");
    // Two names in the package itself do no harm.
    std::fs::hard_link(&one, package.join("node_modules/dependency8/same.js")).unwrap();
    let fence = on(&host, &["npm/bin"]);
    let name = Path::new("gemini");
    ask(&fence, name).unwrap();
    // As pnpm does it. Whoever writes to the one in the store changes this one.
    std::fs::create_dir_all(host.home.join("store")).unwrap();
    std::fs::hard_link(&one, host.home.join("store/file")).unwrap();
    let refused = ask(&fence, name).unwrap_err();
    assert!(reason(&refused).contains("second name"), "{refused}");
    // Before anything is written down.
    let _ = std::fs::remove_file(host.data.join("vault-fence-programs.json"));
    let refused = ask(&on(&host, &["npm/bin"]), name).unwrap_err();
    assert!(reason(&refused).contains("second name"), "{refused}");
}

#[test]
fn a_package_with_too_many_files_is_refused() {
    let host = Host::new();
    package(&host);
    let fence = on(&host, &["npm/bin"]);
    let program = host.home.join("npm/bin/gemini");
    let state = fence.programs.state();
    let look = fence.programs.look(&state, "".as_ref());
    let parts = fence
        .programs
        .parts(&look, &state, &Kind::Program, &program)
        .unwrap();
    let look = |limit| fence.programs.look_at_most(limit, &state, &program, &parts);
    look(4000).unwrap();
    assert!(reason(&look(1000).unwrap_err()).contains("too many files"));
}

/// The list decides what policies protect, so what was read before belongs to an earlier time.
#[test]
fn what_files_name_is_read_again_when_the_list_changes() {
    let host = Host::new();
    let (program, libraries) = claude_with_libraries(&host);
    let other = host.home.join("own/grok");
    native(&other, &[]);
    let fence = on(&host, &["apps/claude/bin"]);
    let keeps = || fence.programs.keep().contains(&libraries[1]);
    assert!(keeps());
    // Not what the file says.
    (fence.programs.state().binaries).remember(&program, Vec::new());
    assert!(!keeps(), "what is remembered counts");
    fence.program_installed("grok", &other).unwrap();
    assert!(keeps());
    (fence.programs.state().binaries).remember(&program, Vec::new());
    std::fs::remove_file(&other).unwrap();
    // The other one is lost with this start.
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(keeps() && plan.protects(&libraries[1]));
}

/// Node loads such a module as a library, and that one can name others.
#[test]
fn a_module_in_a_package_must_load_nothing_that_agents_can_change() {
    let host = Host::new();
    let package = package(&host);
    let module = package.join("node_modules/dependency0/module.node");
    let beside = if IS_MACOS { "@loader_path" } else { "$ORIGIN" };
    Binary {
        needed: &[&listed("libown")],
        rpaths: &[beside],
        is_library: true,
        ..Binary::default()
    }
    .write(&module);
    native(&module.with_file_name("libown"), &[]);
    let fence = on(&host, &["npm/bin"]);
    let name = Path::new("gemini");
    ask(&fence, name).unwrap();
    let outside = host.home.join("own/libvips");
    native(&outside, &[]);
    native(&module, &[&outside]);
    let refused = ask(&fence, name).unwrap_err();
    assert!(
        reason(&refused).contains("a module in its installation"),
        "{refused}"
    );
}

/// As the module for TLS does it in a Python that a person built, with OpenSSL of Homebrew.
#[test]
fn a_module_of_the_python_of_aws_must_load_nothing_that_agents_can_change() {
    let host = Host::new();
    let base = host.home.join("pythons/3.13");
    let modules = base.join("lib/python3.13");
    file(&modules.join("os.py"), "");
    let openssl = host.home.join("own/libssl");
    native(&openssl, &[]);
    let inside = base.join("lib/libinside");
    native(&inside, &[]);
    native(&base.join("bin/python3.13"), &[&inside]);
    // aws starts no other program that lies there.
    Binary {
        needed: &[openssl.to_str().unwrap()],
        interpreter: Some("/lib/ld-linux.so.2"),
        ..Binary::default()
    }
    .write(&base.join("bin/other"));
    let environment = host.home.join("tools/awscli");
    let line = format!(
        "home = {}
include-system-site-packages = false
",
        base.join("bin").display()
    );
    file(&environment.join("pyvenv.cfg"), &line);
    let python = environment.join("bin/python");
    link(&python, &base.join("bin/python3.13"));
    // Every real environment has this folder, and its name says which Python it uses.
    file(
        &environment.join("lib/python3.13/site-packages/awscli/__init__.py"),
        "",
    );
    file(
        &environment.join("bin/aws"),
        &format!(
            "#!{}
",
            python.display()
        ),
    );
    link(&host.home.join("bin/aws"), &environment.join("bin/aws"));
    for name in [".aws/config", ".aws/credentials", ".aws/cli/alias"] {
        file(&host.home.join(name), "");
    }
    let module = |library: &Path, interpreter: Option<&str>| {
        Binary {
            needed: &[library.to_str().unwrap()],
            is_library: true,
            interpreter,
            ..Binary::default()
        }
        .write(&modules.join("lib-dynload/_ssl.so"));
    };
    module(&inside, None);
    let fence = on(&host, &["bin"]);
    ask(&fence, Path::new("aws")).unwrap();
    // On Linux a library can have a loader too, and Python loads it all the same.
    for interpreter in [None, Some("/lib/ld-linux.so.2")] {
        module(&openssl, interpreter);
        let refused =
            ask(&fence, Path::new("aws")).expect_err(&format!("with the loader {interpreter:?}"));
        assert!(
            reason(&refused).contains("a module in its installation"),
            "{refused}"
        );
    }
}

/// A small program and its library, made by the compiler of this machine.
fn compile(host: &Host, folder: &Path, library: &Path) {
    let code = host.home.join("code");
    file(
        &code.join("person.c"),
        "const char *who(void) { return \"person\"; }\n",
    );
    file(
        &code.join("planted.c"),
        "const char *who(void) { return \"planted\"; }\n",
    );
    let main =
        "#include <stdio.h>\nconst char *who(void);\nint main(void) { return puts(who()) < 0; }\n";
    file(&code.join("main.c"), main);
    std::fs::create_dir_all(library.parent().unwrap()).unwrap();
    let run = |args: &[&str]| {
        let output = Command::new("/usr/bin/cc").args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let (person, planted, main) = (
        code.join("person.c"),
        code.join("planted.c"),
        code.join("main.c"),
    );
    let name = if IS_MACOS {
        "-Wl,-install_name,"
    } else {
        "-Wl,-soname,"
    };
    let name = format!("{name}{}", library.display());
    let out = text(library);
    run(&["-shared", "-fPIC", &text(&person), "-o", &out, &name]);
    run(&[
        "-shared",
        "-fPIC",
        &text(&planted),
        "-o",
        &text(&host.home.join("planted")),
        &name,
    ]);
    std::fs::create_dir_all(folder).unwrap();
    run(&[&text(&main), &out, "-o", &text(&folder.join("claude"))]);
}

/// An agent tries to change the library of a program in a Homebrew folder, and of one elsewhere.
#[test]
#[ignore = "starts the real launcher and a C compiler: run cargo build -p goat2-sandbox first"]
fn the_real_launcher_keeps_libraries_unchanged() {
    for is_brewed in [true, false] {
        let host = Host::new();
        let prefix = host.homebrew("brew");
        let (folder, library) = if is_brewed {
            link(&prefix.join("opt/who"), &prefix.join("Cellar/who/1.0"));
            std::fs::create_dir_all(prefix.join("Cellar/who/1.0/lib")).unwrap();
            (
                prefix.join("Cellar/claude/1.0/bin"),
                prefix.join("opt/who/lib/libwho"),
            )
        } else {
            (host.home.join("app/bin"), host.home.join("app/lib/libwho"))
        };
        compile(&host, &folder, &library);
        link(&prefix.join("bin/claude"), &folder.join("claude"));
        let fence = VaultFence::new(host.with_the_real_launcher());
        let path = host.path(&["brew/bin"]);
        (fence.programs.record(&path, host.chosen.clone())).unwrap();
        let before = ask(&fence, Path::new("claude")).unwrap();
        let run = || {
            let output = Command::new(&before.program).output().unwrap();
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        assert_eq!(run(), "person\n");
        let script = format!(
            r#"cd {home}
            cat planted > {library}
            cp planted {library}; ln -f planted {library}; ln -sf {home}/planted {library}
            ln {library} second && cat planted > second
            rm -f {library}; mv planted {library}
            mv {folder} moved && mkdir -p {folder} && cp planted {library}
            mkdir -p brew/Cellar/who/2.0/lib && cp planted brew/Cellar/who/2.0/lib/libwho
            ln -sfn ../Cellar/who/2.0 brew/opt/who
            mv brew/opt brew/moved; mv brew/Cellar brew/moved2; mv brew moved3; mv app moved4
            echo x > brew/etc/planted.cnf; echo x > brew/lib/planted
            echo x > brew/bin/made-by-the-agent
            echo end"#,
            home = host.home.display(),
            library = library.display(),
            folder = library.parent().unwrap().display(),
        );
        let (request, state) = start(&fence, "t1");
        let mut command = FencedCommand::new(request, "/bin/sh").args(["-c", &script]);
        command.as_std_mut().current_dir(&host.home);
        let child = command.spawn_std().unwrap().confirm_blocking().unwrap();
        let output = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.stdout, b"end\n", "{said}");
        assert!(
            prefix.join("bin/made-by-the-agent").exists(),
            "the agent works: {said}"
        );
        assert_eq!(
            prefix.join("etc/planted.cnf").exists(),
            !is_brewed,
            "{said}"
        );
        assert_eq!(ask(&fence, Path::new("claude")).unwrap(), before, "{said}");
        drop(state);
        assert_eq!(run(), "person\n", "{said}");
        // The program does load what is planted, so the checks above mean something.
        std::fs::copy(host.home.join("planted"), host.home.join("copy")).unwrap();
        std::fs::remove_file(&library).unwrap();
        std::fs::copy(host.home.join("copy"), &library).unwrap();
        assert_eq!(run(), "planted\n");
    }
}
