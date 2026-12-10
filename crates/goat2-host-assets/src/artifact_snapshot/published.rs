//! P2 published snapshots: one immutable, owner-reviewed, redacted copy of one artifact version.
//!
//! Flow (`docs/design/artifacts-p2-p4.md` section 2):
//! 1. [scan] reports what the shared secret ruleset (`goat2-secret-redaction`) and the local path
//!    rule find, line by line, and the text it would publish. It never rewrites silently: the
//!    person sees the findings and approves this exact scan ([OwnerReview] carries its hash).
//! 2. [PublishedSnapshotStore::create] re-checks the version's hash, re-runs the scan, refuses
//!    without a matching review, and writes the redacted text with its own hash and an
//!    HMAC-authenticated manifest (publish key hierarchy) into a new, never-rewritten folder.
//! 3. [PublishedSnapshotStore::serve] checks the revocation list first and fails closed when it
//!    cannot be read, then the manifest's HMAC, expiry and the content hash.
//!
//! A published snapshot is TLS-only, never end-to-end encrypted
//! ([goat2_contracts::ARTIFACT_PUBLISH_TRANSPORT_LABEL]). Uploading it is gated by
//! [PublishGate]: with no endpoint configured (the default) there is no target and nothing is sent.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use goat2_contracts::{
    ARTIFACT_PUBLISH_MAX_TTL_MS, ArtifactRecord, ArtifactSnapshotErrorCode as Code,
    ArtifactSnapshotTransport, ArtifactVersionRecord, PublishedSnapshotId, PublishedSnapshotRecord,
};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::keys::PublishSigningKey;
use super::revocation::{RevocationScope, RevocationStore};
use super::{SnapshotError, random_hex_128, refuse, sha256_hex};

/// Milliseconds since the Unix epoch.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// What a published copy shows where a home-folder path was.
pub const LOCAL_PATH_REPLACEMENT: &str = "~";

/// Home-folder paths (`/Users/<name>`, `/home/<name>`, `C:\\Users\\<name>`, JSON-escaped too):
/// they name the person and their machine layout.
static LOCAL_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:/Users|/home)/[^/\s"'<>`]+|[A-Za-z]:(?:\\\\|\\)Users(?:\\\\|\\)[^\\\s"'<>`]+"#)
        .expect("the local path pattern is a valid regex")
});

/// What a scan found on one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    /// A value the shared secret ruleset recognises.
    Secret,
    /// A home-folder path.
    LocalPath,
}

/// One finding. `line` is 1-based; 0 means a secret that spans lines (a PEM block).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactionFinding {
    pub line: u32,
    pub kind: FindingKind,
}

/// The result of [scan]: what was found and exactly what would be published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactionScan {
    pub source_sha256: String,
    pub findings: Vec<RedactionFinding>,
    pub published_text: String,
    pub published_sha256: String,
    /// Hash of (source hash, findings, published hash): what an [OwnerReview] approves.
    pub review_sha256: String,
}

/// The person approved one [RedactionScan] (by its `review_sha256`) in the publish dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerReview {
    pub review_sha256: String,
}

/// Scans `text` for secrets and home-folder paths and builds the text a publish would upload.
pub fn scan(text: &str) -> RedactionScan {
    let mut findings = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let n = u32::try_from(i + 1).unwrap_or(u32::MAX);
        if goat2_secret_redaction::redact_text(line) != line {
            findings.push(RedactionFinding {
                line: n,
                kind: FindingKind::Secret,
            });
        }
        if LOCAL_PATH.is_match(line) {
            findings.push(RedactionFinding {
                line: n,
                kind: FindingKind::LocalPath,
            });
        }
    }
    let secrets_out = goat2_secret_redaction::redact_text(text);
    // A secret that spans lines (a PEM block) is found only on the whole text: when the whole-text
    // redaction differs from redacting each line alone, report it too, whatever else was found.
    let per_line: String = text
        .split_inclusive('\n')
        .map(goat2_secret_redaction::redact_text)
        .collect();
    if secrets_out != per_line {
        findings.insert(
            0,
            RedactionFinding {
                line: 0,
                kind: FindingKind::Secret,
            },
        );
    }
    let published_text = LOCAL_PATH
        .replace_all(&secrets_out, LOCAL_PATH_REPLACEMENT)
        .into_owned();
    let source_sha256 = sha256_hex(text.as_bytes());
    let published_sha256 = sha256_hex(published_text.as_bytes());
    let review_doc = serde_json::json!({
        "source": source_sha256,
        "findings": findings,
        "published": published_sha256,
    });
    let review_sha256 = sha256_hex(review_doc.to_string().as_bytes());
    RedactionScan {
        source_sha256,
        findings,
        published_text,
        published_sha256,
        review_sha256,
    }
}

/// One publish: the version to publish, its full text, the person's review and the lifetime.
pub struct PublishRequest<'a> {
    pub artifact: &'a ArtifactRecord,
    pub version: &'a ArtifactVersionRecord,
    pub text: &'a str,
    pub review: Option<&'a OwnerReview>,
    pub ttl_ms: u64,
}

/// Published snapshots on this machine: `<dir>/snapshots/<pub_id>/` and the published-scope
/// revocation list `<dir>/published-revocations.json`.
pub struct PublishedSnapshotStore {
    dir: PathBuf,
    signing: PublishSigningKey,
    revocations: RevocationStore,
    clock: Clock,
}

const MANIFEST: &str = "manifest.json";
const MANIFEST_MAC: &str = "manifest.hmac";
const CONTENT: &str = "content.txt";

fn io(_: std::io::Error) -> SnapshotError {
    refuse(Code::IoError, "the published snapshot could not be written")
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), SnapshotError> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(io)?;
    f.write_all(bytes).map_err(io)?;
    f.sync_all().map_err(io)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

impl PublishedSnapshotStore {
    /// Opens (creating on first use) the store in `dir`. The revocation list is created only
    /// together with a new store; a store whose list later goes missing refuses to serve.
    pub fn open(
        dir: &Path,
        signing: PublishSigningKey,
        clock: Clock,
    ) -> Result<Self, SnapshotError> {
        let snapshots = dir.join("snapshots");
        let fresh = !snapshots.exists();
        std::fs::create_dir_all(dir).map_err(io)?;
        // The list is made with the store, before its snapshots folder exists, and never after.
        let revocations = RevocationStore::open(dir, RevocationScope::Published, fresh)?;
        std::fs::create_dir_all(&snapshots).map_err(io)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            signing,
            revocations,
            clock,
        })
    }

    fn folder(&self, id: &PublishedSnapshotId) -> PathBuf {
        self.dir.join("snapshots").join(id.as_str())
    }

    /// Creates one immutable published snapshot. Refuses, writing nothing, when the text does not
    /// match the version, the artifact declares `ai`, the lifetime is out of range, or the person
    /// has not approved this exact scan.
    pub fn create(
        &self,
        req: PublishRequest<'_>,
    ) -> Result<PublishedSnapshotRecord, SnapshotError> {
        if req.version.artifact_id != req.artifact.artifact_id {
            return Err(refuse(
                Code::InvalidRequest,
                "the version belongs to another artifact",
            ));
        }
        if sha256_hex(req.text.as_bytes()) != req.version.content_sha256 {
            return Err(refuse(
                Code::IntegrityFailed,
                "the text does not match this version",
            ));
        }
        if req.artifact.capabilities.ai {
            return Err(refuse(
                Code::CapabilityNotPublishable,
                "an artifact that asks for AI cannot be published",
            ));
        }
        if req.ttl_ms == 0 || req.ttl_ms > ARTIFACT_PUBLISH_MAX_TTL_MS {
            return Err(refuse(
                Code::InvalidRequest,
                "a published snapshot lives 1 ms to 90 days",
            ));
        }
        let scan = scan(req.text);
        let reviewed = req
            .review
            .is_some_and(|r| r.review_sha256 == scan.review_sha256);
        if !reviewed {
            return Err(refuse(
                Code::RedactionReviewRequired,
                "review the redaction of this version before publishing",
            ));
        }
        let now = (self.clock)();
        let snapshot_id = PublishedSnapshotId::new(format!(
            "{}{}",
            PublishedSnapshotId::PREFIX,
            random_hex_128()?
        ));
        let record = PublishedSnapshotRecord {
            snapshot_id: snapshot_id.clone(),
            artifact_id: req.artifact.artifact_id.clone(),
            version: req.version.version,
            version_id: req.version.version_id.clone(),
            kind: req.artifact.kind.clone(),
            title: req.artifact.title.clone(),
            source_content_sha256: scan.source_sha256.clone(),
            published_content_sha256: scan.published_sha256.clone(),
            review_sha256: scan.review_sha256.clone(),
            redactions: u32::try_from(scan.findings.len()).unwrap_or(u32::MAX),
            transport: ArtifactSnapshotTransport::TlsNotE2ee,
            created_at_ms: now,
            expires_at_ms: now.saturating_add(req.ttl_ms),
        };
        let manifest =
            serde_json::to_vec_pretty(&record).map_err(|_| refuse(Code::IoError, "encode"))?;
        let mac = ring::hmac::sign(&self.signing.hmac_key(), &manifest);
        let target = self.folder(&snapshot_id);
        if target.exists() {
            return Err(refuse(
                Code::AlreadyExists,
                "a snapshot with this id exists",
            ));
        }
        let staging = self
            .dir
            .join("snapshots")
            .join(format!(".staging-{}", snapshot_id.as_str()));
        std::fs::create_dir(&staging).map_err(io)?;
        let written = (|| {
            write_synced(&staging.join(CONTENT), scan.published_text.as_bytes())?;
            write_synced(&staging.join(MANIFEST), &manifest)?;
            write_synced(&staging.join(MANIFEST_MAC), hex(mac.as_ref()).as_bytes())?;
            std::fs::rename(&staging, &target).map_err(io)
        })();
        if written.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        written?;
        Ok(record)
    }

    /// The record and published text of a live snapshot. Order: revocation (fail closed), the
    /// manifest's HMAC, expiry, then the content hash.
    pub fn serve(
        &self,
        id: &PublishedSnapshotId,
    ) -> Result<(PublishedSnapshotRecord, String), SnapshotError> {
        if !id.is_well_formed() {
            return Err(refuse(Code::NotFound, "no such snapshot"));
        }
        self.revocations.require_live(id.as_str(), 0)?;
        let folder = self.folder(id);
        let manifest = std::fs::read(folder.join(MANIFEST))
            .map_err(|_| refuse(Code::NotFound, "no such snapshot"))?;
        let mac = std::fs::read_to_string(folder.join(MANIFEST_MAC))
            .ok()
            .and_then(|t| unhex(&t))
            .ok_or_else(|| {
                refuse(
                    Code::IntegrityFailed,
                    "the snapshot manifest is not authentic",
                )
            })?;
        ring::hmac::verify(&self.signing.hmac_key(), &manifest, &mac).map_err(|_| {
            refuse(
                Code::IntegrityFailed,
                "the snapshot manifest is not authentic",
            )
        })?;
        let record: PublishedSnapshotRecord = serde_json::from_slice(&manifest).map_err(|_| {
            refuse(
                Code::IntegrityFailed,
                "the snapshot manifest is not readable",
            )
        })?;
        if &record.snapshot_id != id {
            return Err(refuse(
                Code::IntegrityFailed,
                "the snapshot manifest names another id",
            ));
        }
        if (self.clock)() >= record.expires_at_ms {
            return Err(refuse(Code::Expired, "this snapshot expired"));
        }
        let text = std::fs::read_to_string(folder.join(CONTENT))
            .map_err(|_| refuse(Code::IntegrityFailed, "the snapshot text is missing"))?;
        if sha256_hex(text.as_bytes()) != record.published_content_sha256 {
            return Err(refuse(
                Code::IntegrityFailed,
                "the snapshot text was changed",
            ));
        }
        Ok((record, text))
    }

    /// Revokes a snapshot for good, then deletes its copy. The revocation is written first, so a
    /// copy that fails to delete is still never served; a list that cannot be read refuses the
    /// revoke and changes nothing.
    pub fn revoke(&self, id: &PublishedSnapshotId) -> Result<(), SnapshotError> {
        if !id.is_well_formed() {
            return Err(refuse(Code::NotFound, "no such snapshot"));
        }
        self.revocations.revoke(id.as_str(), (self.clock)())?;
        let _ = std::fs::remove_dir_all(self.folder(id));
        Ok(())
    }

    pub fn revocations(&self) -> &RevocationStore {
        &self.revocations
    }
}

/// Where publishes upload, set by `GOAT2_ARTIFACTS_PUBLISH_ENDPOINT` (an `https` URL). Unset by
/// default: then [PublishGate::target] refuses with `publish_not_configured` and nothing leaves
/// the machine.
pub const PUBLISH_ENDPOINT_ENV: &str = "GOAT2_ARTIFACTS_PUBLISH_ENDPOINT";

/// A configured publish endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishEndpoint {
    url: url::Url,
}

impl PublishEndpoint {
    pub fn url(&self) -> &url::Url {
        &self.url
    }
}

/// The publish switch: an endpoint or none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublishGate {
    endpoint: Option<PublishEndpoint>,
}

impl PublishGate {
    /// From a setting value: empty or absent is off; anything else must be an `https` URL with no
    /// credentials in it.
    pub fn from_setting(value: Option<&str>) -> Result<Self, SnapshotError> {
        let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
            return Ok(Self::default());
        };
        let bad = || {
            refuse(
                Code::InvalidRequest,
                "the publish endpoint must be an https URL without credentials",
            )
        };
        let url = url::Url::parse(raw).map_err(|_| bad())?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(bad());
        }
        Ok(Self {
            endpoint: Some(PublishEndpoint { url }),
        })
    }

    /// From [PUBLISH_ENDPOINT_ENV].
    pub fn from_env() -> Result<Self, SnapshotError> {
        Self::from_setting(std::env::var(PUBLISH_ENDPOINT_ENV).ok().as_deref())
    }

    pub fn is_configured(&self) -> bool {
        self.endpoint.is_some()
    }

    /// The endpoint an upload goes to, or `publish_not_configured`.
    pub fn target(&self) -> Result<&PublishEndpoint, SnapshotError> {
        self.endpoint.as_ref().ok_or_else(|| {
            refuse(
                Code::PublishNotConfigured,
                "publishing is not set up on this machine",
            )
        })
    }
}
