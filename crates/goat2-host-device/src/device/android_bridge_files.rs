//! Files between this host and a companion phone: what the person shared there, and files for its
//! downloads. The phone names files by id only, and each side checks size and SHA-256.

use std::time::Duration;

use base64::Engine as _;
use goat2_phone::MAX_PHONE_FILE_BYTES;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{AndroidBridgeSession, BridgeCommand, BridgeError};

const PART_DEADLINE: Duration = Duration::from_secs(20);
/// Raw bytes of one part. As base64 it fits the 256 KiB a request may have.
const PUT_BYTES: usize = 128 * 1024;
/// More rows than the phone keeps are not a list of it.
const MAX_FILES: usize = 50;
const MAX_NAME_BYTES: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneFile {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub shared_at_ms: u64,
}

#[derive(Deserialize)]
struct FileListResult {
    files: Vec<PhoneFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileReadResult {
    size: u64,
    sha256: String,
    data_base64: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilePutResult {
    received: u64,
    #[serde(default)]
    saved_as: Option<String>,
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl PhoneFile {
    fn is_sound(&self) -> bool {
        is_hex(&self.id, 32)
            && is_hex(&self.sha256, 64)
            && self.size <= MAX_PHONE_FILE_BYTES
            && !self.name.is_empty()
            && self.name.len() <= MAX_NAME_BYTES
            && !self.name.chars().any(char::is_control)
    }
}

fn invalid() -> BridgeError {
    BridgeError::refused("invalid_response")
}

impl AndroidBridgeSession {
    pub async fn files(&self) -> Result<Vec<PhoneFile>, BridgeError> {
        let mut listed: FileListResult = self
            .client
            .call(BridgeCommand::FileList {}, None, PART_DEADLINE)
            .await?;
        listed.files.retain(PhoneFile::is_sound);
        listed.files.truncate(MAX_FILES);
        Ok(listed.files)
    }

    /// The whole file, checked against the hash the phone gave before the first byte.
    pub async fn read_file(&self, id: &str) -> Result<(PhoneFile, Vec<u8>), BridgeError> {
        let file = self
            .files()
            .await?
            .into_iter()
            .find(|f| f.id == id)
            .ok_or_else(|| BridgeError::refused("file_not_found"))?;
        let mut bytes: Vec<u8> = Vec::new();
        while (bytes.len() as u64) < file.size {
            let part: FileReadResult = self
                .client
                .call(
                    BridgeCommand::FileRead {
                        id: file.id.clone(),
                        offset: bytes.len() as u64,
                    },
                    None,
                    PART_DEADLINE,
                )
                .await?;
            let data = base64::engine::general_purpose::STANDARD
                .decode(part.data_base64)
                .map_err(|_| invalid())?;
            let fits = (bytes.len() + data.len()) as u64 <= file.size;
            if data.is_empty() || !fits || part.size != file.size || part.sha256 != file.sha256 {
                return Err(invalid());
            }
            bytes.extend_from_slice(&data);
        }
        if hex(&Sha256::digest(&bytes)) != file.sha256 {
            return Err(BridgeError::refused("file_rejected"));
        }
        Ok((file, bytes))
    }

    pub async fn remove_file(&self, id: &str, epoch: u64) -> Result<(), BridgeError> {
        if !is_hex(id, 32) {
            return Err(BridgeError::refused("file_not_found"));
        }
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        self.client
            .call_raw(
                BridgeCommand::FileRemove { id: id.to_owned() },
                Some(pass),
                PART_DEADLINE,
            )
            .await
            .map(|_| ())
    }

    /// Saves `bytes` in the phone's downloads and returns the name it got there. Only the last part
    /// makes the file appear, so a failure before it changed nothing the person sees.
    pub async fn put_file(
        &self,
        name: &str,
        bytes: &[u8],
        epoch: u64,
    ) -> Result<String, BridgeError> {
        if bytes.len() as u64 > MAX_PHONE_FILE_BYTES {
            return Err(BridgeError::refused("file_too_large"));
        }
        // One pass for all parts: a pause in between ends the transfer, also when it was lifted.
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        let transfer_id = uuid::Uuid::new_v4().simple().to_string();
        let sha256 = hex(&Sha256::digest(bytes));
        let mut sent = 0;
        loop {
            let end = bytes.len().min(sent + PUT_BYTES);
            let first = sent == 0;
            let last = end == bytes.len();
            let step: FilePutResult = self
                .client
                .call(
                    BridgeCommand::FilePut {
                        transfer_id: transfer_id.clone(),
                        offset: sent as u64,
                        name: first.then(|| name.to_owned()),
                        size: first.then_some(bytes.len() as u64),
                        sha256: first.then(|| sha256.clone()),
                        data_base64: base64::engine::general_purpose::STANDARD
                            .encode(&bytes[sent..end]),
                    },
                    Some(pass),
                    PART_DEADLINE,
                )
                .await
                .map_err(|err| BridgeError {
                    maybe_sent: err.maybe_sent && last,
                    ..err
                })?;
            if step.received != end as u64 {
                return Err(invalid());
            }
            if last {
                return step.saved_as.ok_or_else(invalid);
            }
            sent = end;
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
#[path = "android_bridge_files_tests.rs"]
mod tests;
