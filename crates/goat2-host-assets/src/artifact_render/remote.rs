//! Owner serving over Pen 2 (GOAT Artifacts P1-C slice C3, `docs/design/artifacts-p1c.md` section 5):
//! the requesting host reads one version of an artifact another machine owns, chunk by chunk over
//! one Pen 2 peer stream, and keeps it only when the whole text hashes to the version's
//! `contentSha256`. Every failure is a refusal: no partial text, no cached copy, no other path.

use futures_util::future::BoxFuture;
use goat2_contracts::{ARTIFACT_MAX_TEXT_BYTES, ArtifactId, ArtifactKind, ArtifactVersionId};
use sha2::{Digest, Sha256};

use super::VerifiedVersion;

/// Most bytes asked for in one chunk.
pub const ARTIFACT_CHUNK_BYTES: u32 = 512 * 1024;

/// One chunk the owner answered: bytes from the asked offset and what the whole version is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteArtifactChunk {
    pub bytes: Vec<u8>,
    pub total: u64,
    pub version: u32,
    pub version_id: ArtifactVersionId,
    pub content_sha256: String,
    pub kind: ArtifactKind,
}

/// Why a remote read was refused (value-free).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    /// The tunnel could not be opened or broke, or the owner did not answer.
    #[error("the owner could not be reached over Pen 2")]
    Unavailable,
    /// The owner's identity was not the one asked for, or it refused this machine.
    #[error("the owner refused or is not the machine asked for")]
    Refused,
    #[error("artifact not found on the owner")]
    NotFound,
    /// The bytes do not match what the owner said they are (hash, size, version or encoding).
    #[error("the artifact failed its integrity check")]
    Integrity,
}

/// Reads chunks of one artifact version from its owner over one peer stream.
pub trait ArtifactChunkSource: Send {
    /// At most `len` bytes from `offset`; `version` none = the latest (the first call only).
    fn read(
        &mut self,
        artifact_id: &ArtifactId,
        version: Option<u32>,
        offset: u64,
        len: u32,
    ) -> BoxFuture<'_, Result<RemoteArtifactChunk, FetchError>>;
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Reads the whole version (pinned to the version the first chunk names) and verifies it.
pub async fn fetch_verified(
    source: &mut dyn ArtifactChunkSource,
    artifact_id: &ArtifactId,
    version: Option<u32>,
) -> Result<VerifiedVersion, FetchError> {
    let first = source
        .read(artifact_id, version, 0, ARTIFACT_CHUNK_BYTES)
        .await?;
    if first.total > ARTIFACT_MAX_TEXT_BYTES
        || version.is_some_and(|v| v != first.version)
        || !first.version_id.is_well_formed()
        || !is_sha256_hex(&first.content_sha256)
        || first.bytes.len() as u64 > first.total
        || first.bytes.len() > ARTIFACT_CHUNK_BYTES as usize
    {
        return Err(FetchError::Integrity);
    }
    let mut text = first.bytes.clone();
    while (text.len() as u64) < first.total {
        let chunk = source
            .read(
                artifact_id,
                Some(first.version),
                text.len() as u64,
                ARTIFACT_CHUNK_BYTES,
            )
            .await?;
        let same = chunk.total == first.total
            && chunk.version == first.version
            && chunk.version_id == first.version_id
            && chunk.content_sha256 == first.content_sha256
            && chunk.kind == first.kind;
        if !same
            || chunk.bytes.is_empty()
            || chunk.bytes.len() > ARTIFACT_CHUNK_BYTES as usize
            || (text.len() + chunk.bytes.len()) as u64 > first.total
        {
            return Err(FetchError::Integrity);
        }
        text.extend_from_slice(&chunk.bytes);
    }
    let digest: String = Sha256::digest(&text)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if digest != first.content_sha256 {
        return Err(FetchError::Integrity);
    }
    let text = String::from_utf8(text).map_err(|_| FetchError::Integrity)?;
    Ok(VerifiedVersion {
        artifact_id: artifact_id.clone(),
        version: first.version,
        version_id: first.version_id,
        content_sha256: first.content_sha256,
        kind: first.kind,
        text,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    const ID: &str = "art_0123456789abcdef0123456789abcdef";
    const VID: &str = "artv_0123456789abcdef0123456789abcdef";

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Changes the chunk of the n-th call.
    type Tamper = Box<dyn FnMut(usize, &mut RemoteArtifactChunk) + Send>;

    /// An owner whose answers the test scripts (or tampers with).
    struct Scripted {
        text: Vec<u8>,
        tamper: Tamper,
        calls: usize,
        fail_at: Option<usize>,
        asked: VecDeque<(Option<u32>, u64)>,
    }

    impl Scripted {
        fn new(text: &[u8]) -> Self {
            Self {
                text: text.to_vec(),
                tamper: Box::new(|_, _| {}),
                calls: 0,
                fail_at: None,
                asked: VecDeque::new(),
            }
        }
    }

    impl ArtifactChunkSource for Scripted {
        fn read(
            &mut self,
            _artifact_id: &ArtifactId,
            version: Option<u32>,
            offset: u64,
            len: u32,
        ) -> BoxFuture<'_, Result<RemoteArtifactChunk, FetchError>> {
            Box::pin(async move {
                let call = self.calls;
                self.calls += 1;
                self.asked.push_back((version, offset));
                if self.fail_at == Some(call) {
                    return Err(FetchError::Unavailable);
                }
                let start = offset as usize;
                let end = (start + len as usize).min(self.text.len());
                let mut chunk = RemoteArtifactChunk {
                    bytes: self.text[start..end].to_vec(),
                    total: self.text.len() as u64,
                    version: 3,
                    version_id: ArtifactVersionId::new(VID),
                    content_sha256: sha(&self.text),
                    kind: ArtifactKind::Html,
                };
                (self.tamper)(call, &mut chunk);
                Ok(chunk)
            })
        }
    }

    fn run(source: &mut Scripted, version: Option<u32>) -> Result<VerifiedVersion, FetchError> {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(fetch_verified(source, &ArtifactId::new(ID), version))
    }

    #[test]
    fn a_multi_chunk_version_is_assembled_pinned_and_verified() {
        let text = "é".repeat(ARTIFACT_CHUNK_BYTES as usize); // 2 bytes each: two chunks
        let mut source = Scripted::new(text.as_bytes());
        let verified = run(&mut source, None).unwrap();
        assert_eq!(verified.text, text);
        assert_eq!(verified.version, 3);
        // The later chunk asks for the version the first one named.
        assert_eq!(
            source.asked.into_iter().collect::<Vec<_>>(),
            vec![(None, 0), (Some(3), u64::from(ARTIFACT_CHUNK_BYTES))]
        );
    }

    #[test]
    fn a_tampered_chunk_fails_the_sha256_check() {
        let text = "x".repeat(ARTIFACT_CHUNK_BYTES as usize + 10);
        let mut source = Scripted::new(text.as_bytes());
        source.tamper = Box::new(|call, chunk| {
            if call == 1 {
                chunk.bytes[0] ^= 1;
            }
        });
        assert_eq!(run(&mut source, None).unwrap_err(), FetchError::Integrity);
        // One flipped byte in a single-chunk text.
        let mut source = Scripted::new(b"<p>hello</p>");
        source.tamper = Box::new(|_, chunk| chunk.bytes[3] = b'H');
        assert_eq!(run(&mut source, None).unwrap_err(), FetchError::Integrity);
        // A forged hash that matches nothing sent.
        let mut source = Scripted::new(b"<p>hello</p>");
        source.tamper = Box::new(|_, chunk| chunk.content_sha256 = sha(b"<p>other</p>"));
        assert_eq!(run(&mut source, None).unwrap_err(), FetchError::Integrity);
    }

    #[test]
    fn a_version_that_changes_mid_read_or_lies_about_its_size_is_refused() {
        let text = "y".repeat(ARTIFACT_CHUNK_BYTES as usize + 10);
        for tamper in [
            Box::new(|call: usize, c: &mut RemoteArtifactChunk| {
                if call == 1 {
                    c.version = 4;
                }
            }) as Tamper,
            Box::new(|call, c| {
                if call == 1 {
                    c.version_id = ArtifactVersionId::new("artv_ffffffffffffffffffffffffffffffff");
                }
            }),
            Box::new(|call, c| {
                if call == 1 {
                    c.total += 1;
                }
            }),
            Box::new(|call, c| {
                if call == 1 {
                    c.bytes.clear();
                }
            }),
            Box::new(|_, c| c.total = ARTIFACT_MAX_TEXT_BYTES + 1),
            Box::new(|_, c| c.content_sha256 = "zz".into()),
        ] {
            let mut source = Scripted::new(text.as_bytes());
            source.tamper = tamper;
            assert_eq!(run(&mut source, None).unwrap_err(), FetchError::Integrity);
        }
        // An owner answering another version than the one asked for.
        let mut source = Scripted::new(b"<p>x</p>");
        assert_eq!(
            run(&mut source, Some(2)).unwrap_err(),
            FetchError::Integrity
        );
        // Bytes that hash right but are not UTF-8.
        let mut source = Scripted::new(&[0xff, 0xfe]);
        assert_eq!(run(&mut source, None).unwrap_err(), FetchError::Integrity);
    }

    #[test]
    fn a_tunnel_that_breaks_mid_read_fails_closed() {
        let text = "z".repeat(ARTIFACT_CHUNK_BYTES as usize + 10);
        let mut source = Scripted::new(text.as_bytes());
        source.fail_at = Some(1);
        assert_eq!(run(&mut source, None).unwrap_err(), FetchError::Unavailable);
    }
}
