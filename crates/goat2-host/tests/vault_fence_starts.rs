//! Every place in the host's crates that starts a program, with the reason why an agent behind the Vault fence gains nothing
//! from it. A new start fails here until somebody has decided about it.
//!
//! This finds the places. Whether a place really asks is for the tests beside it: one word anywhere in the file is enough here, and
//! programs that a shell script names are not seen at all.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use goat2_host_testkit as _;
use regex::Regex;

enum Why {
    /// The file asks the fence before it starts.
    Asks,
    /// This file asks before it calls.
    AskedBy(&'static str),
    /// Tools of the system, by full path.
    System,
    /// A program from GOAT's own installation, which agents cannot change, or from the data folder, which they do not see.
    Own(&'static str),
    /// Not a start by the host.
    NotTheHost(&'static str),
}

use Why::{AskedBy, Asks, NotTheHost, Own, System};

const WINDOWS: Why = NotTheHost("only on Windows, which has no fence");
const COMMAND_LINE: Why = NotTheHost("the goat2 command, which a person runs");
const PEN: Why = NotTheHost("Pen, which the host starts with a PATH that agents cannot change");
const LAUNCHER: Why = Own("the launcher of the fence");
const DRIVER: Why = Own("the computer use driver and what unpacks it");
const PHONE: Why = Own("the phone helper and what unpacks it");
const WORKFLOW: Why =
    Own("the sandbox launcher, for workflow.run, which is refused to fenced agents");
const THIS_PROGRAM: Why = Own("this host's own program, or one beside it");

const STARTS: &[(&str, usize, Why)] = &[
    (
        "goat2-acp-mcp-bridge/src/lazy_stdio.rs",
        2,
        NotTheHost("the agent's program starts the bridge, behind the same fence"),
    ),
    (
        "goat2-aside-acp/src/cli.rs",
        1,
        NotTheHost(
            "aside-acp, an ACP agent, which goat2-engine-acp/src/process.rs does not start while the fence is on",
        ),
    ),
    ("goat2-aside-acp/src/goat_tools.rs", 1, System),
    (
        "goat2-aside-acp/src/remote_locality.rs",
        1,
        NotTheHost(
            "aside-acp, an ACP agent, reads macOS scutil LocalHostName/ComputerName only to verify local Remote Control host identity",
        ),
    ),
    ("goat2-engine-acp/src/agents/grok_skills.rs", 1, Asks),
    ("goat2-engine-acp/src/probe_support/exec.rs", 1, Asks),
    ("goat2-engine-api/src/macos_asks.rs", 1, System),
    ("goat2-engine-api/src/open_paths.rs", 1, System),
    ("goat2-engine-api/src/spawn_guard.rs", 1, System),
    ("goat2-engine-acp/src/process.rs", 2, Asks),
    ("goat2-engine-acp/src/registry/install.rs", 1, Asks),
    ("goat2-engine-acp/src/sign_in.rs", 1, Asks),
    (
        "goat2-engine-api/src/agent_memory_limit/imp.rs",
        2,
        Own("busctl and sleep from fixed folders of the system"),
    ),
    ("goat2-engine-api/src/vault_fence/command.rs", 1, Asks),
    (
        "goat2-engine-api/src/vault_fence/command/compile.rs",
        1,
        LAUNCHER,
    ),
    (
        "goat2-engine-api/src/vault_fence/command/probe.rs",
        1,
        LAUNCHER,
    ),
    ("goat2-engine-api/src/vault_fence/launch.rs", 1, Asks),
    ("goat2-engine-claude/src/auth/pty_unix.rs", 1, Asks),
    ("goat2-engine-claude/src/probe/control.rs", 1, Asks),
    ("goat2-engine-claude/src/process.rs", 1, Asks),
    (
        "goat2-engine-claude/src/process/orphans.rs",
        1,
        THIS_PROGRAM,
    ),
    ("goat2-engine-claude/src/project_mcp.rs", 1, Asks),
    ("goat2-engine-codex/src/process.rs", 1, Asks),
    ("goat2-engine-sdk/src/process.rs", 1, Asks),
    ("goat2-fleet/src/label.rs", 1, Asks),
    ("goat2-fleet/src/naming.rs", 1, Asks),
    ("goat2-host-assets/src/assets/app_icons/icon.rs", 2, System),
    (
        "goat2-host-assets/src/html_render/browser_capture.rs",
        1,
        AskedBy("goat2-host-assets/src/html_render/browser_install.rs"),
    ),
    (
        "goat2-host-assets/src/files/ignore_rules/git_read.rs",
        1,
        Asks,
    ),
    ("goat2-host-checkpoint/src/checkpoint/git.rs", 1, Asks),
    (
        "goat2-host-cli/src/cli/domains/doctor_machine.rs",
        1,
        COMMAND_LINE,
    ),
    (
        "goat2-host-cli/src/cli/domains/sign_in_page.rs",
        1,
        COMMAND_LINE,
    ),
    ("goat2-host-cli/src/cli/service_cmd.rs", 1, COMMAND_LINE),
    ("goat2-host-cli/src/cli/slot.rs", 1, COMMAND_LINE),
    ("goat2-host-cli/src/cli/uninstall_cmd.rs", 1, COMMAND_LINE),
    ("goat2-host-cloud/src/drivers/codex/cli.rs", 1, Asks),
    (
        "goat2-host-control-runtime/src/control/decommission/stages.rs",
        1,
        Asks,
    ),
    ("goat2-host-cua/src/cua/desktop_apps/live.rs", 3, System),
    ("goat2-host-cua/src/cua/driver/embedded_start.rs", 1, DRIVER),
    ("goat2-host-cua/src/cua/driver/linux_env.rs", 2, Asks),
    ("goat2-host-cua/src/cua/driver/macos_spawn.rs", 1, DRIVER),
    ("goat2-host-cua/src/cua/driver/stdio_start.rs", 3, DRIVER),
    ("goat2-host-cua/src/cua/helper/installer_ops.rs", 2, DRIVER),
    ("goat2-host-cua/src/cua/helper/probe.rs", 1, DRIVER),
    ("goat2-host-cua/src/cua/permissions/linux_gnome.rs", 1, Asks),
    (
        "goat2-host-cua/src/cua/permissions/linux_preflight.rs",
        2,
        Asks,
    ),
    (
        "goat2-host-cua/src/cua/permissions/macos_diagnostics.rs",
        1,
        System,
    ),
    ("goat2-host-cua/src/cua/permissions/signature.rs", 5, System),
    ("goat2-host-cua/src/cua/provision.rs", 2, DRIVER),
    (
        "goat2-host-cua/src/cua/provision/verification.rs",
        1,
        DRIVER,
    ),
    ("goat2-host-device/src/device/actions.rs", 1, Asks),
    ("goat2-host-device/src/device/emulator_port.rs", 1, Asks),
    ("goat2-host-device/src/device/local_host.rs", 2, Asks),
    ("goat2-host-device/src/device/local_host_proc.rs", 1, Asks),
    ("goat2-host-device/src/device/toolchain.rs", 1, Asks),
    (
        "goat2-host-device/src/physical_ios/native_daemon.rs",
        1,
        Asks,
    ),
    ("goat2-host-device/src/physical_ios/sidecar.rs", 1, Asks),
    (
        "goat2-host-engines/src/providers/binary_identity.rs",
        1,
        Asks,
    ),
    (
        "goat2-host-engines/src/providers/install_recipes.rs",
        2,
        AskedBy("goat2-host-engines/src/providers/install_recipes_posix.rs"),
    ),
    (
        "goat2-host-engines/src/providers/usage_ledger/pricing_catalog.rs",
        1,
        Asks,
    ),
    ("goat2-host-forge/src/forge/fenced_starts.rs", 1, Asks),
    (
        "goat2-host-forge/src/forge/native/providers/github/backend.rs",
        1,
        AskedBy("goat2-host-forge/src/forge/fenced_starts.rs"),
    ),
    ("goat2-host-kit/src/fenced_start.rs", 1, Asks),
    ("goat2-host-kit/src/keep_awake.rs", 1, Asks),
    ("goat2-host-kit/src/shell_environment.rs", 1, Asks),
    ("goat2-host-kit/src/sleep_monitor.rs", 1, Asks),
    ("goat2-host-kit/src/staging.rs", 1, System),
    ("goat2-host-kit/src/win_handle_list.rs", 1, WINDOWS),
    ("goat2-host-kit/src/wsl.rs", 1, WINDOWS),
    ("goat2-host-mcp-dispatch/src/mcp/environment.rs", 1, Asks),
    (
        "goat2-host-mcp-dispatch/src/mcp/provider_lifecycle/auth_shared.rs",
        1,
        Asks,
    ),
    ("goat2-host-mcp/src/mcp/stdio_pool/transport.rs", 1, Asks),
    ("goat2-host-media-gen/src/byos/mod.rs", 1, Asks),
    (
        "goat2-host-memory/src/memory/embed_helper.rs",
        1,
        THIS_PROGRAM,
    ),
    (
        "goat2-host-memory/src/memory/model_manager/metered.rs",
        2,
        Asks,
    ),
    ("goat2-host-mesh/src/pen_node.rs", 2, Asks),
    ("goat2-host-mesh/src/pen_supervisor/process.rs", 1, Asks),
    ("goat2-host-mesh/src/vcs_refs.rs", 1, Asks),
    ("goat2-host-projects/src/projects/clone/spawn.rs", 2, Asks),
    ("goat2-host-projects/src/projects/named.rs", 1, Asks),
    ("goat2-host-projects/src/projects/scripts/mod.rs", 1, Asks),
    (
        "goat2-host-projects/src/projects/scripts/runner.rs",
        1,
        Asks,
    ),
    ("goat2-host-projects/src/sandbox.rs", 2, WORKFLOW),
    ("goat2-host-projects/src/sandbox_capture.rs", 3, WORKFLOW),
    ("goat2-host-projects/src/windows_shell.rs", 1, WINDOWS),
    ("goat2-host-scheduler/src/gate_script.rs", 2, Asks),
    ("goat2-host-screen/src/direct_cdp/diagnostics.rs", 1, System),
    ("goat2-host-screen/src/direct_cdp/process.rs", 2, Asks),
    ("goat2-host-screen/src/screen/child.rs", 1, THIS_PROGRAM),
    ("goat2-host-screen/src/screen/engines/aside.rs", 1, Asks),
    (
        "goat2-host-screen/src/screen/engines/cli_adapter.rs",
        1,
        Asks,
    ),
    (
        "goat2-host-search/src/search/documents/helper.rs",
        1,
        THIS_PROGRAM,
    ),
    ("goat2-host-secrets/src/one_password.rs", 1, Asks),
    (
        "goat2-host-service/src/host_process.rs",
        3,
        Own("id and ls by full path, and ps only on systems without a fence"),
    ),
    ("goat2-host-service/src/host_restart.rs", 1, THIS_PROGRAM),
    ("goat2-host-service/src/service/auto_update.rs", 2, Asks),
    (
        "goat2-host-service/src/service/auto_update_detached.rs",
        4,
        Asks,
    ),
    (
        "goat2-host-service/src/service/fleet_updater/live_backend.rs",
        3,
        Asks,
    ),
    (
        "goat2-host-service/src/service/fleet_updater/live_backend_ops.rs",
        1,
        Asks,
    ),
    (
        "goat2-host-service/src/service/opencodex_child_link/forward.rs",
        1,
        Asks,
    ),
    (
        "goat2-host-service/src/service/opencodex_child_link/ocx.rs",
        1,
        Asks,
    ),
    (
        "goat2-host-service/src/service/runtime_install_windows.rs",
        1,
        WINDOWS,
    ),
    ("goat2-host-service/src/service/systemd.rs", 1, Asks),
    ("goat2-host-service/src/service/task.rs", 1, WINDOWS),
    (
        "goat2-host-service/src/service/updater/cli.rs",
        1,
        THIS_PROGRAM,
    ),
    (
        "goat2-host-service/src/service/windows_detached.rs",
        1,
        WINDOWS,
    ),
    ("goat2-host-service/src/ssh/host_key.rs", 1, Asks),
    (
        "goat2-host-service/src/ssh/host_prepare.rs",
        2,
        AskedBy("goat2-host-service/src/ssh/host_key.rs"),
    ),
    ("goat2-host-service/src/update/run.rs", 1, THIS_PROGRAM),
    (
        "goat2-host-speech/src/speech/warm_pool_worker.rs",
        1,
        THIS_PROGRAM,
    ),
    ("goat2-host-terminal/src/bg_process.rs", 2, Asks),
    (
        "goat2-host-terminal/src/terminal/fake_core/programs.rs",
        1,
        NotTheHost("the fake herdr-core, which is built for tests only"),
    ),
    (
        "goat2-host-terminal/src/terminal/service/hc_process.rs",
        2,
        Asks,
    ),
    ("goat2-host-terminal/src/terminal/ports.rs", 2, System),
    ("goat2-host-terminal/src/terminal/ssh_master.rs", 1, Asks),
    (
        "goat2-host-terminal/src/terminal/tui.rs",
        1,
        AskedBy("goat2-host-core/src/core/actor/handle_permits.rs"),
    ),
    ("goat2-host-worktree/src/worktree/git.rs", 1, Asks),
    (
        "goat2-host-worktree/src/worktree/managed_repo/pin_spawn.rs",
        1,
        Asks,
    ),
    ("goat2-host-worktree/src/worktree/setup_script.rs", 1, Asks),
    (
        "goat2-host-worktree/src/worktree/setup_script/run.rs",
        1,
        Asks,
    ),
    ("goat2-mesh/src/pen/dial.rs", 1, Asks),
    ("goat2-pen-cli/src/verbs/dashboard.rs", 2, PEN),
    ("goat2-pen-cli/src/verbs/os_service/spawn.rs", 2, PEN),
    ("goat2-pen-cli/src/verbs/os_service/system.rs", 1, PEN),
    ("goat2-pen-cli/src/verbs/os_service/task.rs", 1, PEN),
    ("goat2-pen-node/src/discovery/serve.rs", 1, PEN),
    ("goat2-phone/src/provision.rs", 3, PHONE),
    ("goat2-phone/src/sidecar.rs", 1, PHONE),
    ("goat2-phone/src/sidecar/lifecycle.rs", 2, Asks),
    ("goat2-sandbox/src/bin/goat2-sandbox-exec.rs", 1, LAUNCHER),
    (
        "goat2-sandbox/src/bin/goat2-sandbox-exec/fence.rs",
        1,
        LAUNCHER,
    ),
    (
        "goat2-sandbox/src/bin/goat2-sandbox-exec/probe.rs",
        1,
        LAUNCHER,
    ),
    ("goat2-sandbox/src/linux/bwrap_exec.rs", 1, LAUNCHER),
];

/// What a file has that asks the fence.
const ASKS: &[&str] = &[
    "vault_fence::",
    "fenced_start::",
    "fence_install::",
    "fence::open",
    "fence::confirm",
    "FencedCommand",
];

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

static TEST_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"/(tests?|[a-z0-9_]*_tests?|test_[a-z_]+)(\.rs$|/)|/bin/fake_|mock_agent|^goat2-(host-testkit|pen-testkit|parity)/").unwrap()
});
static TEST_MODULE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)^\s*#\[cfg\((all\()?test[^\n]*\n(\s*#\[[^\n]*\n)*\s*(pub(\([a-z: ]+\))? )?mod \w+ \{",
    )
    .unwrap()
});

/// The code before the first test module in the file.
fn product_code(text: &str) -> &str {
    TEST_MODULE
        .find(text)
        .map_or(text, |found| &text[..found.start()])
}

fn files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, found);
        } else if path.extension().is_some_and(|end| end == "rs") {
            found.push(path);
        }
    }
}

/// The lines that start a program, by file.
fn starts() -> BTreeMap<String, Vec<String>> {
    let root = crates();
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&root).unwrap() {
        let source = entry.unwrap().path().join("src");
        if source.is_dir() {
            files(&source, &mut found);
        }
    }
    let start = Regex::new(r"(^|[^A-Za-z])Command::new\(|\bposix_spawnp?\(").unwrap();
    let mut by_file = BTreeMap::new();
    for path in found {
        let name = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if TEST_FILE.is_match(&name) {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<String> = product_code(&text)
            .lines()
            .map(str::trim)
            .filter(|line| start.is_match(line) && !line.starts_with("//"))
            .map(str::to_owned)
            .collect();
        if !lines.is_empty() {
            by_file.insert(name, lines);
        }
    }
    by_file
}

fn asks(file: &str) -> bool {
    let text = std::fs::read_to_string(crates().join(file)).unwrap_or_default();
    ASKS.iter().any(|name| product_code(&text).contains(name))
}

#[test]
fn every_program_start_has_a_reason() {
    let found = starts();
    assert!(found.len() > 80, "{} files", found.len());
    let mut wrong = Vec::new();
    let by_path = Regex::new(r#"Command::new\("/(usr/)?s?bin/"#).unwrap();
    for (file, lines) in &found {
        let Some((_, count, why)) = STARTS.iter().find(|(name, ..)| name == file) else {
            wrong.push(format!("{file} has no reason: {lines:#?}"));
            continue;
        };
        if *count != lines.len() {
            wrong.push(format!(
                "{file} starts {} and not {count}: {lines:#?}",
                lines.len()
            ));
        }
        let holds = match why {
            Asks => asks(file),
            AskedBy(other) => asks(other),
            System => lines.iter().all(|line| by_path.is_match(line)),
            Own(reason) | NotTheHost(reason) => !reason.is_empty(),
        };
        if !holds {
            wrong.push(format!("the reason for {file} is not true: {lines:#?}"));
        }
    }
    for (file, ..) in STARTS {
        if !found.contains_key(*file) {
            wrong.push(format!("{file} starts nothing any more"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
