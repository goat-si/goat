//! Antigravity sign-in, credentials and launch environment.
//!
//! v1 `apps/server/src/provider/antigravityAuthSupport.ts` at 916b5ccc1b2: the sign-in URL the
//! runtime prints (:30-44, :556-626), stdout and stderr handling (:628-742), the sign-in-required
//! errors (:171-181), the credential source and environment (:65-159, :206-248), the instance
//! directories (:183-200), the browser suppression command (:58-63, :202-204, :382-396) and the
//! spawn arguments (:513-554). The person's skills and rules are linked into the profile by
//! [crate::agents::antigravity_user_files] when the profile knows the user's home (v1 :496-509).
//! The browser preflight runs a Node helper in v1 and is not carried.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::flavor::{StderrLine, StdoutLine};

mod login_files;
pub use login_files::{
    SyncSystemLoginError, clear_stale_override_auth_state, sync_system_login_file_into_profile,
};

/// v1 `ANTIGRAVITY_AUTH_STDOUT_PREFIX` (:30-31).
pub const ANTIGRAVITY_AUTH_STDOUT_PREFIX: &str =
    "Open the following link to authenticate the ACP server: ";
/// v1 `ANTIGRAVITY_AUTH_BROWSER_MARKER` (:32): what the browser helper prints on stderr.
pub const ANTIGRAVITY_AUTH_BROWSER_MARKER: &str = "__GOAT_ANTIGRAVITY_AUTH_URL__";
/// v1 `ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE` (:33-34).
pub const ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE: &str =
    "Sign in to Antigravity in Settings before you continue.";
/// v1 the transport error for an unparseable sign-in URL (:564-565).
pub const ANTIGRAVITY_INVALID_SIGN_IN_URL: &str =
    "Antigravity returned an invalid Google sign-in URL.";
/// v1 the harness-failure transport error (:711-716).
pub const ANTIGRAVITY_HARNESS_FAILURE_MESSAGE: &str =
    "Antigravity's local agent connection failed. Send a follow-up to resume with a fresh process.";
/// v1 `NATIVE_CLI_NO_BROWSER_PREFIX` (:171-172): the 1.5 CLI's `authenticate` error without a display.
pub const NATIVE_CLI_NO_BROWSER_PREFIX: &str = "No browser is available here";

const MAX_AUTHORIZATION_URL_LENGTH: usize = 16_384;
const fn max(a: usize, b: usize) -> usize {
    if a > b { a } else { b }
}
/// v1 `maxBrowserHelperLineLength` (:37-40).
const MAX_BROWSER_HELPER_LINE_LENGTH: usize = max(
    ANTIGRAVITY_AUTH_BROWSER_MARKER.len(),
    ANTIGRAVITY_AUTH_STDOUT_PREFIX.len(),
) + MAX_AUTHORIZATION_URL_LENGTH
    + 2;
/// v1 `ANTIGRAVITY_CODE_REDIRECT_URI` (:556-557).
const ANTIGRAVITY_CODE_REDIRECT_URI: &str = "https://antigravity.google/oauth-callback";

/// v1 `ANTIGRAVITY_HARNESS_FAILURE_LOG` (:694-696): glog records after which the harness's ACP
/// process can no longer run a turn.
static HARNESS_FAILURE_LOG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^[IWEF]\d{4} \d{2}:\d{2}:\d{2}\.\d+ +\d+ (?:local_connection\.py:\d+\] harness stderr: Agent run failed:|server\.py:\d+\] (?:Failed to rebuild agent for session |Agent connection lost for session ))",
    )
    .expect("harness failure pattern")
});
static LOOPBACK_REDIRECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^http://127\.0\.0\.1:[1-9][0-9]{0,4}/$").expect("loopback pattern")
});

/// v1 `/^[\w./~-]{1,2048}$/` (JavaScript `\w` is ASCII).
fn is_login_code(value: &str) -> bool {
    (1..=2048).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'~' | b'-'))
}

/// v1 `AntigravityAuthMethod` (contracts settings.ts:730-738).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AntigravityAuthMethod {
    #[default]
    OauthPersonal,
    OauthBusiness,
    GeminiApiKey,
    AgentPlatform,
}

impl AntigravityAuthMethod {
    /// The ACP auth method id (and `settings.json` `auth.type`).
    pub fn id(self) -> &'static str {
        match self {
            Self::OauthPersonal => "oauth-personal",
            Self::OauthBusiness => "oauth-business",
            Self::GeminiApiKey => "gemini-api-key",
            Self::AgentPlatform => "agent-platform",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [
            Self::OauthPersonal,
            Self::OauthBusiness,
            Self::GeminiApiKey,
            Self::AgentPlatform,
        ]
        .into_iter()
        .find(|method| method.id() == id)
    }

    /// v1 `antigravityAuthUsesBrowser` (:112-114).
    pub fn uses_browser(self) -> bool {
        matches!(self, Self::OauthPersonal | Self::OauthBusiness)
    }

    /// v1 `antigravityAuthLabel` (:116-127).
    pub fn label(self) -> &'static str {
        match self {
            Self::OauthPersonal => "Google account",
            Self::OauthBusiness => "Gemini Enterprise",
            Self::GeminiApiKey => "Gemini API key",
            Self::AgentPlatform => "Agent Platform",
        }
    }
}

/// Where `agy` reads and stores Google OAuth credentials for an Antigravity instance.
///
/// `SystemCli` lets the default instance share the user's system `agy` CLI login (OS keyring or
/// `~/.gemini/antigravity-cli/antigravity-oauth-token`) while keeping GOAT's transcripts and
/// session artifacts inside the instance profile. `IsolatedProfile` pins credentials to
/// `<profile>/antigravity-acp/antigravity-oauth-token` via `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`
/// so added accounts, non-Google auth modes, and managed harness runtimes stay isolated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AntigravityCredentialStorage {
    SystemCli,
    #[default]
    IsolatedProfile,
}

/// v1 `AntigravityAuthConfig` (:98-110). Never logged; the key only reaches the agent's environment.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AntigravityAuthConfig {
    pub auth_method: AntigravityAuthMethod,
    pub api_key: String,
    pub gcp_project: String,
    pub gcp_location: String,
    pub credential_storage: AntigravityCredentialStorage,
}

impl std::fmt::Debug for AntigravityAuthConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AntigravityAuthConfig")
            .field("auth_method", &self.auth_method)
            .field("api_key", &(!self.api_key.is_empty()).then_some("<set>"))
            .field("gcp_project", &self.gcp_project)
            .field("gcp_location", &self.gcp_location)
            .field("credential_storage", &self.credential_storage)
            .finish()
    }
}

impl AntigravityAuthConfig {
    /// Resolve the effective credential storage backend for an instance.
    /// Extra instances, non-Google auth methods, and managed harness runtimes always stay isolated.
    pub fn effective_storage(
        &self,
        is_default_instance: bool,
        is_cli: bool,
    ) -> AntigravityCredentialStorage {
        if is_default_instance
            && is_cli
            && self.auth_method.uses_browser()
            && self.credential_storage == AntigravityCredentialStorage::SystemCli
        {
            AntigravityCredentialStorage::SystemCli
        } else {
            AntigravityCredentialStorage::IsolatedProfile
        }
    }

    /// v1 `antigravityAuthConfigIssue` (:129-144).
    pub fn issue(&self) -> Option<&'static str> {
        let gcp = !self.gcp_project.is_empty() && !self.gcp_location.is_empty();
        match self.auth_method {
            AntigravityAuthMethod::OauthPersonal => None,
            AntigravityAuthMethod::OauthBusiness => (!gcp).then_some(
                "Gemini Enterprise needs a GCP project and location in the Antigravity provider settings.",
            ),
            AntigravityAuthMethod::GeminiApiKey => self
                .api_key
                .is_empty()
                .then_some("Enter a Gemini API key in the Antigravity provider settings."),
            AntigravityAuthMethod::AgentPlatform => (self.api_key.is_empty() && !gcp).then_some(
                "Agent Platform needs an API key, or a GCP project and location, in the Antigravity provider settings.",
            ),
        }
    }

    /// v1 `antigravityProfileSettings` (:146-159): `settings.json` names the method so a native
    /// logout clears only its credentials. Never holds a credential.
    pub fn profile_settings(&self) -> String {
        let mut settings = json!({"auth": {"type": self.auth_method.id()}});
        let mut gcp = serde_json::Map::new();
        if !self.gcp_project.is_empty() {
            gcp.insert("project".into(), json!(self.gcp_project));
        }
        if !self.gcp_location.is_empty() {
            gcp.insert("location".into(), json!(self.gcp_location));
        }
        if !gcp.is_empty() {
            settings["gcp"] = Value::Object(gcp);
        }
        format!("{settings}\n")
    }
}

/// v1 `AntigravityAuthorizationUrl` (:161-165).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationUrl {
    pub authorization_url: String,
    pub redirect_uri: String,
    pub state: String,
}

/// Which sign-in printed the URL: the ACP server (loopback redirect) or `agy acp --login` (code).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorizationUrlKind {
    Loopback,
    Code,
}

/// v1 `parseAntigravityAuthorizationUrl` (:559-598): only Google's OAuth page with one state, one
/// `response_type=code` and the expected redirect.
pub fn parse_authorization_url(
    authorization_url: &str,
    kind: AuthorizationUrlKind,
) -> Result<AuthorizationUrl, &'static str> {
    let invalid = Err(ANTIGRAVITY_INVALID_SIGN_IN_URL);
    if authorization_url.len() > MAX_AUTHORIZATION_URL_LENGTH
        || authorization_url.chars().any(char::is_whitespace)
    {
        return invalid;
    }
    let Ok(url) = url::Url::parse(authorization_url) else {
        return invalid;
    };
    let all = |name: &str| -> Vec<String> {
        url.query_pairs()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
            .collect()
    };
    let states = all("state");
    let redirects = all("redirect_uri");
    let response_types = all("response_type");
    let path = match kind {
        AuthorizationUrlKind::Loopback => "/o/oauth2/v2/auth",
        AuthorizationUrlKind::Code => "/o/oauth2/auth",
    };
    let (Some(state), Some(redirect_uri)) = (states.first(), redirects.first()) else {
        return invalid;
    };
    if url.origin().ascii_serialization() != "https://accounts.google.com"
        || url.path() != path
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some_and(|f| !f.is_empty())
        || states.len() != 1
        || redirects.len() != 1
        || response_types.len() != 1
        || response_types[0] != "code"
        || state.is_empty()
        || state.chars().count() > 512
        || state.chars().any(char::is_whitespace)
        || match kind {
            AuthorizationUrlKind::Loopback => !LOOPBACK_REDIRECT.is_match(redirect_uri),
            AuthorizationUrlKind::Code => redirect_uri != ANTIGRAVITY_CODE_REDIRECT_URI,
        }
    {
        return invalid;
    }
    if kind == AuthorizationUrlKind::Loopback {
        let Ok(redirect) = url::Url::parse(redirect_uri) else {
            return invalid;
        };
        if redirect.port().unwrap_or(0) < 1_024 {
            return invalid;
        }
    }
    Ok(AuthorizationUrl {
        authorization_url: authorization_url.to_owned(),
        redirect_uri: redirect_uri.clone(),
        state: state.clone(),
    })
}

/// v1 `antigravityLoginResponse` (:600-626): what `agy acp --login` reads after its link, the code
/// the Antigravity page shows or that page's URL for this sign-in; None for anything else.
pub fn login_response(pending: &AuthorizationUrl, response: &str) -> Option<String> {
    if response.contains(['\r', '\n']) {
        return None;
    }
    let value = response.trim();
    if is_login_code(value) {
        return Some(value.to_owned());
    }
    if value.len() > MAX_AUTHORIZATION_URL_LENGTH || value.chars().any(char::is_whitespace) {
        return None;
    }
    let url = url::Url::parse(value).ok()?;
    let page = format!("{}{}", url.origin().ascii_serialization(), url.path());
    let states: Vec<_> = url.query_pairs().filter(|(k, _)| k == "state").collect();
    let codes: Vec<_> = url.query_pairs().filter(|(k, _)| k == "code").collect();
    (page == pending.redirect_uri
        && url.username().is_empty()
        && url.password().is_none()
        && states.len() == 1
        && states[0].1 == pending.state
        && codes.len() == 1
        && !codes[0].1.is_empty())
    .then(|| value.to_owned())
}

/// v1 `makeAntigravityStdoutTransform` (:628-692): the ACP server's sign-in link becomes a sign-in
/// request; an invalid link ends the connection.
pub fn stdout_line(line: &str) -> StdoutLine {
    let Some(url) = line.strip_prefix(ANTIGRAVITY_AUTH_STDOUT_PREFIX) else {
        return StdoutLine::Json;
    };
    match parse_authorization_url(url, AuthorizationUrlKind::Loopback) {
        Ok(parsed) => StdoutLine::AuthUrl(parsed.authorization_url),
        Err(message) => StdoutLine::Fail(message.to_owned()),
    }
}

/// v1 `makeAntigravityStderrHandler` (:698-742): a harness failure fails the turn; a sign-in link
/// (printed, or caught by the browser helper) becomes a sign-in request; invalid links are ignored.
pub fn stderr_line(line: &str) -> StderrLine {
    let message = line.strip_suffix('\r').unwrap_or(line);
    if message.len() > MAX_BROWSER_HELPER_LINE_LENGTH {
        return StderrLine::Ignore;
    }
    if HARNESS_FAILURE_LOG.is_match(message) {
        return StderrLine::Fail(ANTIGRAVITY_HARNESS_FAILURE_MESSAGE.to_owned());
    }
    let url = if let Some(url) = message.strip_prefix(ANTIGRAVITY_AUTH_STDOUT_PREFIX) {
        Some(url.to_owned())
    } else if let Some(encoded) = message.strip_prefix(ANTIGRAVITY_AUTH_BROWSER_MARKER) {
        serde_json::from_str::<String>(encoded).ok()
    } else {
        return StderrLine::Ignore;
    };
    match url.map(|url| parse_authorization_url(&url, AuthorizationUrlKind::Loopback)) {
        Some(Ok(parsed)) => StderrLine::AuthUrl(parsed.authorization_url),
        _ => StderrLine::Ignore,
    }
}

/// v1 `isAntigravitySignInRequiredError` (:174-181) for a JSON-RPC error.
pub fn is_sign_in_required(code: i32, message: &str) -> bool {
    code == -32000 || (code == -32603 && message.starts_with(NATIVE_CLI_NO_BROWSER_PREFIX))
}

/// v1 `AntigravityInstanceDirectories` (:183-200): the private profile and the runtime temp beside
/// it, keyed by the SHA-256 of the instance id so case-only differences stay apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityInstanceDirectories {
    pub profile: PathBuf,
    pub runtime_temp: PathBuf,
}

/// The profile key of an instance: the hex SHA-256 of its id, the same in GOAT 1 and GOAT 2.
pub fn instance_key(instance_id: &str) -> String {
    Sha256::digest(instance_id.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn instance_directories(state_dir: &Path, instance_id: &str) -> AntigravityInstanceDirectories {
    let key = instance_key(instance_id);
    AntigravityInstanceDirectories {
        profile: state_dir.join("providers").join("antigravity").join(&key),
        runtime_temp: state_dir.join("antigravity-tmp").join(&key[..12]),
    }
}

/// v1 `browserHelperSource` (:58-62): prints the URL Python would open, with the marker, on stderr.
pub fn browser_helper_source() -> String {
    format!(
        "process.stderr.on(\"error\",()=>process.exit(0)).write(\"{ANTIGRAVITY_AUTH_BROWSER_MARKER}\"+JSON.stringify(process.argv[1])+\"\\n\",()=>process.exit(0))"
    )
}

/// v1 `quoteBrowserArgument` (:202-204).
fn quote_browser_argument(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

/// v1 the `BROWSER` command (:382-396) for the Node (or Electron-as-Node) helper at
/// `helper_executable`. Python splits `BROWSER` on the path separator, so a command containing it,
/// a line break, NUL or `%s` cannot be used.
pub fn browser_command(helper_executable: &str, windows: bool) -> Result<String, &'static str> {
    let helper = if windows {
        helper_executable.replace('\\', "/")
    } else {
        helper_executable.to_owned()
    };
    let source = browser_helper_source();
    let command = [helper.as_str(), "-e", source.as_str(), "--", "%s"]
        .map(quote_browser_argument)
        .join(" ");
    if command.contains(if windows { ';' } else { ':' })
        || helper.contains(['\r', '\n', '\0'])
        || helper.contains("%s")
    {
        return Err(
            "The GOAT runtime path cannot be used to suppress Antigravity browser launches.",
        );
    }
    Ok(command)
}

/// v1 `AntigravityProfile` (:88-96).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityProfile {
    pub windows: bool,
    pub linux: bool,
    pub gemini_home: PathBuf,
    pub acp_directory: PathBuf,
    pub token_path: PathBuf,
    pub temp_directory: PathBuf,
    pub browser_command: String,
    pub ca_bundle_path: Option<PathBuf>,
    /// The person's home, whose `~/.gemini` skills and rules [Self::link_user_files] links into the
    /// profile (v1 `resolveAntigravityUserHome`, AntigravitySkills.ts:16-29). None links nothing.
    pub user_home: Option<PathBuf>,
    /// The GOAT 1 homes ([crate::agents::antigravity_goat1_sign_in::goat1_homes]) whose Antigravity
    /// sign-in [Self::adopt_goat1_sign_in] may copy in once. Set only by the host for a GOAT 2 data
    /// dir in the person's home; empty adopts nothing.
    pub goat1_homes: Vec<PathBuf>,
}

impl AntigravityProfile {
    /// v1 `prepareAntigravityProfile` paths (:398-430) for the profile at `profile_directory`.
    pub fn new(profile_directory: &Path, browser_command: String) -> Self {
        let gemini_home = profile_directory.to_path_buf();
        let acp_directory = gemini_home.join("antigravity-acp");
        Self {
            windows: cfg!(windows),
            linux: cfg!(target_os = "linux"),
            token_path: acp_directory.join("acp_token.json"),
            temp_directory: acp_directory.join("tmp"),
            gemini_home,
            acp_directory,
            browser_command,
            ca_bundle_path: None,
            user_home: None,
            goat1_homes: Vec::new(),
        }
    }

    /// v1 `prepareAntigravityProfile` (antigravityAuthSupport.ts:401-420): on Linux the bundled
    /// Python may look for certificates at paths this distribution lacks, so the first existing
    /// absolute candidate becomes `SSL_CERT_FILE` (round 7 part 5a.7). A bundle already chosen is
    /// kept; other platforms get none.
    pub fn with_linux_ca_bundle(mut self, base_env: &HashMap<String, String>) -> Self {
        if !self.linux || self.ca_bundle_path.is_some() {
            return self;
        }
        let nix = base_env.get("NIX_SSL_CERT_FILE").map(String::as_str);
        self.ca_bundle_path = [
            nix,
            Some("/etc/ssl/certs/ca-bundle.crt"),
            Some("/etc/ssl/certs/ca-certificates.crt"),
            Some("/etc/pki/tls/certs/ca-bundle.crt"),
            Some("/etc/ssl/cert.pem"),
        ]
        .into_iter()
        .flatten()
        .map(Path::new)
        .find(|candidate| candidate.is_absolute() && candidate.exists())
        .map(Path::to_path_buf);
        self
    }

    /// v1 `prepareAntigravityProfile` (:471-495): the private directories (0700 on Unix,
    /// owner-only DACL on Windows) and `settings.json`.
    pub fn prepare(&self, auth: &AntigravityAuthConfig) -> Result<(), &'static str> {
        for directory in [&self.gemini_home, &self.acp_directory, &self.temp_directory] {
            goat2_engine_api::private_fs::create_private_dir_all(directory)
                .map_err(|_| "The Antigravity profile directory could not be created.")?;
        }
        std::fs::write(
            self.acp_directory.join("settings.json"),
            auth.profile_settings(),
        )
        .map_err(|_| "The Antigravity profile settings could not be written.")?;
        if auth.auth_method.uses_browser() {
            clear_stale_override_auth_state(&self.acp_directory);
        }
        Ok(())
    }

    /// v1 `prepareAntigravityProfile` (:496-509): the person's `~/.gemini` skills and rules linked into
    /// the profile when it knows the user's home. Best effort as in v1: what could not be linked
    /// comes back as fixed messages for the caller to log.
    pub fn link_user_files(&self) -> Vec<&'static str> {
        self.user_home.as_deref().map_or_else(Vec::new, |home| {
            crate::agents::antigravity_user_files::link_user_profile(
                &self.gemini_home,
                home,
                self.windows,
            )
        })
    }

    /// Once per profile, the person's GOAT 1 sign-in for `instance_id` copied in when this profile
    /// has none ([crate::agents::antigravity_goat1_sign_in]). Call after [Self::prepare]. None:
    /// [Self::goat1_homes] is empty.
    pub fn adopt_goat1_sign_in(
        &self,
        instance_id: &str,
    ) -> Option<std::io::Result<crate::agents::antigravity_goat1_sign_in::Adoption>> {
        if self.goat1_homes.is_empty() {
            return None;
        }
        Some(crate::agents::antigravity_goat1_sign_in::adopt(
            &self.acp_directory,
            &self.goat1_homes,
            &instance_key(instance_id),
        ))
    }
}

/// v1 `removedEnvironmentKeys` (:65-86): inherited variables that would pick another credential,
/// profile or browser.
pub const REMOVED_ENVIRONMENT_KEYS: [&str; 30] = [
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GCLOUD_PROJECT",
    "CLOUDSDK_CORE_PROJECT",
    "AGY_ACP_CCPA_PROJECT",
    "AGY_ACP_ENABLE_OAUTH",
    "AGY_ACP_ENABLE_GATEWAY_AUTH",
    "AGY_ADC_AUTH",
    "AGY_ACCOUNT",
    "AGY_ALLOWED_DOMAINS",
    "AGY_CA_CERT",
    "AGY_LLM_GATEWAY_API_KEY",
    "AGY_LLM_GATEWAY_API_KEY_HELPER",
    "AGY_LLM_GATEWAY_API_KEY_HELPER_TTL_SECONDS",
    "AGY_LLM_GATEWAY_AUTH_TOKEN",
    "AGY_LLM_GATEWAY_URL",
    "GEMINI_HOME",
    "AGY_ACP_FORCE_FILE_STORAGE",
    "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
    "AGY_CLI_DISABLE_AUTO_UPDATE",
    "ANTIGRAVITY_HARNESS_PATH",
    "BROWSER",
    "PYTHONUNBUFFERED",
    "ELECTRON_RUN_AS_NODE",
    "CHROME_CRASHPAD_PIPE_NAME",
];

/// The agent's environment: inherited names to drop and variables to set on top.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AntigravityEnvironment {
    pub remove: Vec<String>,
    pub set: Vec<(String, String)>,
}

/// v1 `antigravityEnvironment` (:206-248). `base_env` is the inherited environment; the credential
/// goes in the environment only for the API-key methods (the GCP pair stays in `settings.json`).
/// Only the unpacked Python runtime (`harness_path`) gets a private temp folder. The native program and
/// the shells it opens use the system's, which the system cleans up.
pub fn antigravity_environment(
    profile: &AntigravityProfile,
    base_env: &HashMap<String, String>,
    auth: &AntigravityAuthConfig,
    harness_path: Option<&Path>,
    runtime_temp_directory: Option<&Path>,
) -> AntigravityEnvironment {
    let mut remove: Vec<String> = REMOVED_ENVIRONMENT_KEYS
        .iter()
        .map(|k| (*k).to_owned())
        .collect();
    // Windows treats keys case-insensitively: drop the inherited aliases too.
    for key in base_env.keys() {
        if REMOVED_ENVIRONMENT_KEYS.contains(&key.to_uppercase().as_str()) && !remove.contains(key)
        {
            remove.push(key.clone());
        }
    }
    let mut set = Vec::new();
    match auth.auth_method {
        AntigravityAuthMethod::GeminiApiKey if !auth.api_key.is_empty() => {
            set.push(("GEMINI_API_KEY".to_owned(), auth.api_key.clone()));
        }
        AntigravityAuthMethod::AgentPlatform if !auth.api_key.is_empty() => {
            set.push(("GOOGLE_API_KEY".to_owned(), auth.api_key.clone()));
        }
        _ => {}
    }
    if let Some(ca) = &profile.ca_bundle_path
        && !base_env.contains_key("SSL_CERT_FILE")
        && !base_env.contains_key("SSL_CERT_DIR")
    {
        set.push(("SSL_CERT_FILE".to_owned(), ca.display().to_string()));
    }
    set.push((
        "GEMINI_HOME".to_owned(),
        profile.gemini_home.display().to_string(),
    ));
    let use_system_storage = auth.credential_storage == AntigravityCredentialStorage::SystemCli
        && auth.auth_method.uses_browser();
    if !use_system_storage {
        if auth.auth_method.uses_browser() {
            let ssh = base_env
                .get("SSH_CONNECTION")
                .filter(|v| !v.is_empty())
                .cloned()
                .unwrap_or_else(|| "127.0.0.1 0 127.0.0.1 0".to_owned());
            set.push(("SSH_CONNECTION".to_owned(), ssh));
        }
        // agy 1.5.25+ checks `AGY_CLI_FORCE_FILE_TOKEN_STORAGE` to bypass macOS Keychain / Linux
        // gnome-keyring unconditionally (on macOS, `SSH_CONNECTION` alone is ignored whenever the
        // login keychain is unlocked). Keep `AGY_ACP_FORCE_FILE_STORAGE` for older runtimes too.
        set.push((
            "AGY_CLI_FORCE_FILE_TOKEN_STORAGE".to_owned(),
            "1".to_owned(),
        ));
        set.push(("AGY_ACP_FORCE_FILE_STORAGE".to_owned(), "1".to_owned()));
    }
    set.push(("AGY_CLI_DISABLE_AUTO_UPDATE".to_owned(), "true".to_owned()));
    set.push(("BROWSER".to_owned(), profile.browser_command.clone()));
    set.push(("PYTHONUNBUFFERED".to_owned(), "1".to_owned()));
    // v1 also set ELECTRON_RUN_AS_NODE=1 here, for a `BROWSER` helper on GOAT 1's own Electron
    // binary. GOAT 2's helper is the real `node` and `agy` is native, so nothing needs it, and
    // every shell `agy` opens would inherit it: `code`, Cursor or Slack started there run as Node
    // and exit. It stays in REMOVED_ENVIRONMENT_KEYS so an inherited one is dropped too.
    if harness_path.is_some() {
        let temp = runtime_temp_directory
            .unwrap_or(&profile.temp_directory)
            .display()
            .to_string();
        if profile.windows {
            set.push(("TEMP".to_owned(), temp.clone()));
            set.push(("TMP".to_owned(), temp));
        } else {
            set.push(("TMPDIR".to_owned(), temp));
        }
    }
    AntigravityEnvironment { remove, set }
}

/// OAuth token filename written by `agy 1.5.30+` in file storage paths.
pub const UNIFIED_OAUTH_TOKEN_FILE: &str = "antigravity-oauth-token-unified";
/// Legacy OAuth token filename written by `agy <= 1.5.29` and fallback paths.
pub const LEGACY_OAUTH_TOKEN_FILE: &str = "antigravity-oauth-token";

/// Relative paths under `<profile>/antigravity-acp` where `agy` and the legacy ACP harness persist
/// OAuth tokens and cached auth state.
const PROFILE_SIGN_IN_FILES: [&str; 5] = [
    UNIFIED_OAUTH_TOKEN_FILE,
    LEGACY_OAUTH_TOKEN_FILE,
    "acp_token.json",
    "acp_auth_state.json",
    "cache/acp-auth-state.json",
];

/// Best-effort removal of local OAuth token and auth-state files inside a GOAT 2-managed
/// Antigravity profile so sign-out cannot leave stale credentials behind even if ACP `logout`
/// fails, times out, or is unsupported. Never follows symlinks.
pub fn clear_profile_sign_in_files(profile: &Path) -> usize {
    if profile.as_os_str().is_empty() {
        return 0;
    }
    if std::fs::symlink_metadata(profile)
        .map(|m| m.file_type().is_symlink() || !m.is_dir())
        .unwrap_or(true)
    {
        return 0;
    }
    let acp_dir = profile.join("antigravity-acp");
    if std::fs::symlink_metadata(&acp_dir)
        .map(|m| m.file_type().is_symlink() || !m.is_dir())
        .unwrap_or(true)
    {
        return 0;
    }
    let mut removed = 0;
    for rel in PROFILE_SIGN_IN_FILES {
        let path = acp_dir.join(rel);
        if let Some(parent) = path.parent()
            && parent != acp_dir
            && std::fs::symlink_metadata(parent)
                .map(|m| m.file_type().is_symlink() || !m.is_dir())
                .unwrap_or(true)
        {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Top-level `agy` CLI scope flags for `login --status`, `logout`, and `usage --json`.
/// `SystemCli` omits `--gemini_dir` / `--app_data_dir` so `agy` targets the user's system CLI
/// login directly; `IsolatedProfile` pins `agy` to `<profile>/antigravity-acp`.
pub fn cli_scope_args(
    profile: Option<&Path>,
    storage: AntigravityCredentialStorage,
) -> Vec<String> {
    if storage == AntigravityCredentialStorage::SystemCli {
        return Vec::new();
    }
    let Some(profile) = profile.filter(|p| !p.as_os_str().is_empty()) else {
        return Vec::new();
    };
    vec![
        "--gemini_dir".to_owned(),
        profile.display().to_string(),
        "--app_data_dir".to_owned(),
        "antigravity-acp".to_owned(),
    ]
}

/// Account identity reported by `agy login --status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityLoginStatus {
    pub email: Option<String>,
    pub plan: Option<String>,
}

/// Parse stdout/stderr from `agy login --status` (e.g. `Signed in as user@example.com (Google AI Pro).`
/// or `Signed in as Pay-as-you-go.`). Returns `None` when not signed in or unrecognized.
pub fn parse_login_status_output(output: &str) -> Option<AntigravityLoginStatus> {
    for raw_line in output.lines() {
        let line = raw_line.trim();
        let Some(rest) = line.strip_prefix("Signed in as ") else {
            continue;
        };
        let rest = rest.trim().trim_end_matches('.').trim();
        if rest.is_empty() {
            continue;
        }
        let (identity, plan) = if let Some(without_close) = rest.strip_suffix(')')
            && let Some((left, right)) = without_close.rsplit_once(" (")
        {
            let right = right.trim();
            (left.trim(), (!right.is_empty()).then(|| right.to_owned()))
        } else {
            (rest, None)
        };
        if identity.is_empty() {
            continue;
        }
        let looks_like_email = identity.contains('@')
            && !identity.chars().any(char::is_whitespace)
            && identity.len() <= 320;
        return Some(if looks_like_email {
            AntigravityLoginStatus {
                email: Some(identity.to_owned()),
                plan,
            }
        } else {
            AntigravityLoginStatus {
                email: None,
                plan: Some(identity.to_owned()),
            }
        });
    }
    None
}

/// v1 `buildAntigravityAcpSpawnInput` arguments (:524-539): the `agy` CLI serves ACP through
/// `acp` with the private profile; the managed `agy_acp_server` takes its harness by environment
/// and logs to stderr, which carries the harness failure signal.
pub fn spawn_args(harness_path: Option<&Path>, profile: &AntigravityProfile) -> Vec<String> {
    match harness_path {
        None => vec![
            "acp".to_owned(),
            "--gemini-dir".to_owned(),
            profile.gemini_home.display().to_string(),
            "--app-data-dir".to_owned(),
            // The CLI joins this beneath gemini-dir, including when the value is absolute.
            "antigravity-acp".to_owned(),
        ],
        Some(_) => {
            let mut args = Vec::new();
            if profile.linux {
                args.push("--uid=".to_owned());
            }
            args.push("--alsologtostderr".to_owned());
            args
        }
    }
}

#[cfg(test)]
mod tests;
