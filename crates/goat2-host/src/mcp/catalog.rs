//! The ordered embedded sources of the agent surface.
use serde_json::Value;
use std::collections::HashSet;

pub(super) struct Source {
    pub name: &'static str,
    pub json: &'static str,
}

pub(super) const SOURCES: &[Source] = &[
    Source {
        name: "registry.json",
        json: include_str!("registry.json"),
    },
    Source {
        name: "catalog/workspace.json",
        json: include_str!("catalog/workspace.json"),
    },
    Source {
        name: "catalog/worktree.json",
        json: include_str!("catalog/worktree.json"),
    },
    Source {
        name: "catalog/project.json",
        json: include_str!("catalog/project.json"),
    },
    Source {
        name: "catalog/operation.json",
        json: include_str!("catalog/operation.json"),
    },
];

/// Parse each source as an array and reject ambiguous paths, names, or source names.
pub(super) fn load(sources: &[Source]) -> Result<Vec<Value>, serde_json::Error> {
    fn duplicate(what: &str, value: &str) -> serde_json::Error {
        serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("duplicate registry {what}: {value}"),
        ))
    }
    let (mut names, mut lookup) = (HashSet::new(), HashSet::new());
    let mut entries = Vec::new();
    for source in sources {
        if !names.insert(source.name) {
            return Err(duplicate("source", source.name));
        }
        let group: Vec<Value> = serde_json::from_str(source.json)?;
        for entry in group {
            for field in ["path", "name"] {
                if let Some(value) = entry.get(field).and_then(Value::as_str)
                    && !lookup.insert(value.to_owned())
                {
                    return Err(duplicate("lookup", value));
                }
            }
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// FNV-1a over length-delimited source names and JSON bytes, in source order.
pub(super) fn fingerprint(sources: &[Source]) -> String {
    let mut hash = 0x811c9dc5u32;
    for source in sources {
        for bytes in [source.name.as_bytes(), source.json.as_bytes()] {
            for byte in (bytes.len() as u64).to_le_bytes().iter().chain(bytes) {
                hash = (hash ^ u32::from(*byte)).wrapping_mul(0x01000193);
            }
        }
    }
    format!("{hash:08x}")
}
