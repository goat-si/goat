use super::*;
use crate::declarative::import::read_archive;
use crate::declarative::{Gate, MAX_ARCHIVE_BYTES};

fn refused(bytes: &[u8]) -> (Gate, &'static str) {
    let refusal = read_archive(bytes).expect_err("refused");
    (refusal.gate, refusal.code)
}

fn manifest() -> Vec<u8> {
    sample(PUBLIC).to_string().into_bytes()
}

/// Rewrites every central directory entry with `edit(entry header, name)`.
fn edit_directory(mut bytes: Vec<u8>, edit: impl Fn(&mut [u8], &str)) -> Vec<u8> {
    let mut at = 0;
    while let Some(found) = bytes[at..].windows(4).position(|w| w == b"PK\x01\x02") {
        let start = at + found;
        let name_len = usize::from(u16::from_le_bytes([bytes[start + 28], bytes[start + 29]]));
        let name = String::from_utf8_lossy(&bytes[start + 46..start + 46 + name_len]).into_owned();
        edit(&mut bytes[start..start + 46], &name);
        at = start + 46;
    }
    bytes
}

/// The same file name in both places, replaced by one of the same length.
fn rename(bytes: Vec<u8>, from: &str, to: &str) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let mut out = bytes;
    for at in 0..out.len() - from.len() {
        if &out[at..at + from.len()] == from.as_bytes() {
            out[at..at + from.len()].copy_from_slice(to.as_bytes());
        }
    }
    out
}

#[test]
fn a_plain_package_is_read() {
    let bytes = package(&sample(PUBLIC));
    let (definition, sha256) = read_archive(&bytes).unwrap();
    assert_eq!(definition.id, "acme-tickets");
    assert_eq!(sha256.len(), 64);
}

#[test]
fn gate_1_refuses_size_form_and_compression_bombs() {
    assert_eq!(
        refused(&vec![0; MAX_ARCHIVE_BYTES + 1]),
        (Gate::Archive, "archive_too_large")
    );
    assert_eq!(refused(b""), (Gate::Archive, "not_a_zip"));
    assert_eq!(refused(b"{}"), (Gate::Archive, "not_a_zip"));
    assert_eq!(
        refused(b"PK\x03\x04 nothing else"),
        (Gate::Archive, "damaged_zip")
    );
    // Something in front of the archive, or behind it.
    let good = package(&sample(PUBLIC));
    assert_eq!(
        refused(&[b"MZ".as_slice(), &good].concat()),
        (Gate::Archive, "not_a_zip")
    );
    assert_eq!(
        refused(&[&good, b"tail".as_slice()].concat()),
        (Gate::Archive, "damaged_zip")
    );
    let zeros = vec![0u8; 3 * 1024 * 1024];
    assert_eq!(
        refused(&zip_of(&[
            ("connector.json", &manifest()),
            ("README.md", &zeros)
        ])),
        (Gate::Archive, "compression_ratio")
    );
}

/// The sizes in the directory are claims. What comes out while unpacking is counted.
#[test]
fn gate_1_counts_what_really_comes_out() {
    let zeros = vec![0u8; 5 * 1024 * 1024];
    let bomb = zip_of(&[("connector.json", &manifest()), ("README.md", &zeros)]);
    let lying = edit_directory(bomb, |entry, name| {
        if name == "README.md" {
            entry[24..28].copy_from_slice(&100u32.to_le_bytes());
        }
    });
    assert_eq!(refused(&lying).0, Gate::Archive);
}

#[test]
fn gate_2_refuses_paths_links_and_strangers() {
    let base = || zip_of(&[("connector.json", &manifest()), ("README.md", b"x")]);
    for (to, code) in [
        ("../EAD.md", "unsafe_path"),
        ("/EADME.md", "unsafe_path"),
        ("..\\EAD.md", "unsafe_path"),
        ("C:EADM.md", "unsafe_path"),
        ("a/EADM.md", "unexpected_file"),
        ("readme.md", "unexpected_file"),
        ("run_me.sh", "unexpected_file"),
    ] {
        assert_eq!(
            refused(&rename(base(), "README.md", to)),
            (Gate::Entries, code),
            "{to}"
        );
    }
    let many: Vec<(String, Vec<u8>)> = (0..33).map(|i| (format!("f{i}"), Vec::new())).collect();
    let many: Vec<(&str, &[u8])> = many
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    assert_eq!(refused(&zip_of(&many)), (Gate::Entries, "entry_count"));
    assert_eq!(
        refused(&zip_of(&[("README.md", b"x")])),
        (Gate::Entries, "manifest_missing")
    );
    assert_eq!(refused(&zip_of(&[])).0, Gate::Archive);

    let mode = |mode: u32| {
        edit_directory(base(), move |entry, name| {
            if name == "README.md" {
                entry[38..42].copy_from_slice(&(mode << 16).to_le_bytes());
            }
        })
    };
    for special in [0o120_777, 0o040_755, 0o020_644, 0o010_644, 0o140_755] {
        assert_eq!(
            refused(&mode(special)),
            (Gate::Entries, "link_or_special_file"),
            "{special:o}"
        );
    }
    assert!(read_archive(&mode(0o100_644)).is_ok());
    let encrypted = edit_directory(base(), |entry, _| entry[8] |= 1);
    assert_eq!(refused(&encrypted), (Gate::Entries, "encrypted"));
}

/// The zip reader keeps one of two entries with the same name, so a checker that asks it never sees the other.
#[test]
fn gate_2_sees_both_of_two_entries_with_one_name() {
    let other = sample("https://9.9.9.9").to_string();
    let two = zip_of(&[
        ("connector.json", &manifest()),
        ("connectOr.json", other.as_bytes()),
    ]);
    assert_eq!(refused(&two), (Gate::Entries, "duplicate_entry"), "by case");
    let same = rename(two, "connectOr.json", "connector.json");
    assert_eq!(
        zip::ZipArchive::new(std::io::Cursor::new(&same))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(refused(&same), (Gate::Entries, "duplicate_entry"));
}

#[test]
fn gate_3_refuses_a_manifest_without_repeating_its_values() {
    let read =
        |bytes: &[u8]| read_archive(&zip_of(&[("connector.json", bytes)])).expect_err("refused");
    assert_eq!(read(b"\xff\xfe").code, "invalid_encoding");
    assert_eq!(read(b"not json").code, "invalid_manifest");
    let mut value = sample(PUBLIC);
    value["schemaVersion"] = json!("canary-value-1234");
    let refusal = read(value.to_string().as_bytes());
    assert_eq!(
        (refusal.gate, refusal.code),
        (Gate::Manifest, "invalid_manifest")
    );
    assert!(!refusal.message.contains("canary"), "{}", refusal.message);
    let mut value = sample(PUBLIC);
    value["script"] = json!("canary");
    let refusal = read(value.to_string().as_bytes());
    assert!(
        refusal.message.contains("script") && !refusal.message.contains("canary"),
        "{}",
        refusal.message
    );
    let twice = r#"{"schemaVersion":1,"schemaVersion":1}"#;
    assert_eq!(read(twice.as_bytes()).code, "invalid_manifest");
    // Also where serde would keep the last one without a word.
    let shown_twice = sample(PUBLIC).to_string().replacen(
        "\"state\":\"{{state}}\"",
        "\"state\":\"a\",\"state\":\"{{state}}\"",
        1,
    );
    assert_ne!(shown_twice, sample(PUBLIC).to_string());
    assert_eq!(read(shown_twice.as_bytes()).code, "duplicate_key");
}
