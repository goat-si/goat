//! Runtime configuration and user-owned custom model catalog loading for `aside-acp`.

use std::fmt;
use std::path::{Path, PathBuf};

use goat2_engine_api::aside_skills::named_account;
use goat2_secret_redaction::{redact_diagnostic, redact_exact_needles, replacement};
use serde::Deserialize;

pub const DEFAULT_ASIDE_API_URL: &str = "https://api.aside.com";
/// The local service of the Aside app, at the address its CLI has built in.
const LOCAL_ASIDE_APP: &str = "http://127.0.0.1:21420";
pub const DEFAULT_CALLER_AGENT: &str = "other";

/// Runtime configuration resolved from CLI flags and environment variables.
///
/// `Debug` redacts `api_token` so secrets never leak into logs or error messages.
#[derive(Clone, PartialEq, Eq)]
pub struct AsideAcpConfig {
    /// Path or program name of the official `aside` CLI binary.
    pub aside_bin: PathBuf,
    /// Optional official Remote Control API token (`ASIDE_API_TOKEN`).
    pub api_token: Option<String>,
    /// Official Aside cloud API base URL (`ASIDE_API_URL`, default `https://api.aside.com`).
    pub api_url: String,
    /// Optional Aside account selector (`--account`, e.g. `u0` or `u0:<profile>`).
    pub account: Option<String>,
    /// Optional Aside browser profile ID (`--profile`).
    pub profile: Option<String>,
    /// Optional Aside host ID or device name (`--host`, e.g. `local`, UUID, device name).
    pub host: Option<String>,
    /// Caller label passed to `aside exec --agent <caller>`.
    pub caller_agent: String,
    /// Directory for per-profile locks, session map, and active-session recovery journal.
    pub state_dir: PathBuf,
    /// Optional path to user-managed `models.toml` for custom providers/models in CLI mode.
    pub models_config_path: PathBuf,
    /// Aside Desktop's data folder (`ASIDE_HOME`, default `~/.aside`), read for local models only.
    pub aside_home: Option<PathBuf>,
    /// Where the Aside app of this machine listens. None where there is no such app (Linux).
    pub local_app: Option<String>,
    /// The address of the GOAT MCP server that started this bridge.
    pub goat_mcp_url: Option<String>,
}

impl fmt::Debug for AsideAcpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsideAcpConfig")
            .field("aside_bin", &self.aside_bin)
            .field("has_api_token", &self.api_token.is_some())
            .field("api_url", &self.api_url)
            .field("account", &self.account)
            .field("profile", &self.profile)
            .field("host", &self.host)
            .field("caller_agent", &self.caller_agent)
            .field("state_dir", &self.state_dir)
            .field("models_config_path", &self.models_config_path)
            .field("aside_home", &self.aside_home)
            .field("local_app", &self.local_app)
            .finish()
    }
}

impl AsideAcpConfig {
    /// Resolve configuration from environment variables and CLI arguments.
    pub fn from_env_and_args(args: &[String]) -> Self {
        let mut cfg = Self::from_env();
        let mut idx = 0;
        while idx < args.len() {
            let arg = args[idx].as_str();
            let next = |i: &mut usize| -> Option<String> {
                if *i + 1 < args.len() {
                    *i += 1;
                    Some(args[*i].clone())
                } else {
                    None
                }
            };
            match arg {
                "--aside-bin" => {
                    if let Some(val) = next(&mut idx) {
                        cfg.aside_bin = PathBuf::from(val);
                    }
                }
                "--api-url" => {
                    if let Some(val) = next(&mut idx) {
                        cfg.api_url = val.trim_end_matches('/').to_owned();
                    }
                }
                "--account" => cfg.account = next(&mut idx).filter(|s| !s.trim().is_empty()),
                "--profile" => cfg.profile = next(&mut idx).filter(|s| !s.trim().is_empty()),
                "--host" => cfg.host = next(&mut idx).filter(|s| !s.trim().is_empty()),
                "--agent" => {
                    if let Some(val) = next(&mut idx).filter(|s| !s.trim().is_empty()) {
                        cfg.caller_agent = val;
                    }
                }
                "--state-dir" => {
                    if let Some(val) = next(&mut idx) {
                        cfg.state_dir = PathBuf::from(val);
                    }
                }
                "--models-config" => {
                    if let Some(val) = next(&mut idx) {
                        cfg.models_config_path = PathBuf::from(val);
                    }
                }
                _ => {}
            }
            idx += 1;
        }
        cfg
    }

    /// A local CLI without a token, on paths nothing reads.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self {
            aside_bin: "aside".into(),
            api_token: None,
            api_url: DEFAULT_ASIDE_API_URL.to_owned(),
            account: None,
            profile: None,
            host: None,
            caller_agent: "other".to_owned(),
            state_dir: "unused".into(),
            models_config_path: "unused".into(),
            aside_home: None,
            local_app: None,
            goat_mcp_url: None,
        }
    }

    /// Resolve defaults and environment variables without CLI overrides.
    pub fn from_env() -> Self {
        let home = goat2_engine_api::home::host_home();
        let aside_bin =
            goat2_engine_api::aside_cli::find(&|name| std::env::var_os(name)).unwrap_or_default();
        let api_token = env_non_empty("ASIDE_API_TOKEN");
        let api_url = env_non_empty("ASIDE_API_URL")
            .unwrap_or_else(|| DEFAULT_ASIDE_API_URL.to_owned())
            .trim_end_matches('/')
            .to_owned();
        let account = env_non_empty("ASIDE_ACCOUNT");
        let profile = env_non_empty("ASIDE_PROFILE");
        let host = env_non_empty("ASIDE_HOST");
        let caller_agent =
            env_non_empty("ASIDE_CALLER_AGENT").unwrap_or_else(|| DEFAULT_CALLER_AGENT.to_owned());
        let state_dir = env_non_empty("ASIDE_ACP_STATE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| default_state_dir(home.as_deref()));
        let models_config_path = env_non_empty("ASIDE_ACP_MODELS_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| default_models_config_path(home.as_deref()));
        let aside_home = env_non_empty("ASIDE_HOME")
            .map(PathBuf::from)
            .or_else(|| home.as_deref().map(|dir| dir.join(".aside")));

        Self {
            aside_bin,
            api_token,
            api_url,
            account,
            profile,
            host,
            caller_agent,
            state_dir,
            models_config_path,
            aside_home,
            local_app: cfg!(any(windows, target_os = "macos")).then(|| LOCAL_ASIDE_APP.to_owned()),
            goat_mcp_url: env_non_empty(goat2_engine_api::HOST_MCP_URL_ENV),
        }
    }

    /// The API token in use. A blank one is none.
    pub fn active_token(&self) -> Option<&str> {
        self.api_token
            .as_deref()
            .map(str::trim)
            .filter(|token| !token.is_empty())
    }

    /// text without the token in use, which the CLI or the API can repeat in an error. Patterns alone miss a
    /// token of an unknown form.
    pub fn without_token(&self, text: &str) -> String {
        let scrubbed = match self.active_token() {
            Some(token) => redact_exact_needles(text, &[token], replacement()),
            None => text.to_owned(),
        };
        redact_diagnostic(&scrubbed)
    }

    /// The account the CLI is told to use. None beside a token, which names its own account: the CLI
    /// refuses the two together. A person may write U1 for u1, and the CLI is known to take the number alone.
    pub fn account_selector(&self) -> Option<&str> {
        let account = named_account(self.account.as_deref());
        let account = account.filter(|_| self.active_token().is_none())?;
        let number = account.strip_prefix('U');
        let number = number.filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
        Some(number.unwrap_or(account))
    }

    /// Whether the CLI drives the Aside of this machine.
    pub(crate) fn on_this_machine(&self) -> bool {
        self.host
            .as_deref()
            .is_none_or(|host| host.trim().eq_ignore_ascii_case("local"))
    }

    /// Names the account and profile in the recovery journal.
    pub fn profile_key(&self) -> String {
        let acct = named_account(self.account.as_deref()).unwrap_or("default");
        match self.profile.as_deref() {
            Some(prof) => format!("{acct}__{prof}"),
            None => acct.to_owned(),
        }
    }
}

/// User-authored `~/.config/aside-acp/models.toml` schema.
///
/// Only non-secret model metadata is accepted; credentials never live here.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct UserModelsFile {
    #[serde(default)]
    pub sources: Vec<UserSourceEntry>,
    #[serde(default)]
    pub models: Vec<UserModelEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UserSourceEntry {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default = "default_true")]
    pub available: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UserModelEntry {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub short_name: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub source_label: Option<String>,
    #[serde(default)]
    pub context_window_tokens: Option<u64>,
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default)]
    pub speeds: Vec<String>,
}

fn default_true() -> bool {
    true
}

/// Load optional `~/.config/aside-acp/models.toml`. Missing or malformed files degrade gracefully.
pub fn load_user_models_file(path: &Path) -> Option<UserModelsFile> {
    let raw = std::fs::read_to_string(path).ok()?;
    toml::from_str::<UserModelsFile>(&raw).ok()
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn default_state_dir(home: Option<&Path>) -> PathBuf {
    if let Some(home) = home {
        home.join(".cache").join("aside-acp")
    } else {
        std::env::temp_dir().join("aside-acp")
    }
}

fn default_models_config_path(home: Option<&Path>) -> PathBuf {
    if let Some(home) = home {
        home.join(".config").join("aside-acp").join("models.toml")
    } else {
        PathBuf::from("models.toml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_api_token() {
        let cfg = AsideAcpConfig {
            api_token: Some("secret-token-should-not-appear".to_owned()),
            account: Some("u0".to_owned()),
            ..AsideAcpConfig::for_test()
        };
        let rendered = format!("{cfg:?}");
        assert!(!rendered.contains("secret-token-should-not-appear"));
        assert!(rendered.contains("has_api_token: true"));
    }

    #[test]
    fn parses_user_models_toml() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("models.toml");
        std::fs::write(
            &path,
            r#"
[[sources]]
id = "opencodex"
label = "Opencodex"

[[models]]
id = "opencodex/gpt-6.1-terra"
name = "gpt-6.1-terra (native)"
short_name = "gpt-6.1-terra"
provider = "opencodex"
source_label = "Opencodex"
context_window_tokens = 400000
efforts = ["low", "medium", "high", "xhigh", "ultrabrowse"]
speeds = ["standard", "fast", "ultrafast"]
"#,
        )
        .expect("write models.toml");
        let parsed = load_user_models_file(&path).expect("parsed models.toml");
        assert_eq!(parsed.sources.len(), 1);
        assert_eq!(parsed.models.len(), 1);
        assert_eq!(parsed.models[0].id, "opencodex/gpt-6.1-terra");
        assert_eq!(
            parsed.models[0].speeds,
            vec!["standard", "fast", "ultrafast"]
        );
    }

    #[test]
    fn without_token_scrubs_opaque_token_and_diagnostic_patterns() {
        let cfg = AsideAcpConfig {
            api_token: Some("opaque_aside_tok_8877".to_owned()),
            ..AsideAcpConfig::for_test()
        };
        let scrubbed =
            cfg.without_token("failed with opaque_aside_tok_8877 and Bearer abcdefgh12345678");
        assert_eq!(scrubbed, "failed with [REDACTED] and Bearer [REDACTED]");

        let no_token = AsideAcpConfig {
            api_token: Some("   ".to_owned()),
            ..cfg
        };
        assert_eq!(
            no_token.without_token("err token=tok_live_12345"),
            "err token=[REDACTED]"
        );
    }
}
