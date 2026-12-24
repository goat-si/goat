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

    /// v1 `prepareAntigravityProfile` (:471-495): the private directories (0700) and `settings.json`.
    pub fn prepare(&self, auth: &AntigravityAuthConfig) -> Result<(), &'static str> {
        for directory in [&self.gemini_home, &self.acp_directory, &self.temp_directory] {
            std::fs::create_dir_all(directory)
                .map_err(|_| "The Antigravity profile directory could not be created.")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
                    .map_err(
                        |_| "The Antigravity profile directory permissions could not be set.",
                    )?;
            }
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
pub const REMOVED_ENVIRONMENT_KEYS: [&str; 20] = [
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

const MAX_AUTH_STATE_BYTES: u64 = 4_096;
const MAX_OAUTH_TOKEN_BYTES: u64 = 64 * 1024;

/// Check whether `dir` is a real directory (never a symlink) without following links on Unix.
fn is_real_dir_no_follow(dir: &Path) -> bool {
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT keeps a link from being followed; Windows opens a folder
        // only with FILE_FLAG_BACKUP_SEMANTICS.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    }
    match options.open(dir) {
        Ok(file) => file.metadata().is_ok_and(|meta| meta.file_type().is_dir()),
        Err(_) => false,
    }
}

/// Read a bounded regular file without following symlinks or blocking on FIFOs.
/// Returns `Ok(None)` when the file does not exist, and `Err(())` when it is a symlink,
/// non-regular file, empty, oversized, or unreadable.
fn read_regular_file_no_follow(path: &Path, max_bytes: u64) -> Result<Option<Vec<u8>>, ()> {
    use std::io::Read;
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.file_type().is_file() || meta.len() == 0 || meta.len() > max_bytes {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return Err(());
    }
    Ok(Some(bytes))
}

/// Create a new private (`0600` on Unix) temporary file in `dir`, refusing existing paths and
/// symlinks, write `bytes` and sync to disk, then atomically rename over `dest_name`.
fn write_atomic_private_file(dir: &Path, dest_name: &str, bytes: &[u8]) -> bool {
    use std::io::Write;
    let dest = dir.join(dest_name);
    if let Ok(meta) = std::fs::symlink_metadata(&dest)
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        return false;
    }
    let mut tmp = None;
    for _ in 0..8 {
        let candidate = dir.join(format!(
            ".{dest_name}.{}.tmp",
            uuid::Uuid::new_v4().simple()
        ));
        let mut options = std::fs::File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        match options.open(&candidate) {
            Ok(file) => {
                tmp = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    let Some((tmp_path, mut file)) = tmp else {
        return false;
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    if let Ok(meta) = std::fs::symlink_metadata(&dest)
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    if std::fs::rename(&tmp_path, &dest).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    true
}

/// Remove a sticky `cache/acp-auth-state.json` override (`gemini-api-key` or `agent-platform`)
/// before a Google OAuth launch so `agy acp` does not stay pinned to a prior non-Google override.
/// Never follows symlinks. Returns `true` when an override file was removed.
pub fn clear_stale_override_auth_state(acp_dir: &Path) -> bool {
    if acp_dir.as_os_str().is_empty() || !is_real_dir_no_follow(acp_dir) {
        return false;
    }
    let cache = acp_dir.join("cache");
    if !is_real_dir_no_follow(&cache) {
        return false;
    }
    let state = cache.join("acp-auth-state.json");
    let Ok(Some(bytes)) = read_regular_file_no_follow(&state, MAX_AUTH_STATE_BYTES) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    let is_override = matches!(
        value.get("methodId").and_then(Value::as_str),
        Some("gemini-api-key" | "agent-platform")
    );
    if !is_override {
        return false;
    }
    std::fs::remove_file(&state).is_ok()
}

/// Failure while synchronizing the system `agy` login file into a profile directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncSystemLoginError {
    /// A source or destination path was a symlink or non-regular file (fail closed).
    UnsafePath(&'static str),
    /// The authoritative source token file could not be parsed as a JSON object.
    CorruptToken(&'static str),
    /// A filesystem read, remove, or atomic write failed.
    Io(&'static str),
}

impl std::fmt::Display for SyncSystemLoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsafePath(name) => write!(
                f,
                "Refused to sync Antigravity system login: {name} is a symlink or non-regular path."
            ),
            Self::CorruptToken(name) => write!(
                f,
                "Refused to sync Antigravity system login: {name} is not a valid JSON object."
            ),
            Self::Io(op) => write!(
                f,
                "Failed to sync Antigravity system login into profile during {op}."
            ),
        }
    }
}

impl std::error::Error for SyncSystemLoginError {}

fn remove_regular_file_no_follow(path: &Path) -> Result<bool, SyncSystemLoginError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            Err(SyncSystemLoginError::UnsafePath("profile token"))
        }
        Ok(_) => std::fs::remove_file(path)
            .map(|()| true)
            .map_err(|_| SyncSystemLoginError::Io("remove stale token")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(SyncSystemLoginError::Io("stat profile token")),
    }
}

/// Atomically copy the single authoritative system `agy` OAuth token file from
/// `<user_home>/.gemini/antigravity-cli/` into `<acp_dir>/` (created `0600` up-front via
/// `create_new`, never symlinking or following symlinks) for file-token hosts running in
/// `SystemCli` mode.
///
/// Single-authority precedence:
/// - `antigravity-oauth-token-unified` (`agy 1.5.30+`) is strictly authoritative when present;
///   corrupt or symlinked unified files fail closed without falling back to the legacy file.
/// - Otherwise `antigravity-oauth-token` (`agy <= 1.5.29`) is authoritative when present.
/// - Delete-before-rename removes any superseded sibling filename first so `<acp_dir>` holds at
///   most one OAuth token file even across interrupted transitions.
/// - Returns `Ok(true)` if a file was created, updated, or removed; `Ok(false)` if unchanged;
///   `Err(_)` on unsafe paths, corrupt authoritative tokens, or I/O failures.
pub fn sync_system_login_file_into_profile(
    acp_dir: &Path,
    user_home: &Path,
) -> Result<bool, SyncSystemLoginError> {
    if acp_dir.as_os_str().is_empty() || user_home.as_os_str().is_empty() {
        return Ok(false);
    }
    if !is_real_dir_no_follow(acp_dir) {
        return Err(SyncSystemLoginError::UnsafePath("profile acp directory"));
    }
    let unified_dest = acp_dir.join(UNIFIED_OAUTH_TOKEN_FILE);
    let legacy_dest = acp_dir.join(LEGACY_OAUTH_TOKEN_FILE);
    for (dest, label) in [
        (&unified_dest, UNIFIED_OAUTH_TOKEN_FILE),
        (&legacy_dest, LEGACY_OAUTH_TOKEN_FILE),
    ] {
        if let Ok(meta) = std::fs::symlink_metadata(dest)
            && (meta.file_type().is_symlink() || !meta.is_file())
        {
            return Err(SyncSystemLoginError::UnsafePath(label));
        }
    }

    let gemini_dir = user_home.join(".gemini");
    let source_dir = gemini_dir.join("antigravity-cli");
    if !is_real_dir_no_follow(&gemini_dir) || !is_real_dir_no_follow(&source_dir) {
        let gemini_absent = std::fs::symlink_metadata(&gemini_dir)
            .err()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        let source_absent = std::fs::symlink_metadata(&source_dir)
            .err()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if !gemini_absent && !source_absent {
            return Err(SyncSystemLoginError::UnsafePath("system cli directory"));
        }
        let removed_unified = remove_regular_file_no_follow(&unified_dest)?;
        let removed_legacy = remove_regular_file_no_follow(&legacy_dest)?;
        return Ok(removed_unified || removed_legacy);
    }

    let unified_source = source_dir.join(UNIFIED_OAUTH_TOKEN_FILE);
    let legacy_source = source_dir.join(LEGACY_OAUTH_TOKEN_FILE);

    let (active_name, inactive_dest, bytes) =
        match read_regular_file_no_follow(&unified_source, MAX_OAUTH_TOKEN_BYTES) {
            Ok(Some(bytes)) => (UNIFIED_OAUTH_TOKEN_FILE, &legacy_dest, bytes),
            Err(()) => return Err(SyncSystemLoginError::UnsafePath(UNIFIED_OAUTH_TOKEN_FILE)),
            Ok(None) => match read_regular_file_no_follow(&legacy_source, MAX_OAUTH_TOKEN_BYTES) {
                Ok(Some(bytes)) => (LEGACY_OAUTH_TOKEN_FILE, &unified_dest, bytes),
                Err(()) => return Err(SyncSystemLoginError::UnsafePath(LEGACY_OAUTH_TOKEN_FILE)),
                Ok(None) => {
                    let removed_unified = remove_regular_file_no_follow(&unified_dest)?;
                    let removed_legacy = remove_regular_file_no_follow(&legacy_dest)?;
                    return Ok(removed_unified || removed_legacy);
                }
            },
        };

    let system_token = serde_json::from_slice::<Value>(&bytes)
        .map_err(|_| SyncSystemLoginError::CorruptToken(active_name))?;
    if !system_token.is_object() {
        return Err(SyncSystemLoginError::CorruptToken(active_name));
    }

    // Delete-before-rename: remove any superseded sibling filename first so `<acp_dir>` never holds
    // two conflicting token files simultaneously, even on an interrupted switch.
    let removed_sibling = remove_regular_file_no_follow(inactive_dest)?;
    let active_dest = acp_dir.join(active_name);

    if let Ok(Some(existing)) = read_regular_file_no_follow(&active_dest, MAX_OAUTH_TOKEN_BYTES) {
        if existing == bytes {
            return Ok(removed_sibling);
        }
        // Preserve a newer refresh for the same credential; a different refresh token can be
        // an account switch and must take precedence even if its expiry is earlier.
        if let Ok(profile_token) = serde_json::from_slice::<Value>(&existing)
            && let Some(refresh) = system_token
                .get("refresh_token")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            && profile_token.get("refresh_token").and_then(Value::as_str) == Some(refresh)
            && let Some(system_expiry) = system_token.get("expiry_date").and_then(Value::as_u64)
            && let Some(profile_expiry) = profile_token.get("expiry_date").and_then(Value::as_u64)
            && profile_expiry > system_expiry
        {
            return Ok(removed_sibling);
        }
    }
    if write_atomic_private_file(acp_dir, active_name, &bytes) {
        Ok(true)
    } else {
        Err(SyncSystemLoginError::Io("atomic write"))
    }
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
mod tests {
    use super::*;

    const LOOPBACK: &str = "https://accounts.google.com/o/oauth2/v2/auth?client_id=x&response_type=code&state=abc&redirect_uri=http%3A%2F%2F127.0.0.1%3A43123%2F";

    #[test]
    fn sign_in_url_must_be_googles_loopback_page() {
        assert_eq!(
            stdout_line(&format!("{ANTIGRAVITY_AUTH_STDOUT_PREFIX}{LOOPBACK}")),
            StdoutLine::AuthUrl(LOOPBACK.into())
        );
        for bad in [
            LOOPBACK.replace("accounts.google.com", "evil.example"),
            LOOPBACK.replace("state=abc", "state=abc&state=def"),
            LOOPBACK.replace("43123", "80"),
            LOOPBACK.replace("response_type=code", "response_type=token"),
            format!("{LOOPBACK}#frag"),
        ] {
            assert_eq!(
                stdout_line(&format!("{ANTIGRAVITY_AUTH_STDOUT_PREFIX}{bad}")),
                StdoutLine::Fail(ANTIGRAVITY_INVALID_SIGN_IN_URL.into()),
                "{bad}"
            );
        }
        assert_eq!(stdout_line("{\"jsonrpc\":\"2.0\"}"), StdoutLine::Json);
    }

    #[test]
    fn stderr_reports_links_and_harness_failures() {
        assert_eq!(
            stderr_line(&format!(
                "{ANTIGRAVITY_AUTH_BROWSER_MARKER}\"{LOOPBACK}\"\r"
            )),
            StderrLine::AuthUrl(LOOPBACK.into())
        );
        assert_eq!(
            stderr_line(&format!(
                "{ANTIGRAVITY_AUTH_STDOUT_PREFIX}https://evil.example/"
            )),
            StderrLine::Ignore
        );
        assert_eq!(
            stderr_line(
                "I1022 11:04:37.910207 1865358 local_connection.py:551] harness stderr: Agent run failed: failed to handle call hook response"
            ),
            StderrLine::Fail(ANTIGRAVITY_HARNESS_FAILURE_MESSAGE.into())
        );
        assert_eq!(
            stderr_line("E1022 11:04:37.9 42 server.py:10] Agent connection lost for session s1"),
            StderrLine::Fail(ANTIGRAVITY_HARNESS_FAILURE_MESSAGE.into())
        );
        assert_eq!(stderr_line("I1022 ordinary log"), StderrLine::Ignore);
    }

    #[test]
    fn login_code_or_callback_page() {
        let code_url = "https://accounts.google.com/o/oauth2/auth?response_type=code&state=s1&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback";
        let pending = parse_authorization_url(code_url, AuthorizationUrlKind::Code).unwrap();
        assert_eq!(
            login_response(&pending, " 4/abc-DEF "),
            Some("4/abc-DEF".into())
        );
        assert_eq!(
            login_response(
                &pending,
                "https://antigravity.google/oauth-callback?state=s1&code=c"
            )
            .as_deref(),
            Some("https://antigravity.google/oauth-callback?state=s1&code=c")
        );
        assert_eq!(
            login_response(
                &pending,
                "https://antigravity.google/oauth-callback?state=other&code=c"
            ),
            None
        );
        assert_eq!(login_response(&pending, "a\nb"), None);
    }

    /// v1 antigravityAuthSupport.ts:401-420: on Linux the first existing absolute CA candidate is
    /// the bundle, NIX_SSL_CERT_FILE first; elsewhere none (round 7 part 5a.7).
    #[test]
    fn linux_profiles_find_a_ca_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("nix-ca.pem");
        std::fs::write(&bundle, "cert").unwrap();
        let env: HashMap<String, String> =
            [("NIX_SSL_CERT_FILE".to_owned(), bundle.display().to_string())].into();
        let mut profile = AntigravityProfile::new(Path::new("/p"), String::new());
        profile.linux = true;
        let linux = profile.clone().with_linux_ca_bundle(&env);
        assert_eq!(linux.ca_bundle_path.as_deref(), Some(bundle.as_path()));
        let relative: HashMap<String, String> =
            [("NIX_SSL_CERT_FILE".to_owned(), "nix-ca.pem".to_owned())].into();
        assert_ne!(
            profile
                .clone()
                .with_linux_ca_bundle(&relative)
                .ca_bundle_path,
            Some(PathBuf::from("nix-ca.pem"))
        );
        profile.linux = false;
        assert_eq!(profile.with_linux_ca_bundle(&env).ca_bundle_path, None);
    }

    #[test]
    fn sign_in_errors_and_config_issues() {
        assert!(is_sign_in_required(-32000, "Authentication required"));
        assert!(is_sign_in_required(
            -32603,
            "No browser is available here. Run agy acp --login"
        ));
        assert!(!is_sign_in_required(-32603, "Internal error"));
        let mut auth = AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::GeminiApiKey,
            ..Default::default()
        };
        assert_eq!(
            auth.issue(),
            Some("Enter a Gemini API key in the Antigravity provider settings.")
        );
        // A distinctive key, so the Debug check below proves it is left out (round 7 part 5a.5).
        auth.api_key = "AIzaSy-distinctive-test-key-4242".into();
        assert_eq!(auth.issue(), None);
        let debug = format!("{auth:?}");
        assert!(!debug.contains("distinctive-test-key"), "{debug}");
        assert!(debug.contains("<set>"), "{debug}");
        let business = AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::OauthBusiness,
            gcp_project: "p".into(),
            gcp_location: "l".into(),
            ..Default::default()
        };
        assert_eq!(
            business.profile_settings(),
            "{\"auth\":{\"type\":\"oauth-business\"},\"gcp\":{\"project\":\"p\",\"location\":\"l\"}}\n"
        );
    }

    #[test]
    fn environment_isolates_credentials_and_profile() {
        let mut profile = AntigravityProfile::new(Path::new("/p"), "'node' '-e'".into());
        profile.windows = false;
        let base: HashMap<String, String> = [
            ("GOOGLE_API_KEY".to_owned(), "leak".to_owned()),
            ("Gemini_Home".to_owned(), "/x".to_owned()),
        ]
        .into();
        let auth = AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::GeminiApiKey,
            api_key: "secret".into(),
            ..Default::default()
        };
        let harness = Some(Path::new("/opt/harness"));
        let env = antigravity_environment(&profile, &base, &auth, harness, Some(Path::new("/t")));
        assert!(env.remove.contains(&"GOOGLE_API_KEY".to_owned()));
        assert!(env.remove.contains(&"Gemini_Home".to_owned()));
        let set: HashMap<_, _> = env.set.into_iter().collect();
        assert_eq!(set["GEMINI_API_KEY"], "secret");
        assert_eq!(set["GEMINI_HOME"], "/p");
        assert_eq!(set["TMPDIR"], "/t");
        for windows in [false, true] {
            profile.windows = windows;
            let native =
                antigravity_environment(&profile, &base, &auth, None, Some(Path::new("/t")));
            assert!(
                !native
                    .set
                    .iter()
                    .any(|(name, _)| matches!(name.as_str(), "TMPDIR" | "TEMP" | "TMP")),
                "the native program's shells would fill GOAT's folder"
            );
        }
        profile.windows = false;
        assert_eq!(set["AGY_CLI_DISABLE_AUTO_UPDATE"], "true");
        assert!(!set.contains_key("SSH_CONNECTION"));
        assert!(!set.contains_key("ELECTRON_RUN_AS_NODE"));
        assert!(env.remove.contains(&"ELECTRON_RUN_AS_NODE".to_owned()));
        assert_eq!(
            spawn_args(None, &profile),
            [
                "acp",
                "--gemini-dir",
                "/p",
                "--app-data-dir",
                "antigravity-acp"
            ]
        );
        let dirs = instance_directories(Path::new("/s"), "antigravity");
        assert!(dirs.profile.starts_with("/s/providers/antigravity"));
        assert_eq!(dirs.runtime_temp.file_name().unwrap().len(), 12);
        assert!(browser_command("/opt/a:b/node", false).is_err());
        assert!(browser_command("C:\\x;y\\node.exe", true).is_err());
        assert!(
            browser_command("node", false)
                .unwrap()
                .starts_with("'node' '-e' ")
        );
    }

    /// v1 prepareAntigravityProfile (:496-509): a prepared profile that knows the user's home
    /// links the person's rules and skills in; one without a home links nothing.
    #[cfg(unix)]
    #[test]
    fn prepare_links_the_users_rules_and_skills() {
        let dir = tempfile::tempdir().unwrap();
        let gemini = dir.path().join("home/.gemini");
        std::fs::create_dir_all(gemini.join("config/skills")).unwrap();
        std::fs::write(gemini.join("AGENTS.md"), "rules").unwrap();
        std::fs::write(gemini.join("oauth_creds.json"), "secret").unwrap();
        let auth = AntigravityAuthConfig::default();

        let bare = AntigravityProfile::new(&dir.path().join("bare"), String::new());
        bare.prepare(&auth).unwrap();
        assert!(bare.link_user_files().is_empty());
        assert!(std::fs::symlink_metadata(bare.gemini_home.join("AGENTS.md")).is_err());

        let mut profile = AntigravityProfile::new(&dir.path().join("profile"), String::new());
        profile.windows = false;
        profile.user_home = Some(dir.path().join("home"));
        profile.prepare(&auth).unwrap();
        assert_eq!(profile.link_user_files(), Vec::<&str>::new());
        assert_eq!(
            std::fs::read_link(profile.gemini_home.join("AGENTS.md")).ok(),
            Some(gemini.join("AGENTS.md"))
        );
        assert_eq!(
            std::fs::read_link(profile.gemini_home.join("config/skills")).ok(),
            Some(gemini.join("config/skills"))
        );
        assert!(!profile.gemini_home.join("oauth_creds.json").exists());
    }

    /// A prepared profile allowed to adopt takes the person's GOAT 1 sign-in for the same instance
    /// (the GOAT 1 profile keyed like [instance_directories]); one that only links user files does
    /// not.
    #[test]
    fn a_prepared_profile_adopts_the_goat1_sign_in_of_its_instance() {
        use crate::agents::antigravity_goat1_sign_in::Adoption;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let goat1 = home
            .join(".goat/userdata/providers/antigravity")
            .join(instance_key("antigravity"))
            .join("antigravity-acp");
        std::fs::create_dir_all(&goat1).unwrap();
        std::fs::write(goat1.join("antigravity-oauth-token"), "signed in").unwrap();
        let auth = AntigravityAuthConfig::default();
        let dirs = instance_directories(&dir.path().join("goat2"), "antigravity");
        assert!(dirs.profile.ends_with(instance_key("antigravity")));

        let mut bare = AntigravityProfile::new(&dirs.profile, String::new());
        bare.user_home = Some(home.clone());
        bare.prepare(&auth).unwrap();
        assert!(bare.adopt_goat1_sign_in("antigravity").is_none());
        assert!(!bare.acp_directory.join("antigravity-oauth-token").exists());

        let mut profile = AntigravityProfile::new(&dirs.profile, String::new());
        profile.goat1_homes = crate::agents::antigravity_goat1_sign_in::goat1_homes(&home, None);
        profile.prepare(&auth).unwrap();
        assert_eq!(
            profile.adopt_goat1_sign_in("antigravity").unwrap().unwrap(),
            Adoption::Adopted
        );
        assert_eq!(
            std::fs::read_to_string(profile.acp_directory.join("antigravity-oauth-token")).unwrap(),
            "signed in"
        );
    }

    #[test]
    fn antigravity_environment_forces_cli_file_token_storage_and_browser_ssh_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let profile = AntigravityProfile::new(dir.path(), String::new());
        let base_env = HashMap::from([
            ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "0".into()),
            ("GEMINI_API_KEY".into(), "leaked".into()),
        ]);
        for method in [
            AntigravityAuthMethod::OauthPersonal,
            AntigravityAuthMethod::OauthBusiness,
        ] {
            let auth = AntigravityAuthConfig {
                auth_method: method,
                ..Default::default()
            };
            let env = antigravity_environment(&profile, &base_env, &auth, None, None);
            assert!(
                env.remove
                    .iter()
                    .any(|k| k == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
            );
            let set: HashMap<_, _> = env.set.into_iter().collect();
            assert_eq!(
                set.get("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
                    .map(String::as_str),
                Some("1")
            );
            assert_eq!(
                set.get("AGY_ACP_FORCE_FILE_STORAGE").map(String::as_str),
                Some("1")
            );
            assert_eq!(
                set.get("SSH_CONNECTION").map(String::as_str),
                Some("127.0.0.1 0 127.0.0.1 0")
            );
        }
    }

    #[test]
    fn clear_profile_sign_in_files_removes_local_tokens_and_ignores_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let acp = profile.join("antigravity-acp");
        let cache = acp.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let tok = acp.join("antigravity-oauth-token");
        let legacy = acp.join("acp_token.json");
        let state = cache.join("acp-auth-state.json");
        let keep = acp.join("settings.json");
        std::fs::write(&tok, "secret").unwrap();
        std::fs::write(&legacy, "legacy").unwrap();
        std::fs::write(&state, "{}").unwrap();
        std::fs::write(&keep, "{}").unwrap();
        #[cfg(unix)]
        {
            let outside = dir.path().join("outside");
            std::fs::write(&outside, "keep-me").unwrap();
            std::os::unix::fs::symlink(&outside, acp.join("acp_auth_state.json")).unwrap();
            assert_eq!(clear_profile_sign_in_files(&profile), 3);
            assert!(outside.exists());
            assert!(acp.join("acp_auth_state.json").symlink_metadata().is_ok());
        }
        #[cfg(not(unix))]
        assert_eq!(clear_profile_sign_in_files(&profile), 3);
        assert!(!tok.exists());
        assert!(!legacy.exists());
        assert!(!state.exists());
        assert!(keep.exists());
    }

    #[test]
    fn system_cli_storage_omits_file_storage_overrides_and_keeps_isolated_for_non_google_or_extra()
    {
        let dir = tempfile::tempdir().unwrap();
        let profile = AntigravityProfile::new(dir.path(), String::new());
        let base_env = HashMap::from([
            ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "1".into()),
            ("GEMINI_API_KEY".into(), "leaked".into()),
        ]);
        let system_oauth = AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::OauthPersonal,
            credential_storage: AntigravityCredentialStorage::SystemCli,
            ..Default::default()
        };
        assert_eq!(
            system_oauth.effective_storage(true, true),
            AntigravityCredentialStorage::SystemCli
        );
        // Extra accounts and managed harness runtimes always stay isolated.
        assert_eq!(
            system_oauth.effective_storage(false, true),
            AntigravityCredentialStorage::IsolatedProfile
        );
        assert_eq!(
            system_oauth.effective_storage(true, false),
            AntigravityCredentialStorage::IsolatedProfile
        );
        let api_key = AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::GeminiApiKey,
            api_key: "AIza-test".into(),
            credential_storage: AntigravityCredentialStorage::SystemCli,
            ..Default::default()
        };
        assert_eq!(
            api_key.effective_storage(true, true),
            AntigravityCredentialStorage::IsolatedProfile
        );

        let env = antigravity_environment(&profile, &base_env, &system_oauth, None, None);
        let set: HashMap<_, _> = env.set.into_iter().collect();
        assert!(
            !set.contains_key("AGY_CLI_FORCE_FILE_TOKEN_STORAGE"),
            "SystemCli must share OS keyring instead of forcing file token storage"
        );
        assert!(!set.contains_key("AGY_ACP_FORCE_FILE_STORAGE"));
        assert!(!set.contains_key("SSH_CONNECTION"));
        assert!(
            env.remove
                .iter()
                .any(|k| k == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
        );
    }

    #[test]
    fn clear_stale_override_auth_state_removes_only_non_google_overrides_and_ignores_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let acp_dir = dir.path().join("antigravity-acp");
        let cache = acp_dir.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let state = cache.join("acp-auth-state.json");

        std::fs::write(&state, r#"{"methodId":"gemini-api-key"}"#).unwrap();
        assert!(clear_stale_override_auth_state(&acp_dir));
        assert!(!state.exists());

        std::fs::write(&state, r#"{"methodId":"agent-platform"}"#).unwrap();
        assert!(clear_stale_override_auth_state(&acp_dir));
        assert!(!state.exists());

        std::fs::write(&state, r#"{"methodId":"oauth-personal"}"#).unwrap();
        assert!(!clear_stale_override_auth_state(&acp_dir));
        assert!(state.exists());

        #[cfg(unix)]
        {
            std::fs::remove_file(&state).unwrap();
            let outside = dir.path().join("outside.json");
            std::fs::write(&outside, r#"{"methodId":"gemini-api-key"}"#).unwrap();
            std::os::unix::fs::symlink(&outside, &state).unwrap();
            assert!(!clear_stale_override_auth_state(&acp_dir));
            assert!(outside.exists());
        }
    }

    #[test]
    fn parse_login_status_output_reads_email_and_plan_cleanly() {
        let with_plan =
            parse_login_status_output("Signed in as alice@example.com (Google AI Pro).\n")
                .expect("signed in with plan");
        assert_eq!(with_plan.email.as_deref(), Some("alice@example.com"));
        assert_eq!(with_plan.plan.as_deref(), Some("Google AI Pro"));

        let email_only =
            parse_login_status_output("Signed in as bob@corp.example.\n").expect("email only");
        assert_eq!(email_only.email.as_deref(), Some("bob@corp.example"));
        assert_eq!(email_only.plan, None);

        let payg = parse_login_status_output("Signed in as Pay-as-you-go.\n").expect("payg");
        assert_eq!(payg.email, None);
        assert_eq!(payg.plan.as_deref(), Some("Pay-as-you-go"));

        assert_eq!(
            parse_login_status_output("Error: not signed in; run 'agy login' to sign in"),
            None
        );
    }

    #[test]
    fn system_login_sync_does_not_overwrite_a_refreshed_profile_token() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let system = home.join(".gemini/antigravity-cli");
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        let source = system.join("antigravity-oauth-token");
        let dest = profile.join("antigravity-oauth-token");
        std::fs::write(
            &source,
            r#"{"access_token":"old","refresh_token":"same","expiry_date":1000}"#,
        )
        .unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&profile, &home),
            Ok(true)
        );
        let fresh = r#"{"access_token":"new","refresh_token":"same","expiry_date":2000}"#;
        std::fs::write(&dest, fresh).unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&profile, &home),
            Ok(false)
        );
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), fresh);
        let system_fresh =
            r#"{"access_token":"system-new","refresh_token":"same","expiry_date":3000}"#;
        std::fs::write(&source, system_fresh).unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&profile, &home),
            Ok(true)
        );
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), system_fresh);
        let switched = r#"{"access_token":"switched","refresh_token":"other","expiry_date":500}"#;
        std::fs::write(&source, switched).unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&profile, &home),
            Ok(true)
        );
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), switched);
    }

    #[test]
    fn sync_system_login_file_into_profile_copies_atomically_and_removes_when_signed_out() {
        let dir = tempfile::tempdir().unwrap();
        let user_home = dir.path().join("user");
        let source_dir = user_home.join(".gemini").join("antigravity-cli");
        std::fs::create_dir_all(&source_dir).unwrap();
        let profile = dir.path().join("profile");
        let acp_dir = profile.join("antigravity-acp");
        std::fs::create_dir_all(&acp_dir).unwrap();

        let source = source_dir.join("antigravity-oauth-token");
        let dest = acp_dir.join("antigravity-oauth-token");
        std::fs::write(&source, r#"{"access_token":"tok-a"}"#).unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&acp_dir, &user_home),
            Ok(true)
        );
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            r#"{"access_token":"tok-a"}"#
        );
        assert!(!dest.symlink_metadata().unwrap().file_type().is_symlink());

        // Switching account updates the copy atomically.
        std::fs::write(&source, r#"{"access_token":"tok-b"}"#).unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&acp_dir, &user_home),
            Ok(true)
        );
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            r#"{"access_token":"tok-b"}"#
        );

        // Removing the system token clears the stale copy.
        std::fs::remove_file(&source).unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&acp_dir, &user_home),
            Ok(true)
        );
        assert!(!dest.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Re-sync writes a 0600 regular file and ignores a symlink planted at the old
            // predictable temp path; concurrent callers succeed without clobbering each other.
            let trap_target = dir.path().join("trap.txt");
            std::fs::write(&trap_target, "untouched").unwrap();
            let predictable = acp_dir.join(format!(
                ".antigravity-oauth-token.tmp.{}",
                std::process::id()
            ));
            std::os::unix::fs::symlink(&trap_target, &predictable).unwrap();
            std::fs::write(&source, r#"{"access_token":"tok-c"}"#).unwrap();

            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let acp = acp_dir.clone();
                    let home = user_home.clone();
                    std::thread::spawn(move || sync_system_login_file_into_profile(&acp, &home))
                })
                .collect();
            for handle in handles {
                assert!(handle.join().unwrap().is_ok());
            }
            assert_eq!(std::fs::read_to_string(&trap_target).unwrap(), "untouched");
            assert_eq!(
                std::fs::read_to_string(&dest).unwrap(),
                r#"{"access_token":"tok-c"}"#
            );
            let mode = std::fs::symlink_metadata(&dest)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);

            // Symlink at source is refused fail-closed and does not delete existing dest.
            std::fs::remove_file(&source).unwrap();
            std::os::unix::fs::symlink(&trap_target, &source).unwrap();
            assert_eq!(
                sync_system_login_file_into_profile(&acp_dir, &user_home),
                Err(SyncSystemLoginError::UnsafePath(LEGACY_OAUTH_TOKEN_FILE))
            );
            assert_eq!(
                std::fs::read_to_string(&dest).unwrap(),
                r#"{"access_token":"tok-c"}"#
            );
        }
    }

    #[test]
    fn unified_token_is_authoritative_removes_legacy_sibling_and_fails_closed_when_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let user_home = dir.path().join("user");
        let source_dir = user_home.join(".gemini").join("antigravity-cli");
        std::fs::create_dir_all(&source_dir).unwrap();
        let profile = dir.path().join("profile");
        let acp_dir = profile.join("antigravity-acp");
        std::fs::create_dir_all(&acp_dir).unwrap();

        let legacy_src = source_dir.join(LEGACY_OAUTH_TOKEN_FILE);
        let unified_src = source_dir.join(UNIFIED_OAUTH_TOKEN_FILE);
        let legacy_dst = acp_dir.join(LEGACY_OAUTH_TOKEN_FILE);
        let unified_dst = acp_dir.join(UNIFIED_OAUTH_TOKEN_FILE);

        // Start with legacy token only.
        std::fs::write(&legacy_src, r#"{"access_token":"old-acct"}"#).unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&acp_dir, &user_home),
            Ok(true)
        );
        assert!(legacy_dst.is_file());
        assert!(!unified_dst.exists());

        // Upgrade to agy 1.5.30+ unified token while legacy still exists: unified wins and legacy
        // sibling in profile is deleted so conflicting accounts can never coexist.
        std::fs::write(
            &unified_src,
            r#"{"auth_method":"oauth","token":"new-acct","unified":true}"#,
        )
        .unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&acp_dir, &user_home),
            Ok(true)
        );
        assert!(unified_dst.is_file());
        assert!(!legacy_dst.exists());

        // GOAT 1 adoption must recognize the unified token as already signed in and NEVER copy a
        // legacy token alongside it.
        let goat1_acp = user_home
            .join(".goat")
            .join("userdata")
            .join("providers")
            .join("antigravity")
            .join(instance_key("antigravity"))
            .join("antigravity-acp");
        std::fs::create_dir_all(&goat1_acp).unwrap();
        std::fs::write(
            goat1_acp.join(LEGACY_OAUTH_TOKEN_FILE),
            r#"{"access_token":"goat1-legacy"}"#,
        )
        .unwrap();
        assert_eq!(
            crate::agents::antigravity_goat1_sign_in::adopt(
                &acp_dir,
                &[user_home.join(".goat")],
                &instance_key("antigravity"),
            )
            .unwrap(),
            crate::agents::antigravity_goat1_sign_in::Adoption::AlreadySignedIn
        );
        assert!(unified_dst.is_file());
        assert!(!legacy_dst.exists());

        // Corrupt unified source fails closed without falling back to legacy.
        std::fs::write(&unified_src, "not-json").unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&acp_dir, &user_home),
            Err(SyncSystemLoginError::CorruptToken(UNIFIED_OAUTH_TOKEN_FILE))
        );
        assert!(unified_dst.is_file());
        assert!(!legacy_dst.exists());

        // Isolated logout removes both token filenames.
        std::fs::write(&legacy_dst, r#"{"access_token":"stray"}"#).unwrap();
        assert_eq!(clear_profile_sign_in_files(&profile), 2);
        assert!(!unified_dst.exists());
        assert!(!legacy_dst.exists());
    }
}
