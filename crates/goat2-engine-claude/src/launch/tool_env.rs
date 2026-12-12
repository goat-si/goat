//! #5684: the commands Claude Code starts (Bash, hooks, stdio MCP servers) run through the launch's shell prefix
//! ([crate::process::orphans]), which drops the credentials Claude itself signs in with.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::LaunchOptions;
use crate::process::Launch;
use crate::process::orphans::{SHELL_PREFIX_ENV, SHELL_PREFIX_FILE, SHELL_PREFIX_NEXT_ENV};

/// Puts `prefix` and the launch's `marker` in the `env` of the launch's `--settings` (Claude's command-line settings
/// tier, above the project, local and user settings, so a repository's `.claude/settings.json` can neither swap the
/// prefix out nor give the launch's processes another marker; measured with Claude Code 2.1.346). A person's own prefix
/// (the launch arguments' `--settings`, else the instance environment, else the inherited one) is kept as
/// [SHELL_PREFIX_NEXT_ENV], which GOAT's prefix runs next; another GOAT prefix is not chained (a host an agent started
/// inherits its parent's).
pub fn route_tool_commands(
    launch: &mut Launch,
    prefix: &Path,
    marker: &str,
    options: &LaunchOptions,
) {
    let len = launch.args.len();
    let has_settings = len >= 2 && launch.args[len - 2] == "--settings";
    let mut settings: Map<String, Value> = if has_settings {
        launch.args[len - 1]
            .to_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .and_then(|value| match value {
                Value::Object(map) => Some(map),
                _ => None,
            })
            .unwrap_or_default()
    } else {
        Map::new()
    };
    let mut env = match settings.remove("env") {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let own = prefix.to_string_lossy().into_owned();
    let person = env
        .get(SHELL_PREFIX_ENV)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            options
                .env
                .iter()
                .rev()
                .find(|(key, _)| key == SHELL_PREFIX_ENV)
                .map(|(_, value)| value.clone())
        })
        .or_else(|| std::env::var(SHELL_PREFIX_ENV).ok())
        .filter(|chained| {
            !chained.trim().is_empty() && *chained != own && !is_goat_prefix(chained)
        });
    env.insert(SHELL_PREFIX_ENV.into(), json!(own));
    env.insert(
        SHELL_PREFIX_NEXT_ENV.into(),
        json!(person.unwrap_or_default()),
    );
    env.insert(crate::process::CLAUDE_CLI_MARKER_ENV.into(), json!(marker));
    settings.insert("env".into(), Value::Object(env));
    let text = Value::Object(settings).to_string();
    if has_settings {
        launch.args[len - 1] = text.into();
    } else {
        launch.args.extend(["--settings".into(), text.into()]);
    }
}

/// A launch record's prefix: `.../claude-processes/live/<marker>/shell-prefix.sh`.
fn is_goat_prefix(path: &str) -> bool {
    let path = Path::new(path);
    path.file_name()
        .is_some_and(|name| name == SHELL_PREFIX_FILE)
        && path
            .parent()
            .and_then(Path::parent)
            .is_some_and(|live| live.file_name().is_some_and(|name| name == "live"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn settings_of(launch: &Launch) -> Value {
        let len = launch.args.len();
        assert_eq!(launch.args[len - 2], "--settings");
        serde_json::from_str(launch.args[len - 1].to_str().unwrap()).unwrap()
    }

    #[test]
    fn the_prefix_goes_in_the_launch_settings_env_next_to_what_is_there() {
        let mut launch = Launch::new("claude");
        launch.args = [
            "--verbose",
            "--settings",
            r#"{"env":{"A":"1"},"permissions":{"deny":[]}}"#,
        ]
        .map(OsString::from)
        .to_vec();
        let prefix = Path::new("/data/claude-processes/live/m/shell-prefix.sh");
        route_tool_commands(&mut launch, prefix, "m", &LaunchOptions::default());
        let settings = settings_of(&launch);
        assert_eq!(settings["env"]["A"], "1");
        assert_eq!(settings["env"][SHELL_PREFIX_ENV], prefix.to_str().unwrap());
        // The launch's marker too: a project setting cannot give its processes another one.
        assert_eq!(settings["env"]["GOAT2_CLAUDE_CLI_MARKER"], "m");
        assert_eq!(settings["permissions"]["deny"], json!([]));
        assert_eq!(launch.args[0], "--verbose");
        assert_eq!(launch.args.len(), 3);

        let mut bare = Launch::new("claude");
        bare.args = vec!["--verbose".into()];
        route_tool_commands(&mut bare, prefix, "m", &LaunchOptions::default());
        assert_eq!(
            settings_of(&bare)["env"][SHELL_PREFIX_ENV],
            prefix.to_str().unwrap()
        );
    }

    #[test]
    fn a_persons_own_prefix_runs_next_by_priority_and_a_goat_prefix_is_not_chained() {
        let prefix = Path::new("/data/claude-processes/live/m/shell-prefix.sh");
        let mut options = LaunchOptions::default();
        options
            .env
            .push((SHELL_PREFIX_ENV.into(), "/opt/audit/from-instance".into()));
        let mut launch = Launch::new("claude");
        launch.args = vec![
            "--settings".into(),
            json!({"env": {SHELL_PREFIX_ENV: "/opt/audit/from-launch-args"}})
                .to_string()
                .into(),
        ];
        route_tool_commands(&mut launch, prefix, "m", &options);
        assert_eq!(
            settings_of(&launch)["env"][SHELL_PREFIX_NEXT_ENV],
            "/opt/audit/from-launch-args"
        );

        let mut launch = Launch::new("claude");
        route_tool_commands(&mut launch, prefix, "m", &options);
        assert_eq!(
            settings_of(&launch)["env"][SHELL_PREFIX_NEXT_ENV],
            "/opt/audit/from-instance"
        );

        options.env.push((
            SHELL_PREFIX_ENV.into(),
            "/outer/claude-processes/live/other/shell-prefix.sh".into(),
        ));
        let mut launch = Launch::new("claude");
        route_tool_commands(&mut launch, prefix, "m", &options);
        // Set to empty, so a project setting cannot put a prefix of its own after GOAT's either.
        assert_eq!(settings_of(&launch)["env"][SHELL_PREFIX_NEXT_ENV], "");
    }
}
