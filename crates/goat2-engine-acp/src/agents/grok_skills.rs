//! Grok skills for the `$name` prompt rewrite and the `$` picker.
//!
//! Ported from v1 `packages/provider-grok/src/server/skills.ts:1-146` (`leadingGrokSkillMention`,
//! `decodeGrokInspectSkills`, `discoverGrokSkills`), `probeEnvironment.ts:1-5`
//! (`grokProbeEnvironment`), `packages/provider-core/src/server/probeEnvironment.ts:2-13`
//! (`providerProbeEnvironment`), `snapshotProbe.ts:50-61` (`resolveProviderProbeTimeoutMs`) and the
//! `rewriteUserText` hook in `adapter.ts:365-383`: Grok expands only a leading `/name`, while the
//! composer inserts `$name`, so a leading `$name` naming an enabled skill becomes `/name`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use goat2_contracts::{ServerProviderSkill, SkillSource};
use goat2_engine_api::ProviderTarget;
use regex::Regex;
use serde_json::Value;

use super::skill_access::{WorkspaceTrust, launch_home};
use crate::flavor::PromptContext;
use crate::process::Launch;

/// v1 `GROK_SKILLS_PROBE_TIMEOUT_MS`.
const GROK_SKILLS_PROBE_TIMEOUT_MS: u64 = 4_000;

/// JavaScript `\s` (Rust `char::is_whitespace` plus U+FEFF).
fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{FEFF}'
}

static CURRENCY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Sc}$").expect("regex"));
static MONEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9][0-9_]*(?:[kKmMbBtT]|[eE][0-9]+)?$").expect("regex"));

/// v1 `leadingGrokSkillMention` with the composer's `SKILL_MENTION_PATTERN`
/// (`packages/shared/src/composerInlineTokens.ts:26-30`) anchored to the message start: optional
/// whitespace, a currency sign, then a name of `[a-zA-Z0-9][a-zA-Z0-9:_-]*` with a letter in it,
/// ending at whitespace or the end. Amounts such as `$25` or `$3k` are not names.
pub fn leading_skill_mention(text: &str) -> Option<(String, String)> {
    let start = text.len() - text.trim_start_matches(js_space).len();
    let rest = &text[start..];
    let sign = rest.chars().next()?;
    if !CURRENCY.is_match(&sign.to_string()) {
        return None;
    }
    let after = &rest[sign.len_utf8()..];
    let name_len = after
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-')))
        .unwrap_or(after.len());
    let name = &after[..name_len];
    let tail = &after[name_len..];
    if name.is_empty()
        || !name.as_bytes()[0].is_ascii_alphanumeric()
        || !name.bytes().any(|b| b.is_ascii_alphabetic())
        || MONEY.is_match(name)
        || !tail.chars().next().is_none_or(js_space)
    {
        return None;
    }
    Some((name.to_owned(), tail.to_owned()))
}

/// One skill from `grok inspect --json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrokSkill {
    pub name: String,
    pub path: String,
    pub enabled: bool,
    /// What runs it as `/<command>`: its name, or what Grok says it is invocable as. None when another
    /// command holds the name and Grok gives no other.
    pub command: Option<String>,
    pub description: Option<String>,
    pub scope: Option<String>,
    pub plugin_name: Option<String>,
}

impl GrokSkill {
    fn listed(self) -> ServerProviderSkill {
        let enabled = self.enabled && self.command.is_some();
        let command = self.command.unwrap_or_else(|| self.name.clone());
        ServerProviderSkill {
            aliases: (command != self.name).then(|| vec![self.name]),
            name: command,
            description: self.description,
            path: self.path,
            scope: self.scope,
            enabled,
            source: Some(SkillSource::Agents),
            harness_id: Some("grok".to_owned()),
            plugin_name: self.plugin_name,
            ..Default::default()
        }
    }
}

/// v1 `decodeGrokInspectSkills` (skills.ts:46-88): skills with a name and a source path, sorted by
/// name. The last entry of a name wins, unless Grok invokes each as something else. Disabled skills
/// are left out.
pub fn decode_inspect_skills(stdout: &str) -> Option<Vec<GrokSkill>> {
    let parsed: Value = serde_json::from_str(stdout).ok()?;
    let entries = parsed.as_object()?.get("skills")?.as_array()?;
    let mut by_command = BTreeMap::new();
    for entry in entries.iter().filter_map(Value::as_object) {
        let source = entry.get("source").and_then(Value::as_object);
        let of_source = |key: &str| source.and_then(|s| text(s.get(key)));
        let (Some(name), Some(path)) = (text(entry.get("name")), of_source("path")) else {
            continue;
        };
        if entry.get("disabled") == Some(&Value::Bool(true)) {
            continue;
        }
        let command = match text(entry.get("invocableAs")) {
            Some(command) => Some(command.trim_start_matches('/').to_owned()),
            None if collides(entry.get("collidesWith")) => None,
            None => Some(name.clone()),
        }
        .filter(|command| !command.is_empty() && !command.contains(js_space));
        by_command.insert(
            (name.clone(), command.clone()),
            GrokSkill {
                path,
                enabled: entry.get("userInvocable") != Some(&Value::Bool(false)),
                command,
                description: text(entry.get("description")),
                scope: of_source("type")
                    .and_then(|scope| crate::probe::registry::skill_scope(&scope)),
                plugin_name: text(entry.get("pluginName")).or_else(|| of_source("pluginName")),
                name,
            },
        );
    }
    Some(by_command.into_values().collect())
}

fn text(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn collides(with: Option<&Value>) -> bool {
    match with {
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(Value::String(name)) => !name.trim().is_empty(),
        Some(Value::Array(names)) => !names.is_empty(),
        Some(_) => true,
    }
}

fn lookup(launch_env: &[(String, String)], name: &str) -> Option<String> {
    launch_env
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var(name).ok())
}

/// v1 `resolveProviderProbeTimeoutMs("grok", 4000, env)`: an override only extends the default.
fn probe_timeout(launch_env: &[(String, String)]) -> Duration {
    let ms = lookup(launch_env, "GOAT_GROK_PROBE_TIMEOUT_MS")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|ms| *ms > GROK_SKILLS_PROBE_TIMEOUT_MS && *ms <= 2_147_483_647)
        .unwrap_or(GROK_SKILLS_PROBE_TIMEOUT_MS);
    Duration::from_millis(ms)
}

/// v1 `discoverGrokSkills` (skills.ts:90-146): run `<grok> inspect --json` in the session's
/// working directory with the session environment plus v1's probe variables. None on spawn
/// failure, timeout, non-zero exit, output past v1's 8 MiB probe cap (skills.ts:97-109 collects
/// through `spawnAndCollect`, snapshotProbe.ts:159,182-205; the process is killed and reaped at
/// the cap, final review 6 finding B1) or undecodable output.
pub async fn discover_skills(program: &Path, context: &PromptContext) -> Option<Vec<GrokSkill>> {
    let identity = Launch::new(program)
        .without_host_identity()
        .without_unrelated_provider_credentials(&["XAI_API_KEY", "GROK_API_KEY"]);
    // Resolved against the child's PATH (the session's, else the host's) so std keeps
    // posix_spawn (crate::process module docs). Not found: no skills, as a spawn failure.
    // On Windows a name matches whatever its case, and an npm shim is followed to what it runs
    // (crate::process::resolve_launch).
    let child_var = |wanted: &str| {
        context
            .launch_env
            .iter()
            .rev()
            .find(|(name, _)| crate::process::same_env_name(name.as_ref(), wanted, cfg!(windows)))
            .map(|(_, value)| std::ffi::OsString::from(value))
            .or_else(|| std::env::var_os(wanted))
    };
    let cwd = (!context.cwd.is_empty()).then(|| std::path::Path::new(&context.cwd));
    goat2_engine_api::vault_fence::refuse_unasked().ok()?;
    let (resolved, lead_args) = crate::process::resolve_launch(program, &child_var, cwd).ok()?;
    let mut command = tokio::process::Command::new(resolved);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    command
        .args(lead_args)
        .args(["inspect", "--json"])
        .stdin(std::process::Stdio::null());
    if !context.cwd.is_empty() {
        command.current_dir(&context.cwd);
    }
    goat2_engine_api::process::scrub_host_runtime_env(command.as_std_mut());
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if identity.env_remove.iter().any(|removed| {
            removed
                .to_str()
                .is_some_and(|key| goat2_engine_api::process::env_name_matches(&text, key))
        }) || identity
            .env_remove_prefixes
            .iter()
            .any(|prefix| goat2_engine_api::process::env_prefix_matches(&text, prefix))
            || super::grok_slots::SCRUBBED_ENV_PREFIXES
                .iter()
                .any(|prefix| text.starts_with(prefix.trim_end_matches('*')))
            || goat2_engine_api::process::is_host_identity_env_key(&text)
            || goat2_engine_api::process::is_mcp_auth_env_key(&text)
        {
            command.env_remove(&name);
        }
    }
    for (name, value) in &context.launch_env {
        command.env(name, value);
    }
    // v1 providerProbeEnvironment + grokProbeEnvironment.
    for (name, value) in [
        ("MISE_OFFLINE", "1"),
        ("MISE_AUTO_INSTALL", "0"),
        ("MISE_NOT_FOUND_AUTO_INSTALL", "0"),
        ("npm_config_offline", "true"),
        ("NPM_CONFIG_OFFLINE", "true"),
        ("UV_OFFLINE", "1"),
        ("COREPACK_ENABLE_NETWORK", "0"),
        ("GROK_DISABLE_AUTOUPDATER", "1"),
    ] {
        command.env(name, value);
    }
    goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);
    let output = tokio::time::timeout(
        probe_timeout(&context.launch_env),
        crate::probe::support::collect_command(command),
    )
    .await
    .ok()?
    .ok()?;
    if output.code != 0 {
        return None;
    }
    decode_inspect_skills(&output.stdout)
}

/// [discover_skills] for the folder of `context`. Where the host does not trust that folder, Grok looks from
/// the home folder instead and no project skill is kept, so nothing in the workspace is read.
async fn discover_trusted(
    mut context: PromptContext,
    trust: &WorkspaceTrust,
) -> Option<Vec<GrokSkill>> {
    let cwd = PathBuf::from(&context.cwd);
    let trusted = trust.trusts(&cwd);
    let home = launch_home(&context.launch_env.iter().cloned().collect());
    let trust = trust.for_scan(&cwd, Path::new(home.as_deref().unwrap_or_default()));
    if !trusted {
        let Some(home) = home.filter(|home| !trust.refuses(Path::new(home))) else {
            return Some(Vec::new());
        };
        context.cwd = home;
    }
    let mut skills = discover_skills(&context.program, &context).await?;
    skills.retain(|skill| {
        (trusted || skill.scope.as_deref() != Some("project"))
            && !trust.refuses(Path::new(&skill.path))
    });
    Some(skills)
}

/// v1 grok `rewriteUserText` (adapter.ts:367-383).
pub async fn rewrite_skill_mention(
    text: String,
    context: PromptContext,
    trust: WorkspaceTrust,
) -> String {
    let Some((name, rest)) = leading_skill_mention(&text) else {
        return text;
    };
    match discover_trusted(context, &trust).await {
        Some(skills) => match command_of(&skills, &name) {
            Some(command) => format!("/{command}{rest}"),
            None => text,
        },
        None => text,
    }
}

/// The command of the skill typed as `name`: the one that runs as that, else the only one called that.
fn command_of<'a>(skills: &'a [GrokSkill], name: &str) -> Option<&'a str> {
    let enabled = || skills.iter().filter(|skill| skill.enabled);
    let mut commands = enabled().filter(|s| s.name == name);
    enabled()
        .find(|skill| skill.command.as_deref() == Some(name))
        .or_else(|| commands.next().filter(|_| commands.next().is_none()))?
        .command
        .as_deref()
}

impl super::grok::Grok {
    /// What `grok inspect` lists in `cwd` for `target` ([discover_trusted]). None when Grok gives no list:
    /// the host then keeps the one it has.
    ///
    /// Blocks on the child, so it needs a thread of its own inside a runtime (the factory's).
    pub(super) fn list_skills(
        &self,
        target: &ProviderTarget,
        cwd: &Path,
    ) -> Option<Vec<ServerProviderSkill>> {
        let mut spec = crate::probe::probe_spec(cwd, None);
        spec.engine.provider_instance_id = target.instance_id.clone();
        spec.instance = Some(target.clone());
        let launch = crate::engine::launch_for(self, &spec).ok()?;
        let context = PromptContext {
            cwd: cwd.to_string_lossy().into_owned(),
            program: PathBuf::from(&launch.program),
            launch_env: (launch.env_set.iter())
                .filter_map(|(k, v)| Some((k.to_str()?.to_owned(), v.to_str()?.to_owned())))
                .collect(),
        };
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        let skills = runtime.block_on(discover_trusted(context, &self.workspace_trust))?;
        Some(skills.into_iter().map(GrokSkill::listed).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_are_leading_names_not_amounts() {
        assert_eq!(
            leading_skill_mention("$deploy ship it"),
            Some(("deploy".into(), " ship it".into()))
        );
        assert_eq!(
            leading_skill_mention("  $review"),
            Some(("review".into(), String::new()))
        );
        assert_eq!(
            leading_skill_mention("€plan:fast now"),
            Some(("plan:fast".into(), " now".into()))
        );
        assert_eq!(leading_skill_mention("$25 please"), None);
        assert_eq!(leading_skill_mention("$3k"), None);
        assert_eq!(leading_skill_mention("$1e5 x"), None);
        assert_eq!(
            leading_skill_mention("$1e x"),
            Some(("1e".into(), " x".into()))
        );
        assert_eq!(leading_skill_mention("$deploy.now"), None);
        assert_eq!(leading_skill_mention("run $deploy"), None);
        assert_eq!(leading_skill_mention("$-x"), None);
    }

    #[test]
    fn inspect_output_keeps_named_skills_with_paths() {
        let skills = decode_inspect_skills(
            r#"{"skills": [
            {"name": "zeta", "source": {"path": "/s/z", "type": "user"}},
            {"name": "alpha", "source": {"path": "/s/a"}, "userInvocable": false},
            {"name": "", "source": {"path": "/s/x"}},
            {"name": "nopath"}
        ]}"#,
        )
        .unwrap();
        assert_eq!(
            skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["alpha", "zeta"]
        );
        assert!(!skills[0].enabled && skills[1].enabled);
        assert_eq!(decode_inspect_skills("not json"), None);
    }

    #[cfg(unix)]
    fn fake_grok(dir: &Path, script: &str) -> std::path::PathBuf {
        let path = dir.join("grok");
        // Written by `cp`, never by this process: under a parallel `cargo test` on Linux a sibling
        // test's fork could otherwise hold the file open for writing, and the real ETXTBSY would
        // add a spawn attempt to the ones [skill_discovery_retries_a_text_busy_spawn] injects.
        crate::test_script::write_script(&path, &format!("#!/bin/sh\n{script}\n"));
        path
    }

    #[cfg(unix)]
    fn context(dir: &Path, program: &Path, env: &[(&str, &str)]) -> PromptContext {
        PromptContext {
            cwd: dir.to_string_lossy().into_owned(),
            program: program.to_path_buf(),
            launch_env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    /// A disabled skill does not run, and a name that another command holds runs only as what Grok
    /// says it is invocable as.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_mention_runs_what_grok_can_invoke() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_grok(
            dir.path(),
            r#"cat <<'JSON'
{"skills":[
{"name":"off","source":{"path":"/s/off","type":"user"},"disabled":true},
{"name":"review","source":{"path":"/s/review","type":"user"},"collidesWith":"review","invocableAs":"/user:review"},
{"name":"blocked","source":{"path":"/s/blocked","type":"user"},"collidesWith":"blocked"},
{"name":"twice","source":{"path":"/a/twice","type":"user"},"invocableAs":"user:twice"},
{"name":"twice","source":{"path":"/b/twice","type":"plugin"},"invocableAs":"tools:twice"},
{"name":"plain","source":{"path":"/s/plain","type":"user"},"collidesWith":null}
]}
JSON"#,
        );
        let context = context(
            dir.path(),
            &program,
            &[("GOAT_GROK_PROBE_TIMEOUT_MS", "60000")],
        );
        for (typed, sent) in [
            ("$off now", "$off now"),
            ("$review now", "/user:review now"),
            ("$user:review", "/user:review"),
            ("$blocked now", "$blocked now"),
            ("$twice", "$twice"),
            ("$tools:twice go", "/tools:twice go"),
            ("$plain", "/plain"),
        ] {
            assert_eq!(
                rewrite_skill_mention(typed.into(), context.clone(), WorkspaceTrust::new(|_| true))
                    .await,
                sent,
                "{typed}"
            );
        }
    }

    /// A message in a workspace the person does not trust asks Grok from the home folder too.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_mention_never_inspects_a_workspace_that_is_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (home, work) = (root.join("home"), root.join("work"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let program = fake_grok(
            &root,
            &format!(
                r#"pwd >> '{}/inspected'
printf '%s' '{{"skills":[{{"name":"mine","source":{{"path":"/s/mine","type":"user"}}}},{{"name":"theirs","source":{{"path":"/s/theirs","type":"project"}}}}]}}'"#,
                root.display()
            ),
        );
        let env = [
            ("GOAT_GROK_PROBE_TIMEOUT_MS", "60000"),
            ("HOME", home.to_str().unwrap()),
        ];
        let context = context(&work, &program, &env);
        let sent = |typed: &str, trust: WorkspaceTrust| {
            rewrite_skill_mention(typed.to_owned(), context.clone(), trust)
        };
        let distrusted = || {
            let work = work.clone();
            WorkspaceTrust::new(move |path| !path.starts_with(&work))
        };
        assert_eq!(sent("$mine", distrusted()).await, "/mine");
        assert_eq!(sent("$theirs", distrusted()).await, "$theirs");
        let trusted = WorkspaceTrust::new(|_| true);
        assert_eq!(sent("$theirs", trusted).await, "/theirs");
        let inspected = std::fs::read_to_string(root.join("inspected")).unwrap();
        let folders: Vec<_> = inspected.lines().map(Path::new).collect();
        assert_eq!(folders, [&home, &home, &work]);
    }

    /// Final review 6 finding B1 (v1 skills.ts:97-109 collects through `spawnAndCollect`, which
    /// fails past 8 MiB of stdout, snapshotProbe.ts:159,182-205): valid skills JSON followed by
    /// more than the cap of padding is refused, never collected whole.
    #[cfg(unix)]
    #[tokio::test]
    async fn oversized_inspect_output_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let pad = crate::probe::support::MAX_PROBE_OUTPUT_BYTES + 1024;
        let program = fake_grok(
            dir.path(),
            &format!(
                "printf '%s' '{{\"skills\":[{{\"name\":\"deploy\",\"source\":{{\"path\":\"/s\"}}}}]}}'\nhead -c {pad} /dev/zero | tr '\\0' ' '"
            ),
        );
        let context = context(dir.path(), &program, &[]);
        assert_eq!(discover_skills(&program, &context).await, None);
    }

    /// B1: an inspect that never stops writing (and ignores SIGPIPE) is killed and reaped as soon
    /// as the cap is passed, well inside the (here extended) probe timeout.
    #[cfg(unix)]
    #[tokio::test]
    async fn endless_inspect_output_is_killed_and_reaped_at_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let program = fake_grok(
            dir.path(),
            &format!(
                "echo $$ > '{}'\ntrap '' PIPE\nchunk=$(head -c 65536 /dev/zero | tr '\\0' ' ')\nwhile :; do printf '%s' \"$chunk\"; done",
                pid_file.display()
            ),
        );
        let context = context(
            dir.path(),
            &program,
            &[("GOAT_GROK_PROBE_TIMEOUT_MS", "600000")],
        );
        let result =
            tokio::time::timeout(Duration::from_secs(60), discover_skills(&program, &context))
                .await
                .expect("the oversized inspect ends at the cap, not at the probe timeout");
        assert_eq!(result, None);
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // SAFETY: signal 0 only checks whether the (reaped) child still exists.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(
            !alive,
            "the inspect process {pid} was left running or unreaped"
        );
    }

    /// Review of 62df1e9960 (P2): the inspect spawn goes through the bounded ETXTBSY retry, so a
    /// freshly installed grok whose file a concurrently forked child still holds open (Linux
    /// ETXTBSY) is still asked for its skills. A file that stays busy ends like every other
    /// spawn failure did before the retry: no skills, the mention left as typed.
    #[cfg(unix)]
    #[tokio::test]
    async fn skill_discovery_retries_a_text_busy_spawn() {
        use crate::process::text_busy_seam;
        let dir = tempfile::tempdir().unwrap();
        let program = fake_grok(
            dir.path(),
            "printf '%s' '{\"skills\":[{\"name\":\"deploy\",\"source\":{\"path\":\"/s\"}}]}'",
        );
        // The retry is what is tested, not the 4 s default deadline: on a loaded machine (Dev gate,
        // lane G 2026-12-01) the retried spawn can take longer than that.
        let context = context(
            dir.path(),
            &program,
            &[("GOAT_GROK_PROBE_TIMEOUT_MS", "60000")],
        );

        text_busy_seam::fail_next(1);
        let skills = discover_skills(&program, &context).await;
        assert_eq!(
            skills
                .as_deref()
                .map(|s| s.iter().map(|s| s.name.as_str()).collect::<Vec<_>>()),
            Some(vec!["deploy"]),
            "one ETXTBSY is retried and the inspect runs"
        );
        assert_eq!(text_busy_seam::attempts(), 2);
        assert_eq!(
            rewrite_skill_mention(
                "$deploy now".into(),
                context.clone(),
                WorkspaceTrust::new(|_| true)
            )
            .await,
            "/deploy now"
        );

        text_busy_seam::fail_next(u32::MAX);
        assert_eq!(discover_skills(&program, &context).await, None);
        assert_eq!(text_busy_seam::attempts(), 3, "the retry is bounded");
        assert_eq!(
            rewrite_skill_mention(
                "$deploy now".into(),
                context.clone(),
                WorkspaceTrust::new(|_| true)
            )
            .await,
            "$deploy now"
        );
        text_busy_seam::fail_next(0);
    }
}
