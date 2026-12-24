//! What programs and libraries name, and where the loaders of macOS and Linux look for it.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use super::super::binary::{self, Format};
use super::super::tests::binaries::{Binary, LOAD, LOAD_WEAK, RPATH, macho, universal};
use super::super::tests::link;
use super::*;

const ARM: u32 = 0x0100_000c;
const INTEL: u32 = 0x0100_0007;

fn needed(bytes: Vec<u8>) -> Vec<String> {
    let images = binary::read(&mut Cursor::new(bytes)).unwrap();
    let names = images.iter().flat_map(|image| &image.needed);
    names.map(|name| name.display().to_string()).collect()
}

#[test]
fn all_commands_that_load_a_library_are_read() {
    let kinds = [LOAD, LOAD_WEAK, 0x8000_001f, 0x8000_0023, 0x20, 0xe];
    let commands: Vec<(u32, String)> = (kinds.iter().enumerate())
        .map(|(i, kind)| (*kind, format!("/lib{i}")))
        // The name of a library itself, and where to look.
        .chain([(0xd, "/own".to_owned()), (RPATH, "/folder".to_owned())])
        .collect();
    let bytes = macho(&commands);
    let expected: Vec<String> = (0..kinds.len()).map(|i| format!("/lib{i}")).collect();
    assert_eq!(needed(bytes.clone()), expected);
    let images = binary::read(&mut Cursor::new(bytes)).unwrap();
    assert_eq!(images[0].rpaths, [PathBuf::from("/folder")]);
    assert!(images[0].is_program && images[0].first.is_empty());
    let with_variables = macho(&[(0x27, "DYLD_LIBRARY_PATH=/x:@loader_path/y".to_owned())]);
    let images = binary::read(&mut Cursor::new(with_variables)).unwrap();
    assert_eq!(
        images[0].first,
        [PathBuf::from("/x"), "@loader_path/y".into()]
    );
}

#[test]
fn every_part_of_a_universal_file_counts() {
    let one = |name: &str| macho(&[(LOAD, name.to_owned())]);
    let mut intel = one("/intel");
    intel[4..8].copy_from_slice(&INTEL.to_le_bytes());
    // An old one that no macOS starts any more.
    let mut old = one("/old");
    old[4..8].copy_from_slice(&7u32.to_le_bytes());
    let bytes = universal(&[(INTEL, intel), (ARM, one("/arm")), (7, old.clone())]);
    assert_eq!(needed(bytes), ["/intel", "/arm"]);
    assert!(needed(old).is_empty());
}

#[test]
fn the_dynamic_section_is_read() {
    let binary = Binary {
        needed: &["liba.so.1", "/x/libb.so"],
        rpaths: &["/one", "$ORIGIN/two"],
        runpaths: &["/three"],
        interpreter: Some("/lib/ld.so"),
        ..Binary::default()
    };
    let images = binary::read(&mut Cursor::new(binary.elf())).unwrap();
    let [image] = images.as_slice() else {
        panic!("{images:?}")
    };
    let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
    assert_eq!(image.needed, paths(&["liba.so.1", "/x/libb.so"]));
    assert_eq!(image.rpaths, paths(&["/one", "$ORIGIN/two"]));
    assert_eq!(image.runpaths, Some(paths(&["/three"])));
    assert_eq!(image.interpreter, Some("/lib/ld.so".into()));
    let names_nothing = binary::read(&mut Cursor::new(Binary::default().elf())).unwrap();
    assert!(names_nothing[0].needed.is_empty() && names_nothing[0].interpreter.is_none());
}

/// Whatever is in it, a file gives an answer or an error, and in good time.
#[test]
fn a_broken_file_is_an_error_and_never_a_panic() {
    let binary = Binary {
        needed: &["liba.so.1", "/x/libb.so"],
        rpaths: &["/one"],
        interpreter: Some("/lib/ld.so"),
        ..Binary::default()
    };
    let parts = universal(&[(ARM, binary.macho())]);
    for whole in [binary.macho(), binary.elf(), parts] {
        for end in 4..whole.len() {
            // Zero bytes after the last name belong to nothing.
            let is_padding = whole[end..].iter().all(|byte| *byte == 0);
            let result = binary::read(&mut Cursor::new(&whole[..end]));
            assert!(
                result.is_err() || is_padding || whole.starts_with(&[0xca]),
                "{end}"
            );
        }
        for at in 0..whole.len() {
            for value in [0, 1, 0x7f, 0x80, 0xff] {
                let mut changed = whole.clone();
                changed[at] = value;
                let _ = binary::read(&mut Cursor::new(&changed));
                let end = (at + 8).min(changed.len());
                changed[at..end].fill(value);
                let _ = binary::read(&mut Cursor::new(&changed));
            }
        }
    }
    // A command without a size would never lead to the next one.
    for size in [0u32, 7] {
        let mut stuck = macho(&[(0x99, "/a".to_owned())]);
        stuck[36..40].copy_from_slice(&size.to_le_bytes());
        assert!(binary::read(&mut Cursor::new(stuck)).is_err());
    }
    // As a compiled Java class starts.
    let class = [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 52, 0, 0, 0, 0];
    assert!(binary::read(&mut Cursor::new(class)).is_err());
    for other in ["", "#!/bin/sh\n", "text"] {
        assert!(binary::read(&mut Cursor::new(other)).unwrap().is_empty());
    }
}

/// A folder for the files of one test.
struct Scratch {
    _dir: tempfile::TempDir,
    root: PathBuf,
    system: System,
}

impl Scratch {
    fn new(format: Format) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let system = System {
            format,
            own: vec![root.join("system")],
            folders: vec![root.join("system"), root.join("more")],
            has_cached: |path| path.ends_with("cached"),
        };
        Self {
            _dir: dir,
            root,
            system,
        }
    }

    fn at(&self, name: &str) -> String {
        self.root.join(name).to_str().unwrap().to_owned()
    }

    fn write(&self, name: &str, binary: &Binary<'_>) {
        let path = self.root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = match self.system.format {
            Format::MachO => binary.macho(),
            Format::Elf => binary.elf(),
        };
        std::fs::write(path, bytes).unwrap();
    }

    /// The places on the way, in short: `+` is loaded, `-` missing, `/` a folder and `~` one of the system.
    fn places(&self, program: &str) -> Result<Vec<String>, &'static str> {
        self.places_of(program, program)
    }

    fn places_of(&self, program: &str, start: &str) -> Result<Vec<String>, &'static str> {
        let mut out = Vec::new();
        let binaries = Binaries::default();
        let (program, start) = (self.root.join(program), self.root.join(start));
        follow(
            &self.system,
            &binaries,
            &Disk::default(),
            &program,
            &start,
            &mut |place| {
                let (sign, path) = match place {
                    Place::Library(path) => ('+', path),
                    Place::Missing(path) => ('-', path),
                    Place::Folder(path) => ('/', path),
                    Place::SystemFolder(path) => ('~', path),
                    Place::Loader(path) => ('!', path),
                };
                let short = path.strip_prefix(&self.root).unwrap_or(path);
                out.push(format!("{sign}{}", short.display()));
                Ok(())
            },
        )?;
        Ok(out)
    }
}

#[test]
fn dyld_looks_beside_the_real_files_and_in_all_folders_on_the_way() {
    let all = Scratch::new(Format::MachO);
    let (absolute, cached) = (all.at("other/liba"), all.at("system/cached"));
    all.write(
        "app/bin/tool",
        &Binary {
            needed: &[
                "@executable_path/../lib/libx",
                "@rpath/liby",
                &absolute,
                &cached,
            ],
            rpaths: &["@loader_path/../first", "@loader_path/../lib"],
            ..Binary::default()
        },
    );
    // It finds the next one through the folders of the program, and one beside itself.
    let of_x = Binary {
        needed: &["@rpath/libz", "@loader_path/libw"],
        rpaths: &["@loader_path/none"],
        ..Binary::default()
    };
    all.write("app/lib/libx", &of_x);
    for name in [
        "app/lib/liby",
        "app/lib/libz",
        "app/lib/libw",
        "other/real/liba",
    ] {
        all.write(name, &Binary::default());
    }
    link(
        &all.root.join("other/liba"),
        &all.root.join("other/real/liba"),
    );
    // Started through a link that has a folder lib beside it too.
    link(
        &all.root.join("links/bin/tool"),
        &all.root.join("app/bin/tool"),
    );
    all.write("links/lib/libx", &Binary::default());
    let mut found = all.places("links/bin/tool").unwrap();
    found.sort();
    assert_eq!(
        found,
        [
            "+app/bin/../lib/libx",
            "+app/bin/../lib/liby",
            "+app/bin/../lib/libz",
            "+app/lib/libw",
            "+other/liba",
            "-app/bin/../first/liby",
            "-app/bin/../first/libz",
            "-app/lib/none/libz",
        ]
    );
}

#[test]
fn a_library_that_dyld_does_not_find_is_looked_for_everywhere() {
    let all = Scratch::new(Format::MachO);
    let framework = all.at("X.framework/Versions/A/X");
    all.write(
        "tool",
        &Binary {
            needed: &[&framework],
            weak: &["@rpath/libmissing"],
            rpaths: &["/nowhere"],
            ..Binary::default()
        },
    );
    assert_eq!(
        all.places("tool").unwrap(),
        [
            "-X.framework/Versions/A/X",
            "-/Library/Frameworks/X.framework/Versions/A/X",
            "-/nowhere/libmissing",
            "-/usr/local/lib/libmissing",
        ]
    );
}

#[test]
fn what_depends_on_the_folder_of_the_start_is_refused() {
    let elf = |name| Binary {
        needed: &["liba"],
        rpaths: name,
        ..Binary::default()
    };
    for (format, binary) in [
        (
            Format::MachO,
            Binary {
                needed: &["liba"],
                ..Binary::default()
            },
        ),
        (
            Format::MachO,
            Binary {
                needed: &["lib/liba"],
                ..Binary::default()
            },
        ),
        (
            Format::MachO,
            Binary {
                needed: &["@other/liba"],
                ..Binary::default()
            },
        ),
        (
            Format::MachO,
            Binary {
                needed: &["@rpath/liba"],
                rpaths: &["lib"],
                ..Binary::default()
            },
        ),
        (
            Format::Elf,
            Binary {
                needed: &["lib/liba"],
                ..Binary::default()
            },
        ),
        (Format::Elf, elf(&["lib"])),
        // An empty one stands for the working folder.
        (Format::Elf, elf(&["/lib", ""])),
        (Format::Elf, elf(&["/opt/$LIB"])),
    ] {
        let all = Scratch::new(format);
        all.write("tool", &binary);
        assert_eq!(all.places("tool"), Err(UNCLEAR), "{binary:?}");
    }
}

#[test]
fn the_loader_of_linux_looks_in_folders_in_its_order() {
    let all = Scratch::new(Format::Elf);
    let direct = all.at("direct/libd.so");
    all.write(
        "app/bin/tool",
        &Binary {
            needed: &["liba.so", "libs.so", &direct],
            rpaths: &["$ORIGIN/../first", "${ORIGIN}/../lib"],
            ..Binary::default()
        },
    );
    // Its own list takes the place of the one before it.
    let of_a = Binary {
        needed: &["libb.so"],
        runpaths: &["$ORIGIN/inner"],
        ..Binary::default()
    };
    all.write("app/lib/liba.so", &of_a);
    all.write("app/lib/inner/libb.so", &Binary::default());
    all.write("app/lib/glibc-hwcaps/x86-64-v3/liba.so", &Binary::default());
    all.write("direct/libd.so", &Binary::default());
    let of_system = Binary {
        needed: &["libfirst.so"],
        ..Binary::default()
    };
    all.write("system/libs.so", &of_system);
    let mut found = all.places("app/bin/tool").unwrap();
    found.sort();
    found.dedup();
    assert_eq!(
        found,
        [
            "+app/bin/../lib/glibc-hwcaps/x86-64-v3/liba.so",
            "+app/bin/../lib/liba.so",
            "+app/bin/../lib/inner/libb.so",
            "+direct/libd.so",
            "+system/libs.so",
            "/app/bin/../first",
            "/app/bin/../lib",
            "/app/bin/../lib/inner",
            "~more",
            "~system",
        ]
        .map(str::to_owned)
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
    );
}

#[test]
fn a_library_of_the_system_needs_no_look_when_the_program_lists_no_folder() {
    let all = Scratch::new(Format::Elf);
    let tool = Binary {
        needed: &["libs.so"],
        ..Binary::default()
    };
    all.write("tool", &tool);
    all.write(
        "system/libs.so",
        &Binary {
            needed: &["libt.so"],
            ..Binary::default()
        },
    );
    assert_eq!(all.places("tool").unwrap(), ["~system", "+system/libs.so"]);
}

#[test]
fn musl_passes_every_list_on() {
    for (loader, passes_on) in [
        ("system/ld-musl-x86_64.so.1", true),
        ("system/ld-linux.so.2", false),
    ] {
        let all = Scratch::new(Format::Elf);
        all.write(loader, &Binary::default());
        let loader = all.at(loader);
        all.write(
            "tool",
            &Binary {
                needed: &["liba.so"],
                runpaths: &["$ORIGIN/lib"],
                interpreter: Some(&loader),
                ..Binary::default()
            },
        );
        all.write(
            "lib/liba.so",
            &Binary {
                needed: &["libb.so"],
                ..Binary::default()
            },
        );
        all.write("lib/libb.so", &Binary::default());
        let found = all.places("tool").unwrap();
        assert_eq!(
            found[0],
            format!("!{}", loader.strip_prefix(&all.at("")).unwrap())
        );
        assert_eq!(
            found.contains(&"+lib/libb.so".to_owned()),
            passes_on,
            "{found:?}"
        );
    }
}

/// A module of Python or Node is loaded later, and finds libraries through the folders of the program too.
#[test]
fn a_module_uses_the_folders_of_its_program() {
    let all = Scratch::new(Format::MachO);
    let tool = Binary {
        rpaths: &["@executable_path/../lib"],
        ..Binary::default()
    };
    all.write("bin/tool", &tool);
    all.write("lib/liba", &Binary::default());
    all.write(
        "modules/m.so",
        &Binary {
            needed: &["@rpath/liba"],
            ..Binary::default()
        },
    );
    let found = all.places_of("bin/tool", "modules/m.so").unwrap();
    assert_eq!(found, ["+bin/../lib/liba"]);
}

#[test]
fn folders_that_dyld_looks_in_first_count_and_what_cannot_be_read_is_refused() {
    let all = Scratch::new(Format::MachO);
    let variables = macho(&[(0x27, "DYLD_LIBRARY_PATH=/x:@loader_path/y".to_owned())]);
    std::fs::write(all.root.join("tool"), &variables).unwrap();
    assert_eq!(all.places("tool").unwrap(), ["//x", "/y"]);
    std::fs::write(all.root.join("tool"), &variables[..40]).unwrap();
    assert_eq!(all.places("tool"), Err(UNREADABLE));
    let mut needed = Vec::new();
    for i in 0..=MAX_LIBRARIES {
        all.write(&format!("libs/{i}"), &Binary::default());
        needed.push(all.at(&format!("libs/{i}")));
    }
    let needed: Vec<&str> = needed.iter().map(String::as_str).collect();
    all.write(
        "tool",
        &Binary {
            needed: &needed,
            ..Binary::default()
        },
    );
    assert_eq!(all.places("tool"), Err(TOO_MANY));
}

/// The folders of the administrator, also from files that others name.
#[test]
fn the_list_of_folders_on_linux() {
    let dir = tempfile::tempdir().unwrap();
    let etc = dir.path();
    std::fs::create_dir(etc.join("ld.so.conf.d")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(etc.join(name), text).unwrap();
    // It names itself, and that ends.
    write(
        "ld.so.conf",
        "include ld.so.conf.d/*.conf\ninclude ld.so.conf\n/first # why\n",
    );
    write("ld.so.conf.d/a.conf", "/second\n# /not\n");
    write("ld.so.conf.d/a.other", "/not\n");
    let folders = folders_of_linux(etc);
    let has = |name: &str| folders.contains(&PathBuf::from(name));
    assert!(
        has("/lib") && has("/first") && has("/second") && !has("/not"),
        "{folders:?}"
    );
}

#[test]
fn what_a_file_names_is_remembered_only_while_the_file_is_the_same() {
    let all = Scratch::new(Format::MachO);
    let binaries = Binaries::default();
    let path = all.root.join("tool");
    let names = |path: &Path| binaries.read(path).unwrap()[0].needed.clone();
    let remembered = || binaries.0.lock().unwrap().len();
    all.write(
        "tool",
        &Binary {
            needed: &["/a"],
            ..Binary::default()
        },
    );
    assert_eq!(names(&path), [PathBuf::from("/a")]);
    // It could change again at the same moment.
    assert_eq!(remembered(), 0);
    let state = FileState::of(&path.metadata().unwrap()).unwrap();
    assert!(!state.is_settled());
    let settled = FileState {
        changed: (state.changed.0 - 10, 0),
        ..state
    };
    assert!(settled.is_settled());

    // As after some time: what is remembered counts for this state of the file, and for no other.
    let other = binary::read(&mut Cursor::new(
        Binary {
            needed: &["/known"],
            ..Binary::default()
        }
        .macho(),
    ));
    binaries
        .0
        .lock()
        .unwrap()
        .insert(state, other.unwrap().into());
    assert_eq!(names(&path), [PathBuf::from("/known")]);
    let modified = path.metadata().unwrap().modified().unwrap();
    all.write(
        "tool",
        &Binary {
            needed: &["/b"],
            ..Binary::default()
        },
    );
    // The same size, and the time of its content set back.
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(modified).unwrap();
    assert_eq!(path.metadata().unwrap().len(), state.size);
    assert_eq!(names(&path), [PathBuf::from("/b")]);
    let images = binaries.read(&path).unwrap();
    binaries.0.lock().unwrap().insert(state, images);
    binaries.forget();
    assert_eq!(remembered(), 0);
}

/// The folders of users have a second name there.
#[cfg(target_os = "macos")]
#[test]
fn only_the_folders_of_the_system_itself_need_no_look() {
    let system = System::of_this_machine();
    for (path, is_own) in [
        ("/usr/lib/libz.1.dylib", true),
        (
            "/System/Library/Frameworks/Security.framework/Security",
            true,
        ),
        ("/System/Volumes/Data/Users/a/libz.dylib", false),
        ("/usr/lib/../local/lib/libz.dylib", false),
        ("/usr/local/lib/libz.dylib", false),
        ("/usr/library/libz.dylib", false),
    ] {
        assert_eq!(system.is_own(Path::new(path)), is_own, "{path}");
    }
    assert!((system.has_cached)(Path::new("/usr/lib/libSystem.B.dylib")));
    assert!(!(system.has_cached)(Path::new("/usr/lib/libnone.dylib")));
}
