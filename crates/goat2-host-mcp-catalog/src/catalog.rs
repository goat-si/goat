//! The ordered embedded sources of the agent surface.
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub struct Source {
    pub name: &'static str,
    pub json: &'static str,
}

pub const SOURCES: &[Source] = &[
    Source {
        name: "registry.json",
        json: include_str!("registry.json"),
    },
    Source {
        name: "catalog/html.json",
        json: include_str!("catalog/html.json"),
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
        name: "catalog/provider.json",
        json: include_str!("catalog/provider.json"),
    },
    Source {
        name: "catalog/provider_lifecycle.json",
        json: include_str!("catalog/provider_lifecycle.json"),
    },
    Source {
        name: "catalog/operation.json",
        json: include_str!("catalog/operation.json"),
    },
    Source {
        name: "catalog/attachment.json",
        json: include_str!("catalog/attachment.json"),
    },
    Source {
        name: "catalog/host.json",
        json: include_str!("catalog/host.json"),
    },
    Source {
        name: "catalog/remote_dispatch.json",
        json: include_str!("catalog/remote_dispatch.json"),
    },
    Source {
        name: "catalog/artifact_transfer.json",
        json: include_str!("catalog/artifact_transfer.json"),
    },
    Source {
        name: "catalog/terminal.json",
        json: include_str!("catalog/terminal.json"),
    },
    Source {
        name: "catalog/process.json",
        json: include_str!("catalog/process.json"),
    },
    Source {
        name: "catalog/server.json",
        json: include_str!("catalog/server.json"),
    },
    Source {
        name: "catalog/control.json",
        json: include_str!("catalog/control.json"),
    },
    Source {
        name: "catalog/control_extended.json",
        json: include_str!("catalog/control_extended.json"),
    },
    Source {
        name: "catalog/control_plane.json",
        json: include_str!("catalog/control_plane.json"),
    },
    Source {
        name: "catalog/memory.json",
        json: include_str!("catalog/memory.json"),
    },
    Source {
        name: "catalog/schedule.json",
        json: include_str!("catalog/schedule.json"),
    },
    Source {
        name: "catalog/core_extra.json",
        json: include_str!("catalog/core_extra.json"),
    },
    Source {
        name: "catalog/pull_request.json",
        json: include_str!("catalog/pull_request.json"),
    },
    Source {
        name: "catalog/review_findings.json",
        json: include_str!("catalog/review_findings.json"),
    },
    Source {
        name: "catalog/computer_use.json",
        json: include_str!("catalog/computer_use.json"),
    },
    Source {
        name: "catalog/browser_state.json",
        json: include_str!("catalog/browser_state.json"),
    },
    Source {
        name: "catalog/queue.json",
        json: include_str!("catalog/queue.json"),
    },
    Source {
        name: "catalog/goal.json",
        json: include_str!("catalog/goal.json"),
    },
    Source {
        name: "catalog/ssh.json",
        json: include_str!("catalog/ssh.json"),
    },
    Source {
        name: "catalog/appearance.json",
        json: include_str!("catalog/appearance.json"),
    },
    Source {
        name: "catalog/docs.json",
        json: include_str!("catalog/docs.json"),
    },
    Source {
        name: "catalog/part5_ops.json",
        json: include_str!("catalog/part5_ops.json"),
    },
    Source {
        name: "catalog/device.json",
        json: include_str!("catalog/device.json"),
    },
    Source {
        name: "catalog/mailbox.json",
        json: include_str!("catalog/mailbox.json"),
    },
    Source {
        name: "catalog/artifact.json",
        json: include_str!("catalog/artifact.json"),
    },
    Source {
        name: "catalog/storage.json",
        json: include_str!("catalog/storage.json"),
    },
    Source {
        name: "catalog/media.json",
        json: include_str!("catalog/media.json"),
    },
    Source {
        name: "catalog/slack.json",
        json: include_str!("catalog/slack.json"),
    },
    Source {
        name: "catalog/discord.json",
        json: include_str!("catalog/discord.json"),
    },
    Source {
        name: "catalog/telegram.json",
        json: include_str!("catalog/telegram.json"),
    },
    Source {
        name: "catalog/repo.json",
        json: include_str!("catalog/repo.json"),
    },
    Source {
        name: "catalog/job.json",
        json: include_str!("catalog/job.json"),
    },
    Source {
        name: "catalog/thread_group.json",
        json: include_str!("catalog/thread_group.json"),
    },
    Source {
        name: "catalog/connector.json",
        json: include_str!("catalog/connector.json"),
    },
    Source {
        name: "catalog/board.json",
        json: include_str!("catalog/board.json"),
    },
    Source {
        name: "catalog/cloud.json",
        json: include_str!("catalog/cloud.json"),
    },
    Source {
        name: "catalog/pen_pairing.json",
        json: include_str!("catalog/pen_pairing.json"),
    },
    Source {
        name: "catalog/goat_apps.json",
        json: include_str!("catalog/goat_apps.json"),
    },
];

/// Parse each source as an array and reject ambiguous paths, names, or source names.
pub fn load(sources: &[Source]) -> Result<Vec<Value>, serde_json::Error> {
    fn duplicate(what: &str, value: &str) -> serde_json::Error {
        serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("duplicate registry {what}: {value}"),
        ))
    }
    let (mut names, mut lookup) = (HashSet::new(), HashMap::new());
    let mut entries = Vec::new();
    for source in sources {
        if !names.insert(source.name) {
            return Err(duplicate("source", source.name));
        }
        let group: Vec<Value> = serde_json::from_str(source.json)?;
        for entry in group {
            let mut keys = Vec::new();
            if let Some(path) = entry.get("path").and_then(Value::as_str) {
                keys.push(path.to_owned());
                keys.push(format!("goat_{}", path.replace('.', "_")));
            }
            if let Some(name) = entry.get("name").and_then(Value::as_str) {
                keys.push(name.to_owned());
            }
            if let Some(aliases) = entry.get("aliases").and_then(Value::as_array) {
                keys.extend(aliases.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            for key in keys {
                if let Some(previous) = lookup.insert(key.clone(), entries.len())
                    && previous != entries.len()
                {
                    return Err(duplicate("lookup", &key));
                }
            }
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// FNV-1a over length-delimited source names and JSON bytes, in source order.
pub fn fingerprint(sources: &[Source]) -> String {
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
