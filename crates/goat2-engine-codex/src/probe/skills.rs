//! Skills as Codex reports them: `skills/list` for the machine and for one folder, with the names of
//! the plugins that ship them from `plugin/list`.

use std::collections::HashMap;

use goat2_contracts::{ServerProviderSkill, SkillSource};

use super::*;

const SKILLS_LIST: &str = "skills/list";
const PLUGIN_LIST: &str = "plugin/list";
/// SkillScope of a skill found in the workspace.
const WORKSPACE_SCOPE: &str = "repo";
/// The names are a detail: the skills do not wait longer for them.
const PLUGIN_LIST_TIMEOUT: Duration = Duration::from_secs(3);

/// `PluginListResponse` (schema/codex-0.180.0/v2), the fields that name a plugin.
#[derive(Deserialize)]
struct PluginList {
    marketplaces: Vec<Marketplace>,
}

#[derive(Deserialize)]
struct Marketplace {
    plugins: Vec<Plugin>,
}

#[derive(Deserialize)]
struct Plugin {
    id: String,
    name: String,
}

/// Plugin names by `PluginSummary.id`, the `pluginId` of a skill.
type PluginNames = HashMap<String, String>;

fn plugin_names(value: Value) -> PluginNames {
    let list: Option<PluginList> = serde_json::from_value(value).ok();
    list.into_iter()
        .flat_map(|list| list.marketplaces)
        .flat_map(|marketplace| marketplace.plugins)
        .filter(|plugin| !plugin.name.trim().is_empty())
        .map(|plugin| (plugin.id, plugin.name))
        .collect()
}

/// A plugin the list does not name is known by the part of its id before the marketplace.
fn plugin_name(id: &str, names: &PluginNames) -> String {
    let from_id = || id.rsplit_once('@').map_or(id, |(name, _)| name).to_owned();
    names.get(id).cloned().unwrap_or_else(from_id)
}

fn plugin_id(skill: &Value) -> Option<&str> {
    let id = skill.get("pluginId")?.as_str()?.trim();
    (!id.is_empty()).then_some(id)
}

/// Whether Codex may pick the skill without being asked. Codex 0.180.0 does not report it.
fn allows_implicit_invocation(skill: &Value) -> Option<bool> {
    [Some(skill), skill.get("policy")]
        .into_iter()
        .flatten()
        .flat_map(|at| {
            ["allowImplicitInvocation", "allow_implicit_invocation"].map(|key| at.get(key))
        })
        .flatten()
        .find_map(Value::as_bool)
}

pub(crate) fn parse_skills_list(
    value: &Value,
    cwd: &str,
) -> Result<Vec<ServerProviderSkill>, String> {
    parse_skills(value, cwd, &PluginNames::new())
}

fn parse_skills(
    value: &Value,
    cwd: &str,
    plugins: &PluginNames,
) -> Result<Vec<ServerProviderSkill>, String> {
    let entries = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or("invalid skills/list response")?;
    let selected: Vec<&Value> = if let Some(entry) = entries
        .iter()
        .find(|entry| entry.get("cwd").and_then(Value::as_str) == Some(cwd))
    {
        vec![entry]
    } else {
        entries.iter().collect()
    };
    let mut skills = Vec::new();
    for entry in selected {
        for skill in entry
            .get("skills")
            .and_then(Value::as_array)
            .ok_or("invalid skills/list entry")?
        {
            let required = |field: &str| {
                skill
                    .get(field)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
                    .ok_or("invalid skill")
            };
            let optional = |value: Option<&Value>| {
                value
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
            };
            let interface = skill.get("interface");
            skills.push(ServerProviderSkill {
                name: required("name")?,
                path: required("path")?,
                enabled: skill
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or("invalid skill enabled")?,
                description: optional(skill.get("description")),
                scope: optional(skill.get("scope")),
                display_name: optional(interface.and_then(|v| v.get("displayName"))),
                short_description: optional(skill.get("shortDescription"))
                    .or_else(|| optional(interface.and_then(|v| v.get("shortDescription")))),
                // Only the person starts it. It stays callable, so `user_invocable` is not touched.
                user_invocation_only: (allows_implicit_invocation(skill) == Some(false))
                    .then_some(true),
                source: Some(SkillSource::Codex),
                harness_id: Some("codex".into()),
                plugin_name: plugin_id(skill).map(|id| plugin_name(id, plugins)),
                ..Default::default()
            });
        }
    }
    Ok(skills)
}

pub(super) fn sanitize_skill_paths(
    skills: &mut [ServerProviderSkill],
    redactor: &Redactor,
) -> Result<(), goat2_engine_api::EngineError> {
    use goat2_engine_api::EngineError;
    for skill in skills {
        if redactor.mentions(&skill.name) {
            return Err(EngineError::Unavailable(
                "Codex returned an invalid skill name.".into(),
            ));
        }
        if redactor.mentions(&skill.path) {
            let plugin = skill.path.contains("/plugins/");
            skill.path = format!(
                "codex://skill/{}",
                url::form_urlencoded::byte_serialize(skill.name.as_bytes()).collect::<String>()
            );
            if skill.scope.is_none() || plugin {
                skill.scope = Some(if plugin { "plugin" } else { "user" }.into());
            }
        }
        skill.description = skill.description.take().map(|value| redactor.apply(&value));
        skill.scope = skill.scope.take().map(|value| redactor.apply(&value));
        skill.display_name = skill
            .display_name
            .take()
            .map(|value| redactor.apply(&value));
        skill.plugin_name = skill.plugin_name.take().map(|value| redactor.apply(&value));
        skill.short_description = skill
            .short_description
            .take()
            .map(|value| redactor.apply(&value));
    }
    Ok(())
}

/// The skills of `cwd`. Err: Codex did not answer, or not with a list.
async fn read_skills(
    conn: &Connection,
    cwd: &str,
    deadline: Instant,
    plugins: Plugins,
) -> Result<Vec<ServerProviderSkill>, ReadError> {
    let params = json!({"cwds": [cwd], "forceReload": true});
    let listed = timeout_at(deadline, conn.request_value(SKILLS_LIST, &params))
        .await
        .map_err(|_| ReadError::TimedOut)?
        .map_err(|_| ReadError::Failed)?;
    let plugins = if plugins == Plugins::Named && names_a_plugin(&listed) {
        read_plugin_names(conn, cwd, deadline).await
    } else {
        PluginNames::new()
    };
    parse_skills(&listed, cwd, &plugins).map_err(|_| ReadError::Invalid)
}

/// Whether the plugins that ship skills are asked for their names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Plugins {
    Named,
    Unnamed,
}

enum ReadError {
    TimedOut,
    Failed,
    Invalid,
}

fn names_a_plugin(listed: &Value) -> bool {
    let entries = listed.get("data").and_then(Value::as_array);
    entries
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("skills")?.as_array())
        .flatten()
        .any(|skill| plugin_id(skill).is_some())
}

/// Local marketplaces only: the remote catalog would add a download to every check. A Codex that does not
/// answer leaves the ids to name the plugins.
async fn read_plugin_names(conn: &Connection, cwd: &str, deadline: Instant) -> PluginNames {
    let params = json!({"cwds": [cwd], "marketplaceKinds": ["local"]});
    let deadline = deadline.min(Instant::now() + PLUGIN_LIST_TIMEOUT);
    match timeout_at(deadline, conn.request_value(PLUGIN_LIST, &params)).await {
        Ok(Ok(value)) => plugin_names(value),
        _ => PluginNames::new(),
    }
}

pub(super) async fn machine_skills(
    conn: &Connection,
    cwd: &Path,
    deadline: Instant,
    redact: &Redactor,
) -> (Option<Vec<ServerProviderSkill>>, bool) {
    let read = read_skills(conn, &cwd.to_string_lossy(), deadline, Plugins::Named).await;
    let skills = read.ok().and_then(|mut skills| {
        sanitize_skill_paths(&mut skills, redact).ok()?;
        Some(skills)
    });
    let failed = skills.is_none();
    (skills, failed)
}

/// Read workspace skills from the instance's own app-server without sending a prompt.
pub async fn probe_workspace(
    own: &CodexEngineOptions,
    target: &ProviderTarget,
    cwd: &str,
) -> Result<goat2_engine_api::WorkspaceProbeResult, goat2_engine_api::EngineError> {
    let (mut skills, redactor) = list_skills(own, Some(target), cwd, Plugins::Named).await?;
    sanitize_skill_paths(&mut skills, &redactor)?;
    Ok(goat2_engine_api::WorkspaceProbeResult {
        slash_commands: None,
        slash_commands_pending: false,
        skills: Some(skills),
        checked_at: rfc3339_now(),
    })
}

/// The skills [probe_workspace] lists, with the paths Codex knows them by. Those can name the
/// instance's private home, so they go back to Codex only.
pub(crate) async fn own_skills(
    own: &CodexEngineOptions,
    target: Option<&ProviderTarget>,
    cwd: &str,
) -> Result<Vec<ServerProviderSkill>, goat2_engine_api::EngineError> {
    let (skills, _) = list_skills(own, target, cwd, Plugins::Unnamed).await?;
    Ok(skills)
}

/// Leaves out the skills of a workspace the host does not trust, also where a skill of the person links
/// into one. Codex 0.180.0 lists them whatever its own trust setting says.
fn drop_untrusted(
    skills: &mut Vec<ServerProviderSkill>,
    trust: Option<&crate::WorkspaceTrust>,
    cwd: &str,
) {
    // The path as written, and where it leads.
    let both = |path: &Path| {
        let real = std::fs::canonicalize(path).ok();
        let real = real.map(|real| goat2_engine_api::verbatim::plain_path(&real).into_owned());
        std::iter::once(path.to_path_buf())
            .chain(real)
            .collect::<Vec<_>>()
    };
    let Some(trust) = trust else {
        // Nobody said, so nothing of the session's own project counts.
        let project = both(project_of(Path::new(cwd)));
        skills.retain(|skill| {
            let paths = both(Path::new(&skill.path));
            let inside = |path: &PathBuf| project.iter().any(|root| path.starts_with(root));
            !is_of_workspace(skill) && !paths.iter().any(inside)
        });
        return;
    };
    let trusts = |path: &Path| both(path).iter().all(|path| trust.is_trusted(path));
    let workspace = trusts(Path::new(cwd));
    skills.retain(|skill| (workspace || !is_of_workspace(skill)) && trusts(Path::new(&skill.path)));
}

fn is_of_workspace(skill: &ServerProviderSkill) -> bool {
    skill.scope.as_deref() == Some(WORKSPACE_SCOPE)
}

/// The repository `cwd` is in, or `cwd` itself.
fn project_of(cwd: &Path) -> &Path {
    let repository = cwd.ancestors().find(|folder| folder.join(".git").exists());
    repository.unwrap_or(cwd)
}

async fn list_skills(
    own: &CodexEngineOptions,
    target: Option<&ProviderTarget>,
    cwd: &str,
    plugins: Plugins,
) -> Result<(Vec<ServerProviderSkill>, Redactor), goat2_engine_api::EngineError> {
    use goat2_engine_api::EngineError;
    // The home can be on a disk that does not answer, and the caller has a deadline.
    let (host, instance, folder) = (own.clone(), target.cloned(), PathBuf::from(cwd));
    let prepared = tokio::task::spawn_blocking(move || {
        let layout = instance_layout(&host, instance.as_ref());
        if let Some(layout) = layout.as_ref() {
            materialize(layout)?;
        }
        let launch = instance.as_ref().and_then(|target| target.launch.as_ref());
        let options = instance_options(&host, launch);
        let redactor = Redactor::for_layout(layout.as_ref());
        let launch = base_launch(&options, &options.program, folder, layout.as_ref());
        Ok::<_, String>((options, redactor, launch))
    });
    let (options, redactor, mut launch) = (prepared.await.ok())
        .and_then(Result::ok)
        .ok_or_else(|| EngineError::Unavailable("Could not prepare provider home.".into()))?;
    launch.kill_grace = FORCE_KILL_AFTER;
    fence::set(&mut launch, own, target, Purpose::Helper)
        .map_err(|reason| EngineError::Unavailable(redactor.diagnostic(&reason)))?;
    let mut attempts = crate::program_fallback::ProgramAttempts::new(&launch);
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let answer = loop {
        let Some(candidate) = attempts.next() else {
            unreachable!("first attempt always exists")
        };
        let mut child = match ChildProcess::start(&candidate).await {
            Ok(child) => child,
            Err(_) => {
                attempts.failed("could not start");
                if attempts.has_more() {
                    continue;
                }
                return Err(EngineError::Unavailable(format!(
                    "Could not start Codex workspace probe.{}",
                    attempts.tried_suffix()
                )));
            }
        };
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            child.terminate_group().await;
            return Err(EngineError::Unavailable(
                "Codex workspace probe has no stdio.".into(),
            ));
        };
        let (conn, mut inbound) =
            Connection::start_with(stdin, stdout, None, options.transport.clone());
        let drain = tokio::spawn(async move { while inbound.recv().await.is_some() {} });
        let mut closed = false;
        let exchange = async {
            probe_initialize(&conn, &options, &mut closed)
                .await
                .map_err(|_| ReadError::Failed)?;
            attempts.started();
            conn.notify(methods::INITIALIZED, &Value::Null)
                .map_err(|_| ReadError::Failed)?;
            read_skills(&conn, cwd, deadline, plugins).await
        };
        let answer = timeout_at(deadline, exchange).await;
        conn.close_input();
        child.terminate_group().await;
        drain.abort();
        if closed {
            attempts.closed(None);
            if attempts.has_more() {
                continue;
            }
            return Err(EngineError::Unavailable(format!(
                "Codex workspace discovery failed.{}",
                attempts.tried_suffix()
            )));
        }
        break answer;
    };
    let read = answer.unwrap_or(Err(ReadError::TimedOut));
    let mut skills = read.map_err(|error| {
        let reason = match error {
            ReadError::TimedOut => "Codex workspace discovery timed out.",
            ReadError::Failed => "Codex workspace discovery failed.",
            ReadError::Invalid => "Codex returned invalid skills.",
        };
        EngineError::Unavailable(reason.into())
    })?;
    let (trust, folder) = (own.workspace_trust.clone(), cwd.to_owned());
    let skills = tokio::task::spawn_blocking(move || {
        drop_untrusted(&mut skills, trust.as_ref(), &folder);
        skills
    })
    .await
    .map_err(|_| EngineError::Unavailable("Codex workspace discovery failed.".into()))?;
    Ok((skills, redactor))
}
