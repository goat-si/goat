//! Project secrets on the machine that starts a process (P15-PR5): validating a project's
//! [ProjectSecrets], reading them when a process starts ([resolve_project_env]), and the per-host
//! readiness check ([check_project_secrets]).
//!
//! Values exist only in memory: read into zeroizing [SecretValue]s, handed to the child through its
//! environment, and registered as live values with `goat2-secret-redaction` ([LiveSecrets]) while
//! the child runs, so no text GOAT stores holds them. Nothing here writes a file. Results and failures
//! carry the key, the source and a redacted reason, never a value.

use goat2_contracts::{MAX_PROJECT_SECRETS, ProjectSecrets, SecretReference};
use serde::Serialize;

use super::aws_secrets_manager::{is_aws_profile, parse_aws_reference};
use super::host_reader::SecretSource;
use super::one_password::{
    is_account, is_one_password_reference, is_vault_name, with_default_vault,
};
use super::read_options::{ReadBudget, ReadFailure, ReadOptions, read_reference_with};
use super::requests::{ReferenceReader, SecretValue};

/// The provider name project references are read under (no configured provider applies: the
/// project's own options do).
pub const PROJECT_SECRET_PROVIDER: &str = "project";

/// A variable name a project secret may set: a letter or `_` first, then letters, digits and `_`
/// (at most 128), and none the host sets for itself.
pub fn is_secret_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    key.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !goat2_engine_api::process::is_host_runtime_env_key(key)
        && !key.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
        // A name shaped like a credential is a value pasted into the wrong field.
        && goat2_secret_redaction::redact_text(key) == key
}

/// Why a project's secrets cannot be stored as given (a person-readable sentence).
pub fn validate_project_secrets(secrets: &ProjectSecrets) -> Result<(), String> {
    if secrets.env.len() > MAX_PROJECT_SECRETS {
        return Err(format!(
            "A project has at most {MAX_PROJECT_SECRETS} secrets."
        ));
    }
    if let Some(profile) = &secrets.aws_profile
        && !is_aws_profile(profile)
    {
        return Err("The AWS profile name is not valid.".to_owned());
    }
    if let Some(account) = &secrets.one_password_account
        && !is_account(account)
    {
        return Err("The 1Password account name is not valid.".to_owned());
    }
    if let Some(vault) = &secrets.one_password_vault
        && !is_vault_name(vault)
    {
        return Err("The 1Password vault name is not valid.".to_owned());
    }
    let mut keys = std::collections::HashSet::new();
    for (index, binding) in secrets.env.iter().enumerate() {
        if !is_secret_env_key(&binding.key) {
            // The name itself is not repeated: a value pasted into it would come back in the error.
            return Err(format!(
                "Secret {} has a variable name that cannot be used: use letters, digits and _, a letter or _ first (at most 128), and none of GOAT's own.",
                index + 1
            ));
        }
        // Windows reads variable names without case.
        if !keys.insert(binding.key.to_ascii_uppercase()) {
            return Err(format!("The secret {} is listed twice.", binding.key));
        }
        validate_reference(&binding.reference, secrets.one_password_vault.as_deref())
            .map_err(|failure| format!("The secret {}: {failure}", binding.key))?;
    }
    Ok(())
}

/// A reference a binding may hold: `op://` (with the default vault applied) or `aws://`.
fn validate_reference(reference: &str, vault: Option<&str>) -> Result<(), ReadFailure> {
    match SecretSource::of(reference) {
        SecretSource::OnePassword => {
            let path = with_default_vault(reference, vault)?;
            if is_one_password_reference(&path) {
                Ok(())
            } else {
                Err(ReadFailure::invalid_reference(
                    "The reference is not a valid op:// path (op://<vault>/<item>/<field>, or op://<item>/<field> with a default vault).",
                ))
            }
        }
        SecretSource::AwsSecretsManager => parse_aws_reference(reference).map(|_| ()),
        SecretSource::Unknown => Err(ReadFailure::invalid_reference(
            "A reference starts with op:// (1Password) or aws:// (AWS Secrets Manager).",
        )),
    }
}

/// The options a project's references read with.
pub fn read_options(secrets: &ProjectSecrets, budget: ReadBudget) -> ReadOptions {
    ReadOptions {
        budget,
        aws_profile: secrets.aws_profile.clone(),
        one_password_account: secrets.one_password_account.clone(),
        one_password_vault: secrets.one_password_vault.clone(),
    }
}

/// Whether a secret could be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretCheckStatus {
    Ready,
    Failed,
}

/// One secret's readiness on this machine. Never the value: the key, where it is read from, and for
/// a failure a redacted reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSecretCheck {
    pub key: String,
    pub source: SecretSource,
    pub status: SecretCheckStatus,
    pub error_redacted: Option<String>,
}

/// The secrets of a starting process, in memory only. `Debug` shows the keys.
#[derive(Default)]
pub struct ProjectSecretEnv {
    vars: Vec<(String, SecretValue)>,
}

impl std::fmt::Debug for ProjectSecretEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectSecretEnv")
            .field("keys", &self.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl ProjectSecretEnv {
    pub fn is_empty(&self) -> bool {
        self.vars.is_empty()
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.vars.iter().map(|(key, _)| key.as_str())
    }

    /// Each variable and its value, for the child's environment.
    pub fn vars(&self) -> impl Iterator<Item = (&str, &str)> {
        self.vars
            .iter()
            .map(|(key, value)| (key.as_str(), value.expose()))
    }

    /// Registers every value with `goat2-secret-redaction` until the returned guard drops: keep it
    /// as long as the child that got them runs. A value's trimmed form and each of its lines are
    /// registered too, as output is often redacted a line at a time (a PEM key, a JSON blob).
    pub fn register_live(&self) -> LiveSecrets {
        let mut registered = Vec::new();
        for (_, value) in &self.vars {
            let value = value.expose();
            let mut parts = vec![value, value.trim()];
            parts.extend(value.lines().flat_map(|line| [line, line.trim()]));
            parts.sort_unstable();
            parts.dedup();
            registered.extend(
                parts
                    .into_iter()
                    .filter_map(goat2_secret_redaction::register_live_secret),
            );
        }
        LiveSecrets(registered)
    }
}

/// Live-value registrations of a running child's secrets; dropping it unregisters them.
#[derive(Debug, Default)]
pub struct LiveSecrets(Vec<goat2_secret_redaction::LiveSecret>);

impl LiveSecrets {
    /// How many values are registered (values under four bytes are not).
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A process cannot start: some of its secrets could not be read on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSecretsNotReady {
    pub failures: Vec<ProjectSecretCheck>,
}

impl std::fmt::Display for ProjectSecretsNotReady {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Project secrets are not ready on this machine: ")?;
        for (i, failure) in self.failures.iter().enumerate() {
            if i > 0 {
                f.write_str("; ")?;
            }
            write!(
                f,
                "{} ({})",
                failure.key,
                failure.error_redacted.as_deref().unwrap_or("not read")
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for ProjectSecretsNotReady {}

/// Reads every binding at once under `budget`; one result per binding, in order.
async fn read_all(
    reader: &dyn ReferenceReader,
    secrets: &ProjectSecrets,
    budget: ReadBudget,
) -> Vec<Result<SecretValue, ReadFailure>> {
    let options = read_options(secrets, budget);
    let reads = secrets.env.iter().map(|binding| {
        let options = &options;
        async move {
            let reference = SecretReference {
                provider: PROJECT_SECRET_PROVIDER.to_owned(),
                reference: binding.reference.clone(),
            };
            validate_reference(&binding.reference, options.one_password_vault.as_deref())?;
            // Checked again here: a row edited outside GOAT must not set one of GOAT's variables.
            if !is_secret_env_key(&binding.key) {
                return Err(ReadFailure::invalid_reference(
                    "The variable name cannot be used for a secret.",
                ));
            }
            read_reference_with(reader, &reference, options).await
        }
    });
    futures_util::future::join_all(reads).await
}

/// Results without values: each failure's reason loses every value the other reads returned.
fn checks(
    secrets: &ProjectSecrets,
    results: &[Result<SecretValue, ReadFailure>],
) -> Vec<ProjectSecretCheck> {
    let values: Vec<&str> = results
        .iter()
        .filter_map(|result| result.as_ref().ok().map(SecretValue::expose))
        .collect();
    secrets
        .env
        .iter()
        .zip(results)
        .map(|(binding, result)| ProjectSecretCheck {
            key: binding.key.clone(),
            source: SecretSource::of(&binding.reference),
            status: match result {
                Ok(_) => SecretCheckStatus::Ready,
                Err(_) => SecretCheckStatus::Failed,
            },
            error_redacted: result.as_ref().err().map(|failure| {
                failure
                    .clone()
                    .without_values(values.iter().copied())
                    .message
            }),
        })
        .collect()
}

/// The secrets of a process starting now: every binding read at once within
/// [super::read_options::PROCESS_START_BUDGET]
/// (1Password may answer from its 60 s cache). Any failure refuses the start, naming each key that
/// failed and why; no value is returned then. No bindings, no reads.
pub async fn resolve_project_env(
    reader: &dyn ReferenceReader,
    secrets: &ProjectSecrets,
) -> Result<ProjectSecretEnv, ProjectSecretsNotReady> {
    if secrets.env.is_empty() {
        return Ok(ProjectSecretEnv::default());
    }
    let results = read_all(reader, secrets, ReadBudget::ProcessStart).await;
    if results.iter().any(Result::is_err) {
        let failures = checks(secrets, &results)
            .into_iter()
            .filter(|check| check.status == SecretCheckStatus::Failed)
            .collect();
        return Err(ProjectSecretsNotReady { failures });
    }
    Ok(ProjectSecretEnv {
        vars: secrets
            .env
            .iter()
            .zip(results)
            .filter_map(|(binding, result)| result.ok().map(|value| (binding.key.clone(), value)))
            .collect(),
    })
}

/// Whether each of a project's secrets can be read on this machine now. Clears the reader's cached
/// values first and reads fresh, with the interactive budget (a person asked, and 1Password may ask
/// them to unlock). Values are dropped (zeroized) before this returns; only keys, sources, statuses
/// and redacted reasons come back.
pub async fn check_project_secrets(
    reader: &dyn ReferenceReader,
    secrets: &ProjectSecrets,
) -> Vec<ProjectSecretCheck> {
    reader.forget_cached_values();
    let results = read_all(reader, secrets, ReadBudget::Interactive).await;
    checks(secrets, &results)
}

#[cfg(test)]
#[path = "project_env_tests.rs"]
mod tests;
