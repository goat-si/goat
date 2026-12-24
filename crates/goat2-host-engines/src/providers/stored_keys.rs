//! The sign-ins an engine keeps in its own files: Pi and OpenCode in auth.json, Codex its API key.
//! Read fresh on every question, so a key changed outside GOAT is noticed.
//!
//! The values here can be raw keys. They leave only as part of [super::transfer_facts].

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::transfer_facts::text;

/// Reads a variable as the engine sees it.
pub(super) type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

#[derive(Default)]
pub(super) struct StoredKeys {
    /// The Gemini keys the engine could use from its files. None when one is there that cannot be
    /// read exactly, such as a command or a variable.
    pub gemini: Option<Vec<String>>,
    /// Names every sign-in. None when one of them cannot be told from another account's.
    pub identity: Option<Vec<String>>,
}

/// None for an engine whose files are not known here, and when they cannot be read.
pub(super) fn read(driver: &str, env: Env<'_>) -> Option<StoredKeys> {
    match driver {
        "pi" => {
            let home = match text(env("PI_CODING_AGENT_DIR").as_deref()) {
                Some(dir) => expand(&dir, env)?,
                None => home(env)?.join(".pi/agent"),
            };
            let mut keys = sign_ins(&object(&home.join("auth.json"))?, |key| {
                pi_literal(key, env)
            });
            add_pi_models(&mut keys, &object(&home.join("models.json"))?, env);
            Some(keys)
        }
        "opencode" => {
            let stored = match text(env("OPENCODE_AUTH_CONTENT").as_deref()) {
                Some(content) => serde_json::from_str(&content).ok()?,
                None => {
                    let data = match text(env("XDG_DATA_HOME").as_deref()) {
                        Some(dir) => PathBuf::from(dir),
                        None => home(env)?.join(".local/share"),
                    };
                    object(&data.join("opencode/auth.json"))?
                }
            };
            Some(sign_ins(&stored, |_| true))
        }
        _ => None,
    }
}

/// The API key Codex saved at sign-in.
pub(super) fn codex_api_key(configured_home: Option<&str>, env: Env<'_>) -> Option<String> {
    let dir = match configured_home {
        Some(dir) => expand(dir, env)?,
        None => match text(env("CODEX_HOME").as_deref()) {
            Some(dir) => PathBuf::from(dir),
            None => home(env)?.join(".codex"),
        },
    };
    text(
        object(&dir.join("auth.json"))?
            .get("OPENAI_API_KEY")?
            .as_str(),
    )
}

fn home(env: Env<'_>) -> Option<PathBuf> {
    text(env("HOME").as_deref())
        .or_else(|| text(env("USERPROFILE").as_deref()))
        .map(PathBuf::from)
}

fn expand(dir: &str, env: Env<'_>) -> Option<PathBuf> {
    match dir.strip_prefix("~/") {
        Some(rest) => Some(home(env)?.join(rest)),
        None if dir == "~" => home(env),
        None => Some(PathBuf::from(dir)),
    }
}

/// An absent file holds nothing. An unreadable one could hold anything.
fn object(path: &Path) -> Option<Map<String, Value>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).ok(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Map::new()),
        Err(_) => None,
    }
}

/// Pi runs a key that starts with an exclamation mark and fills in variables. Older versions also read
/// a plain variable name.
fn pi_literal(key: &str, env: Env<'_>) -> bool {
    !key.starts_with('!') && !key.contains('$') && env(key).is_none()
}

fn sign_ins(stored: &Map<String, Value>, literal: impl Fn(&str) -> bool) -> StoredKeys {
    let mut gemini = Some(Vec::new());
    let mut identity = Some(Vec::new());
    for (provider, entry) in stored {
        let field = |name: &str| text(entry.get(name).and_then(Value::as_str));
        let is_key = matches!(field("type").as_deref(), Some("api" | "api_key"));
        let key = field("key").filter(|key| is_key && entry.get("env").is_none() && literal(key));
        let named = match &key {
            Some(key) => Some(format!("{provider}:key:{key}")),
            None if is_key => None,
            None => field("accountId").map(|id| format!("{provider}:account:{id}")),
        };
        push(&mut identity, named);
        if provider == "google" {
            push(&mut gemini, key);
        }
    }
    StoredKeys { gemini, identity }
}

/// models.json can give any provider a key, which then wins over the stored one.
fn add_pi_models(keys: &mut StoredKeys, models: &Map<String, Value>, env: Env<'_>) {
    let providers = models.get("providers").and_then(Value::as_object);
    for (provider, entry) in providers.into_iter().flatten() {
        if !holds_credential(entry) {
            continue;
        }
        if provider == "google" {
            keys.gemini = None;
        }
        // A header can carry a key too, also one of a single model. Commands and variables are
        // unknown.
        let plain = Some(entry.to_string()).filter(|entry| !entry.contains(['$', '!']));
        push(
            &mut keys.identity,
            plain.map(|entry| format!("{provider}:models:{entry}")),
        );
        let Some(key) = entry.get("apiKey") else {
            continue;
        };
        if text(key.as_str()).is_none_or(|key| !pi_literal(&key, env)) {
            keys.identity = None;
        }
    }
}

fn holds_credential(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(name, value)| {
            matches!(name.as_str(), "apiKey" | "headers") || holds_credential(value)
        }),
        Value::Array(items) => items.iter().any(holds_credential),
        _ => false,
    }
}

/// One unknown entry makes the whole list unknown.
fn push(list: &mut Option<Vec<String>>, value: Option<String>) {
    match (list.as_mut(), value) {
        (Some(list), Some(value)) => list.push(value),
        _ => *list = None,
    }
}
