//! Packs the committed JSON Schema and TypeScript of the contracts for goat2 schema. Rendering them at run time
//! would link the schemars and ts-rs code of every contract type into goat2 (docs/RELEASE.md "Host binary size").
//!
//! A pack is deflated text of parts that end in NUL. The first part has a line per file: its path in the repository
//! and the numbers of the parts it is made of. The schemas repeat the definitions they share, so each is kept once.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Name in OUT_DIR, folder in the repository. schema_cmd_tests.rs checks the packed files against the generator.
const PACKS: [(&str, &str); 2] = [
    ("schemas.deflate", "packages/contracts-rs/schema"),
    ("types.deflate", "packages/contracts-rs/src/generated"),
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let env = |name: &str| PathBuf::from(std::env::var_os(name).expect("set by Cargo"));
    let root = env("CARGO_MANIFEST_DIR").join("../..");
    for (name, dir) in PACKS {
        // Cargo looks at every file below a folder.
        println!("cargo:rerun-if-changed=../../{dir}");
        let mut files = Vec::new();
        collect(&root.join(dir), dir, &mut files);
        assert!(!files.is_empty(), "{dir} has no files");
        files.sort();
        let file = std::fs::File::create(env("OUT_DIR").join(name)).expect("create the pack");
        let mut packed = flate2::write::DeflateEncoder::new(file, flate2::Compression::best());
        packed.write_all(pack(&files).as_bytes()).expect("compress");
        packed.finish().expect("write the pack");
    }
}

fn pack(files: &[(String, String)]) -> String {
    let mut numbers: HashMap<&str, usize> = HashMap::new();
    let (mut index, mut parts) = (String::new(), String::new());
    for (path, text) in files {
        assert!(
            !path.contains([' ', '\n', '\0']) && !text.contains('\0'),
            "{path}"
        );
        index.push_str(path);
        for part in split(text) {
            let next = numbers.len();
            let number = *numbers.entry(part).or_insert_with(|| {
                parts.push_str(part);
                parts.push('\0');
                next
            });
            write!(index, " {number}").expect("write to a string");
        }
        index.push('\n');
    }
    format!("{index}\0{parts}")
}

/// Cuts before each line of a key at the second level, where a schema has its definitions.
fn split(text: &str) -> Vec<&str> {
    let (mut parts, mut start, mut at) = (Vec::new(), 0, 0);
    for line in text.split_inclusive('\n') {
        if line.starts_with("    \"") && at > start {
            parts.push(&text[start..at]);
            start = at;
        }
        at += line.len();
    }
    parts.push(&text[start..]);
    parts
}

/// Every file under dir with its path in the repository, separated by / on every system.
fn collect(dir: &Path, name: &str, files: &mut Vec<(String, String)>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("read a folder entry").path();
        let file = path.file_name().and_then(|n| n.to_str()).expect("a name");
        let name = format!("{name}/{file}");
        if path.is_dir() {
            collect(&path, &name, files);
        } else if name.ends_with(".json") || name.ends_with(".ts") {
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            files.push((name, text));
        }
    }
}
