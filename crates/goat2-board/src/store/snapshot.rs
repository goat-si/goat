//! Integrity checking and atomic persistence for derived snapshots.

use std::path::Path;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{BoardError, BoardResult, ReadOnlyReason};

use super::journal::atomic_write;

fn corrupt() -> BoardError {
    BoardError::ReadOnly(ReadOnlyReason::SnapshotCorrupt)
}

// Sort recursively even when serde_json is built with preserve_order enabled.
pub(crate) fn canonical_bytes(value: &Value) -> Result<Vec<u8>, serde_json::Error> {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<_> = map.keys().collect();
                keys.sort_unstable();
                let mut result = serde_json::Map::new();
                for key in keys {
                    result.insert(key.clone(), sorted(&map[key]));
                }
                Value::Object(result)
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_vec(&sorted(value))
}

/// Serialize a versioned JSON object and add the digest of its canonical contents.
pub fn write<T: Serialize>(path: &Path, snapshot: &T) -> BoardResult<()> {
    let mut value = serde_json::to_value(snapshot).map_err(|e| BoardError::Io(e.to_string()))?;
    let object = value.as_object_mut().ok_or_else(corrupt)?;
    object.remove("digest");
    if !matches!(object.get("v").and_then(Value::as_u64), Some(1 | 2)) {
        return Err(corrupt());
    }
    let bytes = canonical_bytes(&value).map_err(|e| BoardError::Io(e.to_string()))?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    value
        .as_object_mut()
        .ok_or_else(corrupt)?
        .insert("digest".into(), Value::String(digest));
    let bytes = serde_json::to_vec(&value).map_err(|e| BoardError::Io(e.to_string()))?;
    atomic_write(path, &bytes)
}

/// Verify the version and digest before deserializing the snapshot.
pub fn read<T: DeserializeOwned>(path: &Path) -> BoardResult<T> {
    let bytes = std::fs::read(path)?;
    let mut value: Value = serde_json::from_slice(&bytes).map_err(|_| corrupt())?;
    let object = value.as_object_mut().ok_or_else(corrupt)?;
    match object.get("v").and_then(Value::as_u64) {
        Some(v) if v > 2 => return Err(BoardError::ReadOnly(ReadOnlyReason::FutureFormat)),
        Some(1 | 2) => {}
        _ => return Err(corrupt()),
    }
    let digest = object
        .remove("digest")
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or_else(corrupt)?;
    let canonical = canonical_bytes(&value).map_err(|_| corrupt())?;
    if format!("{:x}", Sha256::digest(&canonical)) != digest {
        return Err(corrupt());
    }
    serde_json::from_value(value).map_err(|_| corrupt())
}
