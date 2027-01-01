//! The Vault values an app is given: read when they are used, never while the Vault fence is on, and taken out of
//! everything the app answers.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::SecretPlaintext;
use goat2_contracts::goat_app::{GoatAppSecretTarget, split_app_tool};
use goat2_host_kit::settings::SettingsStore;
use goat2_host_secrets::secret_fetch::SecretScrubber;
use goat2_host_secrets::vault::{AppUse, AppValue, AppValueError};
use goat2_host_secrets::{ManagedSecretsVault, system_clock};
use goat2_host_store::apps::AppRecord;
use serde_json::Value;

use super::sidecar::Env;
use super::{AppsHub, invalid, refusal, store_refusal};
use crate::api::{ErrorCode, SurfaceError};

/// The Vault of this host, as far as apps get something from it. Every read may block.
pub struct AppVault {
    dir: PathBuf,
    pub(super) settings: Arc<SettingsStore>,
    /// Whether apps have secrets and webhooks at all. Off in every GOAT that somebody runs, and no setting turns it on:
    /// the owner has not decided yet who may use a bound secret without being asked. What has to be true before it may be
    /// on stands in `docs/design/devlog/2026-12-31-goat-apps-wave2-ctrl-bridge-core.md`.
    is_open: bool,
}

fn refused(error: AppValueError) -> Box<SurfaceError> {
    let code = match error {
        AppValueError::Vault(_) => ErrorCode::Unavailable,
        _ => ErrorCode::FailedPrecondition,
    };
    refusal(code, error.code(), &error.to_string())
}

/// What a slot with this target is used for. `origin` is the one of the app's server.
fn usage(target: GoatAppSecretTarget, origin: Option<&str>) -> AppUse<'_> {
    match target {
        GoatAppSecretTarget::RemoteMcpBearer => AppUse::Bearer(origin),
        GoatAppSecretTarget::SidecarEnv => AppUse::Program,
        GoatAppSecretTarget::WebhookHmac => AppUse::Signature,
    }
}

impl AppVault {
    pub fn new(data_dir: &Path, settings: Arc<SettingsStore>) -> Self {
        Self {
            dir: data_dir.join("secrets"),
            settings,
            is_open: false,
        }
    }

    /// With secrets and webhooks, for the tests of what apps do with them.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_secrets(data_dir: &Path, settings: Arc<SettingsStore>) -> Self {
        Self {
            is_open: true,
            ..Self::new(data_dir, settings)
        }
    }

    /// The one gate before everything apps do with secrets and webhooks. It holds for people and agents alike, and for
    /// what was bound before.
    pub(super) fn refuse_closed(&self) -> Result<(), Box<SurfaceError>> {
        if self.is_open {
            return Ok(());
        }
        let message = "This app needs a Vault secret or a webhook, and GOAT does not support either for apps yet.";
        Err(refusal(
            ErrorCode::FailedPrecondition,
            "app_secrets_not_available",
            message,
        ))
    }

    /// Whether the owner keeps the Vault closed. Settings that cannot be read may say so, too.
    pub(super) fn refuse_fenced(&self) -> Result<(), Box<SurfaceError>> {
        let is_unread = self.settings.unknown_mcp_servers().is_none();
        if !self.settings.get().vault_fence_enabled && !is_unread {
            return Ok(());
        }
        let message = "The Vault fence is on, so no app gets a secret.";
        Err(refusal(
            ErrorCode::FailedPrecondition,
            "vault_fenced",
            message,
        ))
    }

    fn with_vault<T>(
        &self,
        work: impl FnOnce(&ManagedSecretsVault) -> Result<T, AppValueError>,
    ) -> Result<T, Box<SurfaceError>> {
        self.refuse_closed()?;
        self.refuse_fenced()?;
        let vault = ManagedSecretsVault::open(&self.dir, system_clock());
        let vault = vault.map_err(|error| refused(error.into()))?;
        let done = work(&vault).map_err(refused)?;
        // The fence can come on while the Vault was read.
        self.refuse_fenced()?;
        Ok(done)
    }

    /// The value of the Vault entry `key` for one use, which stands in the Vault's history from then on.
    pub(super) fn value(
        &self,
        key: &str,
        usage: AppUse<'_>,
    ) -> Result<AppValue, Box<SurfaceError>> {
        self.with_vault(|vault| vault.resolve_for_app(key, usage))
    }

    /// The value of the Vault entry `key`, for a look that gives it to nobody and leaves no line in the history.
    pub(super) fn inspect(
        &self,
        key: &str,
        usage: AppUse<'_>,
    ) -> Result<AppValue, Box<SurfaceError>> {
        self.with_vault(|vault| vault.inspect_for_app(key, usage))
    }

    /// Writes into the Vault's history that the entry with this id was used on this machine.
    pub(super) fn record_use(&self, id: &str) -> Result<(), Box<SurfaceError>> {
        self.with_vault(|vault| Ok(vault.record_app_use(id, None)?))
    }

    /// The id of the entry the owner names for `slot`, once an app may use it there. A window lists entries by their id.
    pub(super) fn entry(
        &self,
        app: &AppRecord,
        slot: &str,
        key: &str,
    ) -> Result<String, Box<SurfaceError>> {
        let origin = app.bridge().remote_mcp.and_then(|server| server.origin());
        let target = app.manifest.secret_target(slot);
        let target = target.ok_or_else(|| invalid("the app has no secret slot of this name"))?;
        Ok(self.inspect(key, usage(target, origin.as_deref()))?.entry)
    }

    /// The name of the entry with the id or name `key`, for a person to read.
    pub(super) fn label(&self, key: &str) -> Result<String, Box<SurfaceError>> {
        let vault = ManagedSecretsVault::open(&self.dir, system_clock());
        let entries = vault.and_then(|vault| vault.list());
        let entries = entries.map_err(|error| refused(error.into()))?;
        let entry = entries.into_iter().find(|entry| entry.id == key);
        Ok(entry.map_or_else(|| key.to_owned(), |entry| entry.name))
    }

    /// The values of the variables the owner bound for the program of `app`, by name.
    pub(super) fn of_program(&self, app: &AppRecord) -> Result<Env, Box<SurfaceError>> {
        let slots = app.manifest.secrets.iter();
        let slots = slots.filter(|secret| secret.target == GoatAppSecretTarget::SidecarEnv);
        let bound = slots.filter_map(|secret| Some((&secret.slot, app.vault_key(&secret.slot)?)));
        let value = |(slot, key): (&String, &str)| {
            Ok((slot.clone(), self.value(key, AppUse::Program)?.value))
        };
        bound.map(value).collect()
    }

    /// Takes everything the owner bound for `app` out of what its server sends. An entry that cannot be read now is
    /// left out: a missing one must not keep a webhook from working.
    pub(super) fn scrubs(&self, app: &AppRecord) -> Result<Scrubs, Box<SurfaceError>> {
        let origin = app.bridge().remote_mcp.and_then(|server| server.origin());
        let slots = app.manifest.secrets.iter();
        let bound = slots.filter_map(|secret| {
            let key = app.vault_key(&secret.slot)?;
            let value = self.inspect(key, usage(secret.target, origin.as_deref()));
            value.ok().map(|value| value.value)
        });
        let bound: Vec<_> = bound.collect();
        self.refuse_fenced()?;
        Ok(Scrubs::of(&bound))
    }
}

impl AppsHub {
    /// The same for the page of an app, which an agent uses without a tool.
    pub async fn has_secrets(self: &Arc<Self>, app_id: &str) -> bool {
        let app_id = app_id.to_owned();
        let find = move |hub: &Self| {
            let app = hub.store.get(&app_id).map_err(store_refusal)?;
            Ok(!app.secret_bindings().is_empty())
        };
        self.blocking(find).await.unwrap_or(true)
    }

    /// Whether a call is about one app that the owner bound secrets for. Who may use these stays stricter than who may use
    /// an app. An app that cannot be read counts as one with secrets. The answer can be out of date once the call gets to
    /// the app, so it goes along ([super::AppUser]).
    pub async fn touches_secrets(self: &Arc<Self>, path: &str, args: &Value) -> bool {
        let Some(slug) = slug_in(path, args) else {
            return false;
        };
        let find = move |hub: &Self| {
            let app = hub.by_slug(&slug)?;
            Ok(app.is_some_and(|app| !app.secret_bindings().is_empty()))
        };
        self.blocking(find).await.unwrap_or(true)
    }

    /// The id of the app whose slug a call names ([slug_in]).
    pub async fn id_of(self: &Arc<Self>, slug: String) -> Option<String> {
        let find = move |hub: &Self| Ok(hub.by_slug(&slug)?.map(|app| app.app_id().to_owned()));
        self.blocking(find).await.ok().flatten()
    }

    fn by_slug(&self, slug: &str) -> Result<Option<AppRecord>, Box<SurfaceError>> {
        let (apps, _) = self.store.list().map_err(store_refusal)?;
        Ok(apps.into_iter().find(|app| app.manifest.slug == slug))
    }
}

/// The slug of the app whose tool a call names.
pub fn slug_in(path: &str, args: &Value) -> Option<String> {
    let named = [Some(path), args["path"].as_str(), args["query"].as_str()];
    (named.into_iter().flatten())
        .find_map(|text| Some(split_app_tool(&text.trim().to_lowercase())?.0.to_owned()))
}

/// Takes given values out of texts, in every form an answer may repeat them by accident. Whoever sends a value back in
/// pieces is not stopped by it.
#[derive(Default)]
pub struct Scrubs(Vec<SecretScrubber>);

impl Scrubs {
    pub fn of<'a>(values: impl IntoIterator<Item = &'a SecretPlaintext>) -> Self {
        let scrubber =
            |value: &SecretPlaintext| SecretScrubber::new(value.as_str().as_bytes(), None);
        Self(values.into_iter().map(scrubber).collect())
    }

    pub fn text(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for scrubber in &self.0 {
            text = scrubber.scrub_text(&text);
        }
        text
    }

    /// `value` without the values in any text, number or name of a field.
    pub fn json(&self, value: Value) -> Value {
        if self.0.is_empty() {
            return value;
        }
        match value {
            Value::String(text) => Value::String(self.text(&text)),
            Value::Number(number) => {
                let text = number.to_string();
                let scrubbed = self.text(&text);
                if scrubbed == text {
                    Value::Number(number)
                } else {
                    Value::String(scrubbed)
                }
            }
            Value::Array(items) => items.into_iter().map(|item| self.json(item)).collect(),
            Value::Object(fields) => {
                let fields = fields.into_iter();
                let scrubbed = fields.map(|(name, value)| (self.text(&name), self.json(value)));
                Value::Object(scrubbed.collect())
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use goat2_contracts::goat_app::GoatAppCaller::LocalAgent;
    use serde_json::json;

    use super::super::manage::tests::*;
    use super::super::sidecar::SidecarSpec;
    use super::*;

    #[test]
    fn a_value_leaves_no_trace_in_an_answer() {
        let (word, digits) = ("canary/of+one app", "8400123456");
        let values = [SecretPlaintext::new(word), SecretPlaintext::new(digits)];
        let scrubs = Scrubs::of(&values);
        let answer = json!({
            "content": [{"type": "text", "text": format!("got {word}, again {word}")}],
            word: {"n": 8_400_123_456_u64, "kept": 7, "url": "x?k=canary%2Fof%2Bone%20app"},
            "hex": "63616e6172792f6f662b6f6e6520617070",
            "base64": "Y2FuYXJ5L29mK29uZSBhcHA=",
        });
        let text = scrubs.json(answer).to_string();
        assert!(text.contains("got [REDACTED], again [REDACTED]"), "{text}");
        assert!(text.contains("\"kept\":7"), "{text}");
        for left in ["canary", "8400", "63616e", "Y2FuYXJ5"] {
            assert!(!text.contains(left), "{left}: {text}");
        }
        let same = json!({"n": 8_400_123_456_u64});
        assert_eq!(Scrubs::default().json(same.clone()), same);
    }

    /// A program gets the values the owner bound for it by their names, and ends when that changes or the fence comes on.
    #[tokio::test]
    async fn a_program_gets_its_secrets_and_ends_with_them() {
        let mut app = program_app();
        app["secrets"] = json!([{"slot": "API_KEY", "target": "sidecar_env"}]);
        let r = rig(&[(SHA_1, app, "v1")]);
        let bundle = r.install().await["bundleId"].clone();
        let consent = json!({"appId": "sheets", "sidecarConsent": true, "bundleId": bundle});
        r.rpc("set_permissions", consent).await.unwrap();
        let run = async || {
            r.programs();
            let ran = r.call(LocalAgent, "app.sheets.sum").await;
            (ran.is_ok(), r.programs())
        };
        assert_eq!(run().await, (true, vec!["open node".into()]));
        r.secret("KEY", &[], KEY);
        let bind = |key: Value| json!({"appId": "sheets", "slot": "API_KEY", "vaultKeyRef": key});
        r.rpc("bind_secret", bind(json!("KEY"))).await.unwrap();
        assert_eq!(r.programs(), ["stop sheets"]);
        let late = r.hub.dispatch(LATE, None, "app.sheets.sum", json!({}));
        assert_eq!(late.await.unwrap_err().reason, "app_changed");
        assert!(r.programs().is_empty());
        let with_key = format!("open node API_KEY={KEY}");
        assert_eq!(run().await, (true, vec![with_key]));
        // The Vault as a GOAT starts with it gives the same app nothing.
        let closed = AppVault::new(r.dir.path(), r.hub.parts.vault.settings.clone());
        let refused = closed.of_program(&r.hub.store.get("sheets").unwrap());
        assert_eq!(refused.unwrap_err().reason, "app_secrets_not_available");

        r.fence(true);
        let ends = async |app: &str| {
            let (start, ended) = (Instant::now(), format!("fence stops {app}"));
            while !r.programs().contains(&ended) {
                assert!(start.elapsed() < Duration::from_secs(20), "it still runs");
                tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
            }
        };
        ends("sheets").await;
        assert_eq!(run().await, (false, vec![]));
        // One that started while the fence was off for a moment, before the end of the others was done. The next change
        // of the settings finds it. A program without a secret may go on.
        for (app_id, names) in [("late", &["API_KEY"][..]), ("plain", &[])] {
            let value = |name: &&str| ((*name).to_owned(), SecretPlaintext::new(KEY));
            r.programs.running.lock().unwrap().push(SidecarSpec {
                app_id: app_id.into(),
                bundle_id: String::new(),
                command: String::new(),
                args: Vec::new(),
                idle_timeout: Duration::ZERO,
                env: names.iter().map(value).collect(),
            });
        }
        let settings = &r.hub.parts.vault.settings;
        let other = settings.update(|s| s.new_worktrees_start_from_origin ^= true);
        other.unwrap();
        ends("late").await;
        assert_eq!(r.programs.running.lock().unwrap().len(), 1);
        r.rpc("bind_secret", bind(Value::Null)).await.unwrap();
        assert_eq!(run().await, (true, vec!["open node".into()]));
        r.hub.serve(r.dir.path());
        crate::apps::AppsHub::stop(r.dir.path()).await;
        assert_eq!(r.programs(), ["close"]);
    }
}
