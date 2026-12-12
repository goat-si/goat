//! The host's one reference reader (P15-PR5): `op://` references go to 1Password, `aws://` ones to
//! AWS Secrets Manager, by the reference's scheme. Both readers take the process-wide read gate inside
//! their own reads, so this one is gated too.

use std::path::Path;

use async_trait::async_trait;
use goat2_contracts::SecretReference;
use serde::Serialize;

use super::aws_secrets_manager::{AWS_REFERENCE_PREFIX, AwsSecretsManagerReader};
use super::one_password::OnePasswordReader;
use super::read_options::{GatedReader, ReadFailure, ReadFailureCode, ReadOptions, sealed};
use super::requests::{ReferenceReader, SecretValue};

/// Where a reference is read from, by its scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretSource {
    OnePassword,
    AwsSecretsManager,
    /// Neither scheme: never read.
    Unknown,
}

impl SecretSource {
    pub fn of(reference: &str) -> Self {
        if reference.starts_with("op://") {
            Self::OnePassword
        } else if reference.starts_with(AWS_REFERENCE_PREFIX) {
            Self::AwsSecretsManager
        } else {
            Self::Unknown
        }
    }
}

fn unsupported() -> ReadFailure {
    ReadFailure::new(
        ReadFailureCode::InvalidReference,
        "A reference starts with op:// (1Password) or aws:// (AWS Secrets Manager).",
    )
}

/// The reader the host opens with: 1Password and AWS Secrets Manager behind one [ReferenceReader].
#[derive(Debug)]
pub struct HostReferenceReader {
    one_password: OnePasswordReader,
    aws: AwsSecretsManagerReader,
}

impl HostReferenceReader {
    pub fn new(one_password: OnePasswordReader, aws: AwsSecretsManagerReader) -> Self {
        Self { one_password, aws }
    }

    /// Both readers configured from `<data_dir>/secret-providers.json`.
    pub fn from_data_dir(data_dir: &Path) -> Self {
        Self::new(
            OnePasswordReader::from_data_dir(data_dir),
            AwsSecretsManagerReader::from_data_dir(data_dir),
        )
    }
}

#[async_trait]
impl ReferenceReader for HostReferenceReader {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        match SecretSource::of(&reference.reference) {
            SecretSource::OnePassword => self.one_password.read(reference).await,
            SecretSource::AwsSecretsManager => self.aws.read(reference).await,
            SecretSource::Unknown => Err(()),
        }
    }

    async fn read_with(
        &self,
        reference: &SecretReference,
        options: &ReadOptions,
    ) -> Result<SecretValue, ReadFailure> {
        match SecretSource::of(&reference.reference) {
            SecretSource::OnePassword => self.one_password.read_with(reference, options).await,
            SecretSource::AwsSecretsManager => self.aws.read_with(reference, options).await,
            SecretSource::Unknown => Err(unsupported()),
        }
    }

    fn admitted_reader(&self) -> Option<&dyn GatedReader> {
        Some(self)
    }

    fn forget_cached_values(&self) {
        self.one_password.forget_cached_values();
    }
}

impl sealed::Sealed for HostReferenceReader {}
impl GatedReader for HostReferenceReader {}
