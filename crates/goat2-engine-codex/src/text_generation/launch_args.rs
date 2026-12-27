//! The person's launch arguments as a `codex exec` text request may carry them: without what adds tools,
//! plugins or MCP servers. Moved unchanged from `text_generation.rs`.

/// v1 `CODEX_NO_PLUGIN_ARGS` (:83-90): trailing overrides, because `--disable` loses to a user's
/// `-c` flags; Codex also reads the legacy connectors key for apps.
pub(super) const NO_PLUGIN_ARGS: [&str; 6] = [
    "--config",
    "features.connectors=false",
    "--config",
    "features.plugins=false",
    "--config",
    "features.apps=false",
];

/// v1 `filterLaunchArgs` (provider/codexLaunchArgs.ts:29-50): the launch arguments `codex exec`
/// (`exec` true) or `codex mcp list` take: config, feature and profile flags with their values,
/// and for exec also `--strict-config`, `--oss` and `--local-provider`.
pub(super) fn filter_launch_args(args: &[String], exec: bool) -> Vec<String> {
    const VALUE_FLAGS: [&str; 6] = ["--config", "-c", "--enable", "--disable", "--profile", "-p"];
    const INLINE: [&str; 6] = [
        "--config=",
        "-c=",
        "--enable=",
        "--disable=",
        "--profile=",
        "-p=",
    ];
    let mut kept = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let raw = &args[index];
        // v1 /^(-[cp])(?=[^=])/ -> "$1=": "-ckey=v" reads as "-c=key=v".
        let arg = match raw.strip_prefix("-c").or_else(|| raw.strip_prefix("-p")) {
            Some(rest) if !rest.is_empty() && !rest.starts_with('=') && !raw.starts_with("--") => {
                format!("{}={rest}", &raw[..2])
            }
            _ => raw.clone(),
        };
        if exec && (arg == "--strict-config" || arg == "--oss") {
            kept.push(arg);
        } else if VALUE_FLAGS.contains(&arg.as_str()) || (exec && arg == "--local-provider") {
            if let Some(value) = args.get(index + 1).filter(|v| !v.starts_with('-')) {
                kept.extend([arg, value.clone()]);
                index += 1;
            }
        } else if INLINE.iter().any(|p| arg.starts_with(p))
            || (exec && arg.starts_with("--local-provider="))
        {
            kept.push(arg);
        }
        index += 1;
    }
    kept
}

/// v1 `omitFeatureEnables` (:58-64): drops `--enable <feature>` / `--enable=<feature>` for `features`.
pub(super) fn omit_feature_enables(args: &[String], features: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if let Some(feature) = arg.strip_prefix("--enable=") {
            if !features.contains(&feature) {
                out.push(arg.clone());
            }
        } else if arg == "--enable"
            && args
                .get(index + 1)
                .is_some_and(|f| features.contains(&f.as_str()))
        {
            index += 1;
        } else {
            out.push(arg.clone());
        }
        index += 1;
    }
    out
}

const MCP_DISABLED_FEATURES: [&str; 3] = ["apps", "connectors", "plugins"];
const EXEC_DISABLED_FEATURES: [&str; 5] = ["apps", "connectors", "plugins", "hooks", "codex_hooks"];

/// v1 `codexExecLaunchArgs` (:66-69).
pub fn exec_launch_args(launch_args: &[String]) -> Vec<String> {
    omit_feature_enables(
        &filter_launch_args(launch_args, true),
        &EXEC_DISABLED_FEATURES,
    )
}

/// v1 `codexMcpListLaunchArgs` (:71-72).
pub fn mcp_list_launch_args(args: &[String]) -> Vec<String> {
    omit_feature_enables(&filter_launch_args(args, false), &MCP_DISABLED_FEATURES)
}

/// v1 `codexMcpServersOff` (:96-101): `mcp_servers={}` merges instead of replacing, so each
/// named entry is disabled; names are quoted (dotted names).
pub(super) fn mcp_servers_off(names: &[String]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let entries: Vec<String> = names
        .iter()
        .map(|name| {
            format!(
                "{}={{enabled=false}}",
                serde_json::to_string(name).unwrap_or_default()
            )
        })
        .collect();
    Some(format!("mcp_servers={{{}}}", entries.join(",")))
}

/// v1 `codexMcpServerOffFlags` (:103-106): Codex splits -c keys at the first "=" and on every
/// dot, so only names without either take a dotted flag.
pub(super) fn mcp_server_off_flags(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|name| !name.contains('.') && !name.contains('='))
        .flat_map(|name| {
            [
                "--config".to_owned(),
                format!("mcp_servers.{name}.enabled=false"),
            ]
        })
        .collect()
}
