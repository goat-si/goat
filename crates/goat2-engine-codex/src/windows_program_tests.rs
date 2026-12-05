use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::{ProgramKind, WindowsFs, WindowsLookupError, classify, resolve_bare_windows};

const NPM: &str = r"C:\Users\tester\AppData\Roaming\npm";
const PATHEXT: &str = ".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH;.MSC";
const NESTED: &str = r"node_modules\@openai\codex\node_modules\@openai\codex-win32-x64\vendor\x86_64-pc-windows-msvc\bin\codex.exe";
const PACKAGE_JSON: &str = r"node_modules\@openai\codex\package.json";

fn at(dir: &str, rel: &str) -> String {
    format!(r"{dir}\{rel}")
}

/// What npm i -g @openai/codex leaves in the npm folder: three shims (no codex.exe), the
/// package and its native binary at native_rel.
fn npm_install(dir: &str, native_rel: &str) -> Vec<String> {
    vec![
        at(dir, "codex"),
        at(dir, "codex.cmd"),
        at(dir, "codex.ps1"),
        at(dir, PACKAGE_JSON),
        at(dir, native_rel),
    ]
}

/// A fake Windows file tree: the files that exist, and links (junctions) by canonical target.
struct Tree {
    files: BTreeSet<String>,
    links: BTreeMap<String, String>,
    /// Paths whose final path cannot be read (canonicalize fails).
    unresolvable: BTreeSet<String>,
}

impl Tree {
    fn new(files: &[String]) -> Self {
        Self {
            files: files.iter().cloned().collect(),
            links: BTreeMap::new(),
            unresolvable: BTreeSet::new(),
        }
    }

    /// A link or junction: `from` (a file or a folder, and everything below it) is `to`.
    fn link(mut self, from: &str, to: &str) -> Self {
        self.links.insert(from.into(), to.into());
        self
    }

    fn unresolvable(mut self, path: &str) -> Self {
        self.unresolvable.insert(path.into());
        self
    }

    /// The final path: the longest link prefix replaced; None for a missing or unresolvable path.
    fn canonical(&self, path: &str) -> Option<PathBuf> {
        let below = |dir: &str| format!(r"{dir}\");
        let exists =
            self.files.contains(path) || self.files.iter().any(|f| f.starts_with(&below(path)));
        if !exists || self.unresolvable.contains(path) {
            return None;
        }
        let link = self
            .links
            .iter()
            .filter(|(from, _)| path == from.as_str() || path.starts_with(&below(from)))
            .max_by_key(|(from, _)| from.len());
        Some(PathBuf::from(match link {
            Some((from, to)) => format!("{to}{}", &path[from.len()..]),
            None => path.to_string(),
        }))
    }

    fn lookup(
        &self,
        name: &str,
        path: &str,
        pathext: Option<&str>,
        arch: &str,
    ) -> Result<PathBuf, WindowsLookupError> {
        let is_file = |p: &Path| self.files.contains(p.to_str().unwrap());
        let canonicalize = |p: &Path| self.canonical(p.to_str().unwrap());
        resolve_bare_windows(
            name,
            Some(OsStr::new(path)),
            pathext.map(OsStr::new),
            arch,
            &WindowsFs {
                is_file: &is_file,
                canonicalize: &canonicalize,
            },
        )
    }
}

fn found(path: &str) -> Result<PathBuf, WindowsLookupError> {
    Ok(PathBuf::from(path))
}

fn not_found(name: &str) -> Result<PathBuf, WindowsLookupError> {
    Err(WindowsLookupError::NotFound { name: name.into() })
}

fn script(path: &str) -> Result<PathBuf, WindowsLookupError> {
    Err(WindowsLookupError::Script {
        path: PathBuf::from(path),
    })
}

#[test]
fn npm_shim_starts_the_native_codex_of_the_0174_layout() {
    let tree = Tree::new(&npm_install(NPM, NESTED));
    let path = format!(r"C:\Windows\system32;{NPM}");
    assert_eq!(
        tree.lookup("codex", &path, Some(PATHEXT), "x86_64"),
        found(&at(NPM, NESTED)),
        "the native binary inside the package, never the sh shim or codex.cmd"
    );
}

#[test]
fn npm_shim_starts_the_native_codex_of_older_and_hoisted_layouts() {
    let older = r"node_modules\@openai\codex\vendor\x86_64-pc-windows-msvc\codex\codex.exe";
    let tree = Tree::new(&npm_install(NPM, older));
    assert_eq!(
        tree.lookup("codex", NPM, Some(PATHEXT), "x86_64"),
        found(&at(NPM, older))
    );
    let hoisted =
        r"node_modules\@openai\codex-win32-arm64\vendor\aarch64-pc-windows-msvc\bin\codex.exe";
    let tree = Tree::new(&npm_install(NPM, hoisted));
    assert_eq!(
        tree.lookup("codex", NPM, Some(PATHEXT), "aarch64"),
        found(&at(NPM, hoisted))
    );
}

#[test]
fn bare_name_uses_pathext_in_path_order() {
    let mut files = npm_install(NPM, NESTED);
    files.push(r"C:\tools\codex.exe".into());
    let path = format!(r"C:\tools;{NPM}");
    assert_eq!(
        Tree::new(&files).lookup("codex", &path, Some(PATHEXT), "x86_64"),
        found(r"C:\tools\codex.exe"),
        "an earlier PATH entry's codex.exe wins over a later npm install"
    );
    let tree = Tree::new(&[r"C:\my tools\codex.exe".to_string()]);
    assert_eq!(
        tree.lookup("codex", r#" ;"C:\my tools" "#, None, "x86_64"),
        found(r"C:\my tools\codex.exe"),
        "unset PATHEXT is .COM;.EXE;.BAT;.CMD; entries are trimmed and unquoted"
    );
    assert_eq!(
        tree.lookup("codex", r"C:\my tools", Some(".exe;.cmd"), "x86_64"),
        found(r"C:\my tools\codex.exe"),
        "lower-case PATHEXT entries count"
    );
    assert_eq!(
        tree.lookup("codex.exe", r"C:\my tools", Some(PATHEXT), "x86_64"),
        found(r"C:\my tools\codex.exe"),
        "a name with a native extension is looked up as named"
    );
}

#[test]
fn relative_and_empty_path_entries_are_never_searched() {
    // The host's and the child's working folders differ, so a relative entry could check one
    // file and start another: only absolute entries count (std's own cwd and exe-folder
    // search never runs either, since a miss fails here).
    let files = [
        r".\codex.exe",
        r"bin\codex.exe",
        r"C:relative\codex.exe",
        r"\rooted\codex.exe",
        r"codex.exe",
    ]
    .map(String::from);
    assert_eq!(
        Tree::new(&files).lookup(
            "codex",
            r".;;bin;C:relative;\rooted",
            Some(PATHEXT),
            "x86_64"
        ),
        not_found("codex")
    );
}

#[test]
fn scripts_are_refused_unless_they_are_the_codex_npm_shim() {
    let other_installer = [r"C:\scoop\shims\codex.cmd", r"C:\later\codex.exe"].map(String::from);
    assert_eq!(
        Tree::new(&other_installer).lookup(
            "codex",
            r"C:\scoop\shims;C:\later",
            Some(PATHEXT),
            "x86_64"
        ),
        script(r"C:\scoop\shims\codex.cmd"),
        "the first hit decides, as on Windows; GOAT never starts a shell"
    );
    let bat = [r"C:\b\codex.bat".to_string()];
    assert_eq!(
        Tree::new(&bat).lookup("codex", r"C:\b", Some(PATHEXT), "x86_64"),
        script(r"C:\b\codex.bat")
    );
    let ps1 = [r"C:\p\codex.ps1".to_string()];
    assert_eq!(
        Tree::new(&ps1).lookup("codex", r"C:\p", Some(".PS1;.EXE"), "x86_64"),
        script(r"C:\p\codex.ps1")
    );
    // Only the program named exactly codex maps to the package.
    let mut files = npm_install(NPM, NESTED);
    files.push(at(NPM, "tool.cmd"));
    let tree = Tree::new(&files);
    assert_eq!(
        tree.lookup("tool", NPM, Some(PATHEXT), "x86_64"),
        script(&at(NPM, "tool.cmd"))
    );
    assert_eq!(
        tree.lookup("codex.cmd", NPM, Some(PATHEXT), "x86_64"),
        script(&at(NPM, "codex.cmd"))
    );
}

#[test]
fn the_shim_maps_only_with_its_package_and_its_binary() {
    let no_package = [at(NPM, "codex.cmd"), at(NPM, NESTED)];
    assert_eq!(
        Tree::new(&no_package).lookup("codex", NPM, Some(PATHEXT), "x86_64"),
        script(&at(NPM, "codex.cmd")),
        "no node_modules\\@openai\\codex\\package.json: an ordinary script"
    );
    let no_binary = [at(NPM, "codex.cmd"), at(NPM, PACKAGE_JSON)];
    assert_eq!(
        Tree::new(&no_binary).lookup("codex", NPM, Some(PATHEXT), "x86_64"),
        Err(WindowsLookupError::ShimWithoutNative {
            shim: PathBuf::from(at(NPM, "codex.cmd"))
        })
    );
}

#[test]
fn a_native_binary_outside_the_npm_prefix_is_refused() {
    let mut files = npm_install(NPM, NESTED);
    files.push(r"D:\elsewhere\codex.exe".into());
    let escaped = Tree::new(&files).link(&at(NPM, NESTED), r"D:\elsewhere\codex.exe");
    assert_eq!(
        escaped.lookup("codex", NPM, Some(PATHEXT), "x86_64"),
        Err(WindowsLookupError::ShimWithoutNative {
            shim: PathBuf::from(at(NPM, "codex.cmd"))
        }),
        "a junction out of node_modules\\@openai is not the package's binary"
    );
    let canonical = at(&NPM.to_uppercase(), NESTED);
    let respelled = Tree::new(&npm_install(NPM, NESTED)).link(&at(NPM, NESTED), &canonical);
    assert_eq!(
        respelled.lookup("codex", NPM, Some(PATHEXT), "x86_64"),
        found(&canonical),
        "the canonical path is started; a case difference stays inside"
    );
}

#[test]
fn malformed_pathext_entries_are_ignored() {
    let files = [
        r"C:\npm\codex.\..\evil.exe",
        r"C:\npm\codex.\..\EVIL.EXE",
        r"C:\npm\codex.\..\evil",
        r"C:\npm\codex.TOOLONGEXT",
    ]
    .map(String::from);
    assert_eq!(
        Tree::new(&files).lookup(
            "codex",
            r"C:\npm",
            Some(r"\..\evil.exe;.\..\evil;.TOOLONGEXT;.E-X;exe"),
            "x86_64"
        ),
        not_found("codex"),
        "nothing valid left: the default list, which finds nothing here"
    );
    let files = [r"C:\npm\codex.exe".to_string()];
    assert_eq!(
        Tree::new(&files).lookup("codex", r"C:\npm", Some(r"\..\x;.Exe"), "x86_64"),
        found(r"C:\npm\codex.exe")
    );
}

#[test]
fn programs_are_classified_as_windows_reads_them() {
    for (program, kind) in [
        ("codex", ProgramKind::Bare),
        ("codex.exe", ProgramKind::Bare),
        (r"C:\tools\codex.exe", ProgramKind::Absolute),
        ("C:/tools/codex.exe", ProgramKind::Absolute),
        (r"\\server\share\codex.exe", ProgramKind::Absolute),
        (r"bin\codex.exe", ProgramKind::Relative),
        ("bin/codex.exe", ProgramKind::Relative),
        ("C:codex", ProgramKind::NotFullPath),
        ("C:tools\\codex.exe", ProgramKind::NotFullPath),
        (r"\tools\codex.exe", ProgramKind::Relative),
        ("/nonexistent/codex", ProgramKind::Relative),
    ] {
        assert_eq!(classify(program), kind, "{program}");
    }
}

#[test]
fn every_refusal_names_the_binary_path_way_out() {
    for error in [
        WindowsLookupError::NotFound {
            name: "codex".into(),
        },
        WindowsLookupError::Script {
            path: PathBuf::from(r"C:\b\codex.bat"),
        },
        WindowsLookupError::ShimWithoutNative {
            shim: PathBuf::from(at(NPM, "codex.cmd")),
        },
        WindowsLookupError::NotFullPath {
            program: "C:codex".into(),
        },
    ] {
        assert!(
            error.to_string().contains("binary path"),
            "{error:?}: {error}"
        );
    }
}

/// Real Windows: a fresh scratch folder under the temp dir, removed again by the test.
#[cfg(windows)]
fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("goat2-codex-npm-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[cfg(windows)]
fn options_with_path(path: &Path) -> crate::engine::CodexEngineOptions {
    let mut options = crate::engine::CodexEngineOptions::default();
    options
        .env_set
        .push(("PATH".into(), path.as_os_str().to_owned()));
    options
}

#[cfg(windows)]
fn same_file(a: &Path, b: &Path) -> bool {
    std::fs::canonicalize(a).unwrap() == std::fs::canonicalize(b).unwrap()
}

/// Real Windows: an npm i -g @openai/codex tree on disk; the spawn and the probe both pick the
/// package's native codex.exe for a bare codex.
#[cfg(windows)]
#[test]
fn npm_install_on_disk_resolves_for_spawn_and_probe() {
    let root = scratch("install");
    let npm = root.join("npm");
    let (platform_package, triple) = match std::env::consts::ARCH {
        "aarch64" => ("codex-win32-arm64", "aarch64-pc-windows-msvc"),
        _ => ("codex-win32-x64", "x86_64-pc-windows-msvc"),
    };
    let package = npm.join("node_modules").join("@openai").join("codex");
    let native = package
        .join("node_modules")
        .join("@openai")
        .join(platform_package)
        .join("vendor")
        .join(triple)
        .join("bin")
        .join("codex.exe");
    std::fs::create_dir_all(native.parent().unwrap()).unwrap();
    std::fs::write(&native, b"").unwrap();
    std::fs::write(package.join("package.json"), b"{}").unwrap();
    for shim in ["codex", "codex.cmd", "codex.ps1"] {
        std::fs::write(npm.join(shim), b"").unwrap();
    }
    let resolved =
        crate::process::resolve_program(Path::new("codex"), Some(npm.as_os_str()), None).unwrap();
    let probed = crate::probe::resolve_binary(Path::new("codex"), &options_with_path(&npm));
    let ok = same_file(&resolved, &native)
        && probed.as_deref().map(PathBuf::from).as_deref() == Some(resolved.as_path());
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        ok,
        "spawn {resolved:?}, probe {probed:?}, native {native:?}"
    );
}

/// Real Windows: a codex.exe in the host's or the child's working folder is never started, and
/// a miss is an error (no bare name reaches std's own search).
#[cfg(windows)]
#[test]
fn a_codex_exe_in_a_working_folder_is_never_started() {
    let root = scratch("cwd");
    let child = root.join("child");
    std::fs::create_dir_all(child.join("bin")).unwrap();
    std::fs::write(child.join("codex.exe"), b"").unwrap();
    std::fs::write(child.join("bin").join("codex.exe"), b"").unwrap();
    let error = crate::process::resolve_program(
        Path::new("codex"),
        Some(OsStr::new(".;;bin")),
        Some(&child),
    )
    .err();
    let probed =
        crate::probe::resolve_binary(Path::new("codex"), &options_with_path(Path::new(".;bin")));
    let _ = std::fs::remove_dir_all(&root);
    let error = error.expect("a miss is an error");
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    assert!(error.to_string().contains("binary path"), "{error}");
    assert_eq!(probed, None);
}

/// Real Windows: a script-only install and a drive-relative setting are refused by the spawn,
/// and the probe reports no binary for them.
#[cfg(windows)]
#[test]
fn scripts_and_drive_relative_settings_are_refused() {
    let root = scratch("script");
    std::fs::write(root.join("codex.cmd"), b"@echo off").unwrap();
    let script =
        crate::process::resolve_program(Path::new("codex"), Some(root.as_os_str()), None).err();
    let drive_relative =
        crate::process::resolve_program(Path::new("C:codex"), Some(root.as_os_str()), None).err();
    let probed_script = crate::probe::resolve_binary(Path::new("codex"), &options_with_path(&root));
    let probed_drive =
        crate::probe::resolve_binary(Path::new("C:codex"), &options_with_path(&root));
    let _ = std::fs::remove_dir_all(&root);
    for error in [script, drive_relative] {
        let error = error.expect("refused");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{error}");
        assert!(error.to_string().contains("binary path"), "{error}");
    }
    assert_eq!((probed_script, probed_drive), (None, None));
}

#[test]
fn a_junction_moving_node_modules_or_the_scope_out_of_the_npm_folder_is_refused() {
    let shim_without_native = Err(WindowsLookupError::ShimWithoutNative {
        shim: PathBuf::from(at(NPM, "codex.cmd")),
    });
    for junction in ["node_modules", r"node_modules\@openai"] {
        let tree = Tree::new(&npm_install(NPM, NESTED))
            .link(&at(NPM, junction), &format!(r"D:\outside\{junction}"));
        assert_eq!(
            tree.lookup("codex", NPM, Some(PATHEXT), "x86_64"),
            shim_without_native,
            "a junction at {junction} moves the package out of the npm folder"
        );
    }
    let tree = Tree::new(&npm_install(NPM, NESTED)).unresolvable(NPM);
    assert_eq!(
        tree.lookup("codex", NPM, Some(PATHEXT), "x86_64"),
        shim_without_native,
        "an npm folder whose final path cannot be read fails closed"
    );
    let tree = Tree::new(&npm_install(NPM, NESTED)).link(NPM, r"E:\redirected\npm");
    assert_eq!(
        tree.lookup("codex", NPM, Some(PATHEXT), "x86_64"),
        found(&at(r"E:\redirected\npm", NESTED)),
        "an npm folder that is itself redirected keeps its package inside its final path"
    );
}

#[test]
fn the_final_verbatim_path_is_what_is_returned() {
    for final_npm in [
        format!(r"\\?\{NPM}"),
        r"\\?\UNC\server\share\npm".to_string(),
    ] {
        let tree = Tree::new(&npm_install(NPM, NESTED)).link(NPM, &final_npm);
        assert_eq!(
            tree.lookup("codex", NPM, Some(PATHEXT), "x86_64"),
            found(&at(&final_npm, NESTED)),
            "the checked final path, prefix and all"
        );
    }
}

/// Real Windows: a directory junction (mklink /J), else a directory symlink.
#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|out| out.status.success());
    if !made {
        std::os::windows::fs::symlink_dir(target, link).expect("a junction or a directory symlink");
    }
}

/// An @openai/codex package with its native binary (the given bytes) under `scope`.
#[cfg(windows)]
fn codex_package(scope: &Path, native_bytes: &[u8]) -> PathBuf {
    let (platform_package, triple) = match std::env::consts::ARCH {
        "aarch64" => ("codex-win32-arm64", "aarch64-pc-windows-msvc"),
        _ => ("codex-win32-x64", "x86_64-pc-windows-msvc"),
    };
    let package = scope.join("codex");
    let native = package
        .join("node_modules")
        .join("@openai")
        .join(platform_package)
        .join("vendor")
        .join(triple)
        .join("bin")
        .join("codex.exe");
    std::fs::create_dir_all(native.parent().unwrap()).unwrap();
    std::fs::write(&native, native_bytes).unwrap();
    std::fs::write(package.join("package.json"), b"{}").unwrap();
    native
}

#[cfg(windows)]
fn npm_shims_on_disk(npm: &Path) {
    std::fs::create_dir_all(npm).unwrap();
    for shim in ["codex", "codex.cmd", "codex.ps1"] {
        std::fs::write(npm.join(shim), b"").unwrap();
    }
}

/// Real Windows: a junction at node_modules or at node_modules\@openai pointing out of the npm
/// folder is refused by the spawn, and the probe reports no binary.
#[cfg(windows)]
#[test]
fn junctions_out_of_the_npm_folder_are_refused_on_disk() {
    for redirect in ["node_modules", "scope"] {
        let root = scratch(&format!("junction-{redirect}"));
        let npm = root.join("npm");
        npm_shims_on_disk(&npm);
        let outside = root.join("outside");
        if redirect == "node_modules" {
            codex_package(&outside.join("@openai"), b"");
            junction(&npm.join("node_modules"), &outside);
        } else {
            codex_package(&outside, b"");
            std::fs::create_dir_all(npm.join("node_modules")).unwrap();
            junction(&npm.join("node_modules").join("@openai"), &outside);
        }
        let spawn =
            crate::process::resolve_program(Path::new("codex"), Some(npm.as_os_str()), None);
        let probed = crate::probe::resolve_binary(Path::new("codex"), &options_with_path(&npm));
        let _ = std::fs::remove_dir_all(&root);
        let error = spawn.expect_err(redirect);
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::InvalidInput,
            "{redirect}: {error}"
        );
        assert!(error.to_string().contains("binary path"), "{error}");
        assert_eq!(probed, None, "{redirect}");
    }
}

/// Real Windows: a codex package in a folder only a verbatim path can name (`npm.`, beside an
/// ordinary `npm` whose binary is not a program): the verbatim final path is resolved and started.
/// Win32 normalisation drops a segment's single trailing period, so the same path without `\\?\`
/// names the ordinary folder's binary.
#[cfg(windows)]
#[tokio::test]
async fn a_verbatim_only_folder_is_resolved_and_started_as_checked() {
    let root = std::fs::canonicalize(scratch("verbatim")).unwrap();
    let ordinary = root.join("npm");
    npm_shims_on_disk(&ordinary);
    codex_package(
        &ordinary.join("node_modules").join("@openai"),
        b"not a program",
    );
    let verbatim_only = PathBuf::from(format!(r"{}\npm.", root.display()));
    npm_shims_on_disk(&verbatim_only);
    let real = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let native = codex_package(&verbatim_only.join("node_modules").join("@openai"), &real);
    let resolved =
        crate::process::resolve_program(Path::new("codex"), Some(verbatim_only.as_os_str()), None);
    let mut launch = crate::process::Launch::new("codex")
        .arg("--exact")
        .arg("no_such_test_in_the_copy");
    launch
        .env_set
        .push(("PATH".into(), verbatim_only.as_os_str().to_owned()));
    let status = match crate::process::ChildProcess::spawn(&launch) {
        Ok(mut child) => Ok(child.wait().await),
        Err(error) => Err(error.to_string()),
    };
    let expected = std::fs::canonicalize(&native).unwrap();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(resolved.unwrap(), expected, "the checked final path");
    assert!(
        expected.to_string_lossy().starts_with(r"\\?\"),
        "{expected:?}"
    );
    assert!(
        matches!(status, Ok(Some(ref s)) if s.success()),
        "the copy inside npm. ran: {status:?}"
    );
}
