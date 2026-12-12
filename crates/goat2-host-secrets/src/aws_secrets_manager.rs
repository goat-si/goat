//! AWS Secrets Manager references (P15-PR5): `aws://<region>/<secret-id>[#<json-key>]`, read with the
//! local AWS CLI (`aws secretsmanager get-secret-value`) and whatever credentials it already has on
//! this machine (a profile, SSO, an instance role). GOAT stores no AWS keys.
//!
//! Every part of a reference is checked before a process starts: the region and secret id can only
//! ever be the value of their own `--flag=value` argument, and there is no shell. A read takes the
//! process-wide read gate, is killed after [AWS_READ_TIMEOUT], refuses more than [MAX_OUTPUT_BYTES]
//! of output, and fails with a value-free [ReadFailure] (the CLI's own error line, redacted).
//! `SecretString` and the optional JSON key are picked out of the answer without keeping its other
//! fields; binary secrets are refused. The answer's bytes and every value GOAT keeps are zeroized when
//! dropped; a JSON string with escapes is unescaped in `serde_json`'s own scratch buffer, which is
//! outside GOAT's control.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::SecretReference;
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, Visitor};

use super::one_password::{Contained, read_provider_entries};
use super::read_options::{GatedReader, ReadFailure, ReadFailureCode, ReadOptions, sealed};
use super::requests::{ReadAdmission, ReferenceReader, SecretValue, shared_admission};

/// The CLI is killed after this, for every read (a process start waits for it).
pub const AWS_READ_TIMEOUT: Duration = Duration::from_millis(3_500);
/// More output than this is refused (the CLI's JSON answer, the secret inside it).
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
/// The scheme of an AWS Secrets Manager reference.
pub const AWS_REFERENCE_PREFIX: &str = "aws://";
/// The provider name that reads with the CLI's default credentials when no provider of kind
/// `aws_secrets_manager` is configured under it.
pub const DEFAULT_AWS_PROVIDER: &str = "aws";
const TOOL: &str = "The AWS CLI (aws)";
/// Environment the CLI runs with: no pager, no interactive prompt (stdin is closed).
const CLI_ENV: [(&str, &str); 2] = [("AWS_PAGER", ""), ("AWS_CLI_AUTO_PROMPT", "off")];

fn lowercase_word(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase())
}

/// `us-east-1`, `us-gov-west-1`: two letters, one or more lowercase words, one or two digits.
fn is_region(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    let [first, words @ .., last] = parts.as_slice() else {
        return false;
    };
    first.len() == 2
        && lowercase_word(first)
        && !words.is_empty()
        && words.iter().all(|word| lowercase_word(word))
        && (1..=2).contains(&last.len())
        && last.bytes().all(|b| b.is_ascii_digit())
}

/// A secret name: 1-512 of letters, digits and `/_+=.@-`, never a leading `-`.
fn is_secret_name(value: &str) -> bool {
    (1..=512).contains(&value.len())
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_+=.@-".contains(&b))
}

/// A secret name, or a Secrets Manager ARN
/// (`arn:aws[-<word>]*:secretsmanager:<region>:<12 digits>:secret:<name>`).
fn is_secret_id(value: &str) -> bool {
    let Some(arn) = value.strip_prefix("arn:") else {
        return is_secret_name(value);
    };
    let parts: Vec<&str> = arn.splitn(6, ':').collect();
    let [partition, service, region, account, kind, name] = parts.as_slice() else {
        return false;
    };
    let mut partition = partition.split('-');
    partition.next() == Some("aws")
        && partition.all(lowercase_word)
        && *service == "secretsmanager"
        && !region.is_empty()
        && region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && account.len() == 12
        && account.bytes().all(|b| b.is_ascii_digit())
        && *kind == "secret"
        && is_secret_name(name)
}

/// A JSON key after `#`: 1-128 of letters, digits and `_.@+=:/-`.
fn is_json_key(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.@+=:/-".contains(&b))
}

/// A parsed `aws://` reference. `Debug` shows the region only.
#[derive(Clone, PartialEq, Eq)]
pub struct AwsReference {
    pub region: String,
    pub secret_id: String,
    pub json_key: Option<String>,
}

impl fmt::Debug for AwsReference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AwsReference({}, <redacted>)", self.region)
    }
}

fn invalid(message: &str) -> ReadFailure {
    ReadFailure::invalid_reference(message)
}

/// Parses `aws://<region>/<secret-id>[#<json-key>]`. Anything that could reach the CLI as an option
/// or a second argument (whitespace, a leading `-`, other characters) is refused here.
pub fn parse_aws_reference(value: &str) -> Result<AwsReference, ReadFailure> {
    let rest = value
        .strip_prefix(AWS_REFERENCE_PREFIX)
        .ok_or_else(|| invalid("An AWS reference starts with aws://."))?;
    if value.len() > 1024 {
        return Err(invalid("The AWS reference is longer than 1024 characters."));
    }
    let (path, json_key) = match rest.split_once('#') {
        Some((path, key)) => (path, Some(key)),
        None => (rest, None),
    };
    let (region, secret_id) = path
        .split_once('/')
        .ok_or_else(|| invalid("An AWS reference is aws://<region>/<secret-id>."))?;
    if !is_region(region) {
        return Err(invalid(
            "The AWS region is not valid (for example us-east-1).",
        ));
    }
    if !is_secret_id(secret_id) {
        return Err(invalid(
            "The AWS secret id may hold letters, digits and /_+=.@- (or be a Secrets Manager ARN).",
        ));
    }
    if let Some(key) = json_key
        && !is_json_key(key)
    {
        return Err(invalid(
            "The JSON key after # may hold letters, digits and _.@+=:/- (at most 128).",
        ));
    }
    Ok(AwsReference {
        region: region.to_owned(),
        secret_id: secret_id.to_owned(),
        json_key: json_key.map(str::to_owned),
    })
}

/// Whether `value` is a well-formed `aws://` reference.
pub fn is_aws_reference(value: &str) -> bool {
    parse_aws_reference(value).is_ok()
}

/// An AWS CLI profile name that can only ever be the value of `--profile`.
pub fn is_aws_profile(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// The CLI's arguments for `reference`: one `--flag=value` per part, so no part can become an option.
pub fn aws_cli_args(reference: &AwsReference, profile: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "secretsmanager".to_owned(),
        "get-secret-value".to_owned(),
        format!("--region={}", reference.region),
        format!("--secret-id={}", reference.secret_id),
        "--output=json".to_owned(),
    ];
    if let Some(profile) = profile {
        args.push(format!("--profile={profile}"));
    }
    args
}

/// Loads AWS providers from `<data_dir>/secret-providers.json`: entries of kind
/// `aws_secrets_manager`, each with an optional `config.profile`. An entry with an invalid profile is
/// skipped.
pub fn load_profiles_from_data_dir(data_dir: &Path) -> HashMap<String, Option<String>> {
    #[derive(serde::Deserialize)]
    struct Config {
        #[serde(default)]
        profile: Option<String>,
    }
    let mut profiles = HashMap::new();
    for (slug, entry) in read_provider_entries(data_dir) {
        if entry.kind != "aws_secrets_manager" || !super::one_password::is_provider_slug(&slug) {
            continue;
        }
        let profile = match entry.config {
            None => None,
            Some(config) => match serde_json::from_value::<Config>(config) {
                Ok(config) => config.profile,
                Err(_) => continue,
            },
        };
        if profile.as_deref().is_some_and(|p| !is_aws_profile(p)) {
            continue;
        }
        profiles.insert(slug, profile);
    }
    profiles
}

/// Reads `aws://` references with the AWS CLI. Each provider name maps to an optional profile; the
/// provider [DEFAULT_AWS_PROVIDER] reads with the CLI's default credentials unless configured.
pub struct AwsSecretsManagerReader {
    profiles: HashMap<String, Option<String>>,
    program: String,
    /// Arguments before the CLI's own (tests run a fake CLI as `sh <script>`).
    program_args: Vec<String>,
    timeout: Duration,
    admission: Arc<ReadAdmission>,
}

impl fmt::Debug for AwsSecretsManagerReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AwsSecretsManagerReader")
            .finish_non_exhaustive()
    }
}

impl AwsSecretsManagerReader {
    /// `profiles`: provider name -> profile (`None`: the CLI's default credentials).
    pub fn new(profiles: HashMap<String, Option<String>>) -> Self {
        Self::with_program(profiles, "aws")
    }

    pub fn from_data_dir(data_dir: &Path) -> Self {
        Self::new(load_profiles_from_data_dir(data_dir))
    }

    /// [Self::new] running another program (tests use a fake `aws`).
    pub fn with_program(profiles: HashMap<String, Option<String>>, program: &str) -> Self {
        Self {
            profiles,
            program: program.to_owned(),
            program_args: Vec::new(),
            timeout: AWS_READ_TIMEOUT,
            admission: shared_admission(),
        }
    }

    /// A fake CLI run as `sh <script>`: the script is read, never executed, so a test thread forking
    /// while it was written cannot make the start fail with "text file busy".
    #[cfg(all(test, unix))]
    pub(crate) fn with_script(profiles: HashMap<String, Option<String>>, script: &Path) -> Self {
        let mut reader = Self::with_program(profiles, "sh");
        reader.program_args = vec![script.display().to_string()];
        reader
    }

    /// The deadline each read runs under ([AWS_READ_TIMEOUT]).
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    #[cfg(all(test, unix))]
    fn with_admission(mut self, admission: Arc<ReadAdmission>) -> Self {
        self.admission = admission;
        self
    }

    /// The profile a provider reads with; `Err` when the provider is neither configured nor the
    /// default one (unknown providers fail closed, like 1Password's).
    fn provider_profile(&self, provider: &str) -> Result<Option<String>, ReadFailure> {
        match self.profiles.get(provider) {
            Some(profile) => Ok(profile.clone()),
            None if provider == DEFAULT_AWS_PROVIDER => Ok(None),
            None => Err(ReadFailure::new(
                ReadFailureCode::NotConfigured,
                "No AWS Secrets Manager provider of that name is configured on this machine.",
            )),
        }
    }

    /// One read without the gate.
    async fn read_unadmitted(
        &self,
        reference: &str,
        profile: Option<&str>,
    ) -> Result<SecretValue, ReadFailure> {
        let parsed = parse_aws_reference(reference)?;
        if profile.is_some_and(|profile| !is_aws_profile(profile)) {
            return Err(invalid("The AWS profile name is not valid."));
        }
        let mut args = self.program_args.clone();
        args.extend(aws_cli_args(&parsed, profile));
        let output = Contained::spawn_with(&self.program, &args, &CLI_ENV, true)
            .map_err(|failure| failure.into_read_failure(TOOL, self.timeout))?
            .finish_capturing(self.timeout, MAX_OUTPUT_BYTES)
            .await
            .map_err(|failure| failure.into_read_failure(TOOL, self.timeout))?;
        let output = Zeroed(output);
        let text = secret_string(&output.0)?;
        let value = match parsed.json_key.as_deref() {
            None => text,
            Some(key) => json_field(text.expose(), key)?,
        };
        if value.expose().trim().is_empty() {
            return Err(ReadFailure::new(
                ReadFailureCode::EmptyValue,
                "The secret is empty.",
            ));
        }
        Ok(value)
    }
}

/// Bytes zeroed when dropped (the CLI's answer holds the secret).
struct Zeroed(Vec<u8>);

impl Drop for Zeroed {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
    }
}

/// `SecretString` of the CLI's JSON answer.
fn secret_string(answer: &[u8]) -> Result<SecretValue, ReadFailure> {
    let mut reader = serde_json::Deserializer::from_slice(answer);
    let found = FieldSeed("SecretString")
        .deserialize(&mut reader)
        .map_err(|_| {
            ReadFailure::new(ReadFailureCode::NotText, "The AWS CLI answer is not JSON.")
        })?;
    match found {
        Field::Text(value) => Ok(value),
        Field::Missing => Err(ReadFailure::new(
            ReadFailureCode::NotText,
            "The secret has no text value (binary secrets are not supported).",
        )),
        Field::NotText => Err(ReadFailure::new(
            ReadFailureCode::NotText,
            "The secret's value is not text.",
        )),
    }
}

/// The JSON key `key` of a secret stored as a JSON object.
fn json_field(secret: &str, key: &str) -> Result<SecretValue, ReadFailure> {
    let mut reader = serde_json::Deserializer::from_str(secret);
    let found = FieldSeed(key).deserialize(&mut reader).map_err(|_| {
        ReadFailure::new(
            ReadFailureCode::KeyMissing,
            "The secret is not a JSON object, so the key after # cannot be read.",
        )
    })?;
    match found {
        Field::Text(value) => Ok(value),
        Field::Missing => Err(ReadFailure::new(
            ReadFailureCode::KeyMissing,
            "The secret's JSON has no value under the key after #.",
        )),
        Field::NotText => Err(ReadFailure::new(
            ReadFailureCode::NotText,
            "The value under the key after # is not text, a number or true/false.",
        )),
    }
}

enum Field {
    Missing,
    Text(SecretValue),
    NotText,
}

/// Finds one key of a JSON object; every other value is skipped without being kept. A key given
/// twice is refused.
struct FieldSeed<'a>(&'a str);

impl<'de> DeserializeSeed<'de> for FieldSeed<'_> {
    type Value = Field;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Field, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for FieldSeed<'_> {
    type Value = Field;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Field, A::Error> {
        let mut found = Field::Missing;
        let mut seen = false;
        while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
            if key == self.0 {
                if seen {
                    return Err(serde::de::Error::custom("duplicate key"));
                }
                seen = true;
                found = map.next_value_seed(TextSeed)?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(found)
    }
}

/// A JSON string, number or boolean as text; anything else is [Field::NotText] (and skipped).
struct TextSeed;

impl<'de> DeserializeSeed<'de> for TextSeed {
    type Value = Field;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Field, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for TextSeed {
    type Value = Field;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Field, E> {
        Ok(Field::Text(SecretValue::new(v)))
    }

    fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Field, E> {
        Ok(Field::Text(SecretValue::new(v)))
    }

    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Field, E> {
        Ok(Field::Text(SecretValue::new(v.to_string())))
    }

    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Field, E> {
        Ok(Field::Text(SecretValue::new(v.to_string())))
    }

    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Field, E> {
        Ok(Field::Text(SecretValue::new(v.to_string())))
    }

    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Field, E> {
        Ok(Field::Text(SecretValue::new(v.to_string())))
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Field, E> {
        Ok(Field::NotText)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Field, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Field::NotText)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Field, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Field::NotText)
    }
}

/// The ungated read, handed to the gate.
struct Unadmitted<'a>(&'a AwsSecretsManagerReader);

#[async_trait]
impl ReferenceReader for Unadmitted<'_> {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        let profile = self
            .0
            .provider_profile(&reference.provider)
            .map_err(|_| ())?;
        (self
            .0
            .read_unadmitted(&reference.reference, profile.as_deref()))
        .await
        .map_err(|_| ())
    }
}

#[async_trait]
impl ReferenceReader for AwsSecretsManagerReader {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        self.admission.read(&Unadmitted(self), reference).await
    }

    /// The options' profile wins; otherwise the provider's, if it names one.
    async fn read_with(
        &self,
        reference: &SecretReference,
        options: &ReadOptions,
    ) -> Result<SecretValue, ReadFailure> {
        let profile = match options.aws_profile.clone() {
            Some(profile) => Some(profile),
            None => self.provider_profile(&reference.provider).ok().flatten(),
        };
        let _permit = self
            .admission
            .enter()
            .await
            .map_err(|()| ReadFailure::busy())?;
        self.read_unadmitted(&reference.reference, profile.as_deref())
            .await
    }

    fn admitted_reader(&self) -> Option<&dyn GatedReader> {
        Some(self)
    }
}

impl sealed::Sealed for AwsSecretsManagerReader {}
impl GatedReader for AwsSecretsManagerReader {}

#[cfg(test)]
#[path = "aws_secrets_manager_tests.rs"]
mod tests;
