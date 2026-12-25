//! Codex's model provider, model catalog file and credentials store as launch settings.
//!
//! Codex 0.181 has a flag for each (`--model-provider`, `--model-catalog-file`,
//! `--auth-credentials-store`). Codex 0.180 and older exit on them but take the same settings as `-c`
//! overrides, which 0.181 still reads and calls deprecated. Launch arguments may use the flags for
//! any version: every launch gets the `-c` form ([config_form]), and a session on 0.181 or newer
//! gets the flags back ([dedicated_form]).
//! Checked with 0.180.0 and 0.181.0-alpha.18
//! (docs/design/devlog/2026-12-24-codex-claude-grok-launch-hardening.md).

use std::ffi::OsString;
use std::path::Path;

/// The first release with the dedicated flags. Its prereleases keep the `-c` form.
pub(crate) const DEDICATED_FLAGS_VERSION: &str = "0.181.0";

const MODEL_CATALOG_FILE: &str = "--model-catalog-file";
const AUTH_CREDENTIALS_STORE: &str = "--auth-credentials-store";
/// Each flag and the config key it sets.
const SETTINGS: [(&str, &str); 3] = [
    ("--model-provider", "model_provider"),
    (MODEL_CATALOG_FILE, "model_catalog_json"),
    (AUTH_CREDENTIALS_STORE, "cli_auth_credentials_store"),
];
const CREDENTIAL_STORES: [&str; 4] = ["file", "keyring", "auto", "ephemeral"];

/// One launch setting that was given as a flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Setting {
    flag: &'static str,
    key: &'static str,
    value: String,
}

impl Setting {
    /// `key="value"`. A JSON string of a name or path is also a TOML basic string.
    fn config(&self) -> OsString {
        let value = serde_json::Value::String(self.value.clone());
        format!("{}={value}", self.key).into()
    }
}

/// The arguments without the three flags, and the settings they gave (the last use of each). A
/// flag with no value, or a store Codex does not know, stays an argument: Codex names the mistake.
/// `cwd` is the launch folder, which a relative catalog path is read from.
pub(crate) fn split(args: &[OsString], cwd: &Path) -> (Vec<OsString>, Vec<Setting>) {
    let mut rest = Vec::with_capacity(args.len());
    let mut settings: Vec<Setting> = Vec::new();
    let mut index = 0;
    while let Some(word) = args.get(index) {
        index += 1;
        let Some((flag, key, inline)) = word.to_str().and_then(setting_flag) else {
            rest.push(word.clone());
            continue;
        };
        let next = args.get(index).and_then(|next| next.to_str());
        let value = match inline {
            Some(value) => Some(value),
            None => next.filter(|value| !value.starts_with('-')),
        };
        let Some(value) = value.and_then(|value| accepted(flag, value.trim(), cwd)) else {
            rest.push(word.clone());
            continue;
        };
        if inline.is_none() {
            index += 1;
        }
        settings.retain(|setting| setting.flag != flag);
        settings.push(Setting { flag, key, value });
    }
    (rest, settings)
}

fn setting_flag(word: &str) -> Option<(&'static str, &'static str, Option<&str>)> {
    SETTINGS.iter().find_map(|(flag, key)| {
        let rest = word.strip_prefix(flag)?;
        match rest.strip_prefix('=') {
            Some(value) => Some((*flag, *key, Some(value))),
            None => rest.is_empty().then_some((*flag, *key, None)),
        }
    })
}

fn accepted(flag: &str, value: &str, cwd: &Path) -> Option<String> {
    if value.is_empty() || (flag == AUTH_CREDENTIALS_STORE && !CREDENTIAL_STORES.contains(&value)) {
        return None;
    }
    if flag == MODEL_CATALOG_FILE && !cwd.as_os_str().is_empty() {
        // Joining an absolute path gives that path.
        return cwd.join(value).to_str().map(str::to_owned);
    }
    Some(value.to_owned())
}

/// The arguments with the three flags as `-c` overrides, which every Codex takes (also `codex exec` and
/// the interactive `codex`). They go last, so they win over a person's own `-c` for the same key, as the
/// flags do.
pub(crate) fn config_form(args: &[OsString], cwd: &Path) -> Vec<OsString> {
    let (mut out, settings) = split(args, cwd);
    for setting in &settings {
        out.extend(["-c".into(), setting.config()]);
    }
    out
}

/// Turns the `-c` overrides [config_form] wrote for `settings` into the dedicated flags. A person's own
/// `-c` stays: it comes earlier, and only the last equal pair is replaced.
pub(crate) fn dedicated_form(args: &mut [OsString], settings: &[Setting]) {
    for setting in settings {
        let config = setting.config();
        let written = args
            .windows(2)
            .rposition(|pair| pair[0] == "-c" && pair[1] == config);
        if let Some(at) = written {
            args[at] = setting.flag.into();
            args[at + 1] = setting.value.clone().into();
        }
    }
}

/// Whether this Codex takes the dedicated flags. An unknown version does not.
pub(crate) fn takes_dedicated_flags(version: Option<&str>) -> bool {
    version.is_some_and(|v| crate::subagent_config::at_least(v, DEDICATED_FLAGS_VERSION))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn arguments_without_the_flags_are_unchanged() {
        let args = words(&[
            "-c",
            "model_provider=\"own\"",
            "--enable",
            "x",
            "--model-providers",
        ]);
        assert_eq!(config_form(&args, Path::new("/w")), args);
    }

    #[test]
    fn the_config_form_is_stable_and_quotes_values() {
        let args = words(&[
            "--model-provider",
            "a\"b",
            "--model-catalog-file",
            "/m/c.json",
        ]);
        let once = config_form(&args, Path::new("/w"));
        assert_eq!(
            once,
            words(&[
                "-c",
                "model_provider=\"a\\\"b\"",
                "-c",
                "model_catalog_json=\"/m/c.json\""
            ])
        );
        assert_eq!(config_form(&once, Path::new("/w")), once);
    }

    #[test]
    fn a_mistake_stays_for_codex_to_name() {
        for args in [
            &["--model-provider"][..],
            &["--model-provider", "--enable", "x"],
            &["--model-provider="],
            &["--auth-credentials-store", "cloud"],
            &["--auth-credentials-store=cloud"],
        ] {
            let args = words(args);
            assert_eq!(config_form(&args, Path::new("/w")), args);
        }
    }

    #[test]
    fn only_released_0_181_and_newer_take_the_flags() {
        for (version, takes) in [
            (Some("0.180.9"), false),
            (Some("0.181.0-alpha.18"), false),
            (Some("0.181.0"), true),
            (Some("0.182.1"), true),
            (Some("not a version"), false),
            (None, false),
        ] {
            assert_eq!(takes_dedicated_flags(version), takes, "{version:?}");
        }
    }
}
