//! The `.zip` importer: gates 1 to 3 read the archive, gates 4 to 7 are in [super::service].

use std::collections::BTreeSet;
use std::io::{Cursor, Read as _};

use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use super::manifest::ConnectorDefinition;
use super::store::{Connector, sha256_hex};
use super::validate::{Author, validate_manifest};
use super::{Gate, Refusal};

pub const MAX_ARCHIVE_BYTES: usize = 1024 * 1024;
const MAX_UNPACKED_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 512 * 1024;
const MAX_RATIO: u64 = 100;
const MAX_ENTRIES: usize = 32;
const MANIFEST_NAME: &str = "connector.json";
/// Everything a package may hold. Only the definition is kept.
const ALLOWED_NAMES: [&str; 4] = [MANIFEST_NAME, "README.md", "LICENSE", "icon.png"];

/// What a person sees before agreeing to an import.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    /// The whole definition, so nothing the requests will hold can be left out of what is shown.
    pub definition: ConnectorDefinition,
    pub host: String,
    /// The install must name this digest, so what is installed is what was shown.
    pub package_sha256: String,
    pub passed_gates: Vec<Gate>,
}

impl ImportPreview {
    pub fn new(connector: &Connector, package_sha256: String) -> Self {
        Self {
            definition: connector.definition.clone(),
            host: connector.host(),
            package_sha256,
            passed_gates: vec![
                Gate::Archive,
                Gate::Entries,
                Gate::Manifest,
                Gate::Identity,
                Gate::Endpoint,
                Gate::Secrets,
            ],
        }
    }
}

/// Gates 1 to 3. Returns the definition and the archive's SHA-256.
pub fn read_archive(bytes: &[u8]) -> Result<(ConnectorDefinition, String), Refusal> {
    let directory = check_archive(bytes)?;
    check_entries(&directory)?;
    let raw = read_manifest(bytes, directory.len())?;
    let text = std::str::from_utf8(&raw).map_err(|_| {
        Refusal::new(
            Gate::Manifest,
            "invalid_encoding",
            "connector.json must be UTF-8.",
        )
    })?;
    let definition: ConnectorDefinition = serde_json::from_str(text).map_err(|e| {
        Refusal::new(
            Gate::Manifest,
            "invalid_manifest",
            // serde names fields and types, and quotes values: a value could be a secret.
            format!(
                "connector.json is not valid at line {}, column {}: {}",
                e.line(),
                e.column(),
                kind(&e)
            ),
        )
    })?;
    if serde_json::from_str::<UniqueKeys>(text).is_err() {
        return Err(Refusal::new(
            Gate::Manifest,
            "duplicate_key",
            "connector.json has the same name twice in one object, so readers could disagree about it.",
        ));
    }
    validate_manifest(&definition, Author::Person)?;
    Ok((definition, sha256_hex(bytes)))
}

/// JSON in which no object has a name twice. serde keeps the last of two entries of a map without a word.
struct UniqueKeys;

impl<'de> Deserialize<'de> for UniqueKeys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Walk;
        impl<'de> Visitor<'de> for Walk {
            type Value = UniqueKeys;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON")
            }
            fn visit_bool<E>(self, _: bool) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }
            fn visit_i64<E>(self, _: i64) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }
            fn visit_u64<E>(self, _: u64) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }
            fn visit_f64<E>(self, _: f64) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }
            fn visit_str<E>(self, _: &str) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }
            fn visit_unit<E>(self) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<UniqueKeys, A::Error> {
                while seq.next_element::<UniqueKeys>()?.is_some() {}
                Ok(UniqueKeys)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<UniqueKeys, A::Error> {
                let mut seen = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key) {
                        return Err(A::Error::custom("duplicate key"));
                    }
                    map.next_value::<UniqueKeys>()?;
                }
                Ok(UniqueKeys)
            }
        }
        deserializer.deserialize_any(Walk)
    }
}

fn kind(error: &serde_json::Error) -> String {
    let text = error.to_string();
    let field = ["unknown field ", "missing field ", "duplicate field "]
        .iter()
        .find_map(|start| text.strip_prefix(start).map(|rest| (start, rest)))
        .and_then(|(start, rest)| {
            rest.split('`')
                .nth(1)
                .map(|name| format!("{start}'{name:.64}'."))
        });
    field.unwrap_or_else(|| match error.classify() {
        serde_json::error::Category::Data => {
            "a value does not fit version 1 of the format.".to_owned()
        }
        _ => "it is not JSON.".to_owned(),
    })
}

/// One entry of the central directory, read directly so that duplicates and file modes cannot hide behind the zip
/// reader's index.
struct RawEntry {
    name: Vec<u8>,
    flags: u16,
    compressed: u64,
    unpacked: u64,
    mode: u32,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Gate 1: size, form and compression ratio.
fn check_archive(bytes: &[u8]) -> Result<Vec<RawEntry>, Refusal> {
    let refuse = |code, message: &str| Refusal::new(Gate::Archive, code, message);
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err(refuse(
            "archive_too_large",
            "The package is larger than 1 MiB.",
        ));
    }
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err(refuse("not_a_zip", "The package is not a .zip file."));
    }
    let entries = central_directory(bytes).ok_or_else(|| {
        refuse(
            "damaged_zip",
            "The .zip file is damaged or uses a form GOAT does not accept.",
        )
    })?;
    let mut total = 0u64;
    for entry in &entries {
        total = total.saturating_add(entry.unpacked);
        if entry.unpacked > MAX_RATIO.saturating_mul(entry.compressed.max(1)) {
            return Err(refuse(
                "compression_ratio",
                "The package is compressed more than 100 to 1.",
            ));
        }
    }
    if total > MAX_UNPACKED_BYTES {
        return Err(refuse(
            "unpacked_too_large",
            "The package holds more than 4 MiB.",
        ));
    }
    Ok(entries)
}

/// `None` for anything irregular: no end record, zip64, several disks, data after the end, a gap, or a count that does
/// not fit.
fn central_directory(bytes: &[u8]) -> Option<Vec<RawEntry>> {
    let end = (0..=bytes.len().checked_sub(22)?)
        .rev()
        .take(22 + usize::from(u16::MAX))
        .find(|at| {
            bytes[*at..].starts_with(b"PK\x05\x06")
                && u16_at(bytes, at + 20)
                    .is_some_and(|comment| at + 22 + usize::from(comment) == bytes.len())
        })?;
    let count = u16_at(bytes, end + 10)?;
    let one_disk = u32_at(bytes, end + 4)? == 0 && u16_at(bytes, end + 8)? == count;
    let size = u32_at(bytes, end + 12)? as usize;
    let mut at = u32_at(bytes, end + 16)? as usize;
    if !one_disk || count == u16::MAX || at.checked_add(size)? != end {
        return None;
    }
    let mut entries = Vec::new();
    while at < end {
        if !bytes[at..].starts_with(b"PK\x01\x02") {
            return None;
        }
        let name_len = usize::from(u16_at(bytes, at + 28)?);
        let extra_len = usize::from(u16_at(bytes, at + 30)?);
        let comment_len = usize::from(u16_at(bytes, at + 32)?);
        let next = at + 46 + name_len + extra_len + comment_len;
        if next > end {
            return None;
        }
        entries.push(RawEntry {
            name: bytes.get(at + 46..at + 46 + name_len)?.to_vec(),
            flags: u16_at(bytes, at + 8)?,
            compressed: u64::from(u32_at(bytes, at + 20)?),
            unpacked: u64::from(u32_at(bytes, at + 24)?),
            mode: u32_at(bytes, at + 38)? >> 16,
        });
        at = next;
    }
    (entries.len() == usize::from(count)).then_some(entries)
}

/// Gate 2: only the files a package may have, each once, at the top.
fn check_entries(entries: &[RawEntry]) -> Result<(), Refusal> {
    let refuse = |code, message: &str| Err(Refusal::new(Gate::Entries, code, message));
    if entries.is_empty() || entries.len() > MAX_ENTRIES {
        return refuse("entry_count", "The package must hold 1 to 32 files.");
    }
    let mut seen = BTreeSet::new();
    for entry in entries {
        let Ok(name) = std::str::from_utf8(&entry.name) else {
            return refuse("unsafe_path", "A file name in the package is not valid.");
        };
        let climbs = name.split(['/', '\\']).any(|part| part == "..");
        if climbs || name.starts_with(['/', '\\']) || name.contains(['\\', ':', '\0']) {
            return refuse(
                "unsafe_path",
                "A file name in the package points outside of it.",
            );
        }
        // Regular files only; 0 is what archives from systems without file modes have.
        if !matches!(entry.mode & 0o170_000, 0 | 0o100_000) {
            return refuse(
                "link_or_special_file",
                "The package holds a link, a folder or a special file.",
            );
        }
        if entry.flags & 0x2041 != 0 {
            return refuse("encrypted", "The package is encrypted.");
        }
        if !seen.insert(name.to_lowercase()) {
            return refuse("duplicate_entry", "The package holds the same file twice.");
        }
        if !ALLOWED_NAMES.contains(&name) {
            return refuse(
                "unexpected_file",
                "Only connector.json, README.md, LICENSE and icon.png are allowed, without folders.",
            );
        }
    }
    if !seen.contains(MANIFEST_NAME) {
        return refuse("manifest_missing", "The package has no connector.json.");
    }
    Ok(())
}

/// Unpacks every file, counting what really comes out: the sizes in the directory are only claims.
fn read_manifest(bytes: &[u8], expected: usize) -> Result<Vec<u8>, Refusal> {
    let damaged = || Refusal::new(Gate::Archive, "damaged_zip", "The .zip file is damaged.");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| damaged())?;
    if archive.len() != expected {
        return Err(damaged());
    }
    let mut manifest = None;
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).map_err(|_| damaged())?;
        let is_manifest = file.name().map_err(|_| damaged())? == MANIFEST_NAME;
        let mut unpacked = Vec::new();
        file.by_ref()
            .take(MAX_UNPACKED_BYTES - total + 1)
            .read_to_end(&mut unpacked)
            .map_err(|_| damaged())?;
        total += unpacked.len() as u64;
        if total > MAX_UNPACKED_BYTES {
            return Err(Refusal::new(
                Gate::Archive,
                "unpacked_too_large",
                "The package holds more than 4 MiB.",
            ));
        }
        if is_manifest {
            manifest = Some(unpacked);
        }
    }
    let manifest = manifest.ok_or_else(damaged)?;
    if manifest.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(Refusal::new(
            Gate::Manifest,
            "manifest_too_large",
            "connector.json is larger than 512 KiB.",
        ));
    }
    Ok(manifest)
}
