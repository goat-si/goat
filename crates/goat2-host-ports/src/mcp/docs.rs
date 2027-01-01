//! `docs.search` (`goat_docs_search`) and `docs.read` (`goat_docs_read`): the arguments (the router
//! validates with them), the bundled guide catalog, and the host-free search and read logic over the
//! bundled guides and the caller's `<workspace>/docs/` folder (the logic moved from goat2-host-core
//! `mcp/docs.rs`, host-core extraction Wave E). goat2-host-core keeps only the `Host` entrypoints.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use goat2_host_kit::anchored::EntryKind;
use goat2_host_kit::data_folders::FolderRefusal;
use goat2_host_kit::fenced_files::{FenceRule, FencedCaller, FencedFolder, VAULT_FENCE_REASON};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{ErrorCode, SurfaceResult};
use crate::mcp::control_extended::invalid_params;
use crate::mcp::workspace_path::PrivateData;

#[cfg(all(test, unix))]
mod fenced_tests;
mod read;
mod search;
#[cfg(test)]
mod tests;

pub use read::{read_doc, read_doc_for};
pub use search::{search_docs, search_docs_for};

/// Scope filter for `docs.search`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocsScope {
    #[default]
    All,
    Bundled,
    Workspace,
}

impl DocsScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Bundled => "bundled",
            Self::Workspace => "workspace",
        }
    }
}

/// `docs.search` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsSearchArgs {
    pub query: String,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub scope: Option<DocsScope>,
    #[serde(default)]
    pub cursor: Option<String>,
}

/// `docs.read` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsReadArgs {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub section: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub start_line: Option<u32>,
    #[serde(default)]
    pub max_lines: Option<u32>,
    #[serde(default)]
    pub max_bytes: Option<u32>,
}

/// One statically bundled documentation page served by `docs.search` / `docs.read` (and for user
/// guides, by `GET /help/docs`).
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundledDoc {
    pub path: &'static str,
    pub title: &'static str,
    pub content: &'static str,
}

/// Static allowlist of plain-language user guides served by `GET /help/docs` as well as
/// `docs.search` / `docs.read`.
pub const USER_GUIDE_DOCS: &[BundledDoc] = &[
    BundledDoc {
        path: "bundled/connecting-computers.md",
        title: "Connecting Computers and Mobile Devices",
        content: include_str!("../../../../docs/user-guides/connecting-computers.md"),
    },
    BundledDoc {
        path: "bundled/bots-and-threads.md",
        title: "Bots, Threads, and Background Tasks",
        content: include_str!("../../../../docs/user-guides/bots-and-threads.md"),
    },
    BundledDoc {
        path: "bundled/global-instructions.md",
        title: "Global Instructions and Memory",
        content: include_str!("../../../../docs/user-guides/global-instructions.md"),
    },
    BundledDoc {
        path: "bundled/reporting-problems.md",
        title: "Reporting a Problem and Sharing Redacted Diagnostics",
        content: include_str!("../../../../docs/user-guides/reporting-problems.md"),
    },
];

pub const BUNDLED_DOCS: &[BundledDoc] = &[
    BundledDoc {
        path: "bundled/getting-started.md",
        title: "Getting Started with GOAT",
        content: r#"# Getting Started with GOAT

GOAT coordinates coding threads, isolated git worktrees, provider runtimes, and host-managed tools from a single local or fleet host.

## Core Features

- **Projects**: Each project points to a local repository workspace root and may carry a checked-in `goat.json` configuration file.
- **Bots, Threads, and Delegated Tasks**: Talk to GOAT Bot or member bots, run threads in the shared checkout or isolated managed git worktrees, and delegate parallel background worker tasks (see `bundled/bots-and-threads.md`).
- **Global Instructions and Memory**: Set standing rules across all bots and threads in **Settings → General → Global Instructions** (`MEMORY.md`, see `bundled/global-instructions.md`).
- **Agent MCP Surface**: Agents discover capabilities with `goat_describe` (`surface.describe`) and invoke paths with `goat_call` (`surface.call`).
- **Multi-Machine Fleet**: Pair computers and mobile devices in **Settings → Machines → Add a machine** (see `bundled/connecting-computers.md`).
- **In-App Problem Reports**: Export redacted diagnostics and optional redacted transcripts via **Report a problem** without needing GitHub (see `bundled/reporting-problems.md`).

## First Steps

1. Inspect projects with `project.list` or `project.read`.
2. Check host readiness with `environment.read`, `provider.list`, and `host.status`.
3. Search built-in and workspace guides with `docs.search`, list all guides with `docs.read {}`, and open full pages or sections with `docs.read`.
"#,
    },
    BundledDoc {
        path: "bundled/connecting-computers.md",
        title: "Connecting Computers and Mobile Devices",
        content: include_str!("../../../../docs/user-guides/connecting-computers.md"),
    },
    BundledDoc {
        path: "bundled/bots-and-threads.md",
        title: "Bots, Threads, and Background Tasks",
        content: include_str!("../../../../docs/user-guides/bots-and-threads.md"),
    },
    BundledDoc {
        path: "bundled/global-instructions.md",
        title: "Global Instructions and Memory",
        content: include_str!("../../../../docs/user-guides/global-instructions.md"),
    },
    BundledDoc {
        path: "bundled/reporting-problems.md",
        title: "Reporting a Problem and Sharing Redacted Diagnostics",
        content: include_str!("../../../../docs/user-guides/reporting-problems.md"),
    },
    BundledDoc {
        path: "bundled/moving-from-goat1.md",
        title: "Moving Your GOAT 1 Threads to GOAT 2",
        content: include_str!("../../../../docs/user-guides/moving-from-goat1.md"),
    },
    BundledDoc {
        path: "bundled/connector-packages.md",
        title: "Connecting Your Own Service",
        content: include_str!("../../../../docs/user-guides/connector-packages.md"),
    },
    BundledDoc {
        path: "bundled/setup-and-configuration.md",
        title: "Setup and Configuration",
        content: r#"# Setup and Configuration

GOAT stores host state under a dedicated data directory and reads optional per-repository configuration from `goat.json`.

## Host Initialization

- **Data Directory**: Holds host settings, thread state, logs, managed worktrees (unless overridden by `worktreesDirectory`), and durable idempotency records. It is kept private and excluded from workspace file reads.
- **Project Registration**: Register a local repository with `project.create` or inspect existing projects with `project.list` and `project.read`.
- **Workspace Modes**: Threads run either in `local` mode (directly in the project root) or `worktree` mode (in an isolated git worktree managed by GOAT).

## Repository Configuration

- **`goat.json`**: Checked into the repository root to declare team defaults such as execution mode, submodule updates, sparse excludes, symlinked directories, build outputs, and project setup scripts (see `bundled/worktrees.md` for every field).
- **`.worktreeinclude`**: Optional gitignore-style list of ignored local config files (such as `.env.local`) to copy into new worktrees while skipping build directories.

## Verifying Setup

1. Run `environment.read` to verify OS details, CPU count, workspace detection, and available toolchains (`git`, `rustc`, `cargo`, `node`, `pnpm`, `python3`).
2. Run `provider.list` and `provider.check` to verify at least one provider runtime is enabled and healthy.
3. Run `host.status` to confirm disk space and host pressure are healthy before launching worktrees.
"#,
    },
    BundledDoc {
        path: "bundled/providers.md",
        title: "Providers and Model Configuration",
        content: r#"# Providers and Model Configuration

GOAT abstracts coding-agent runtimes behind configured provider instances so threads and delegated tasks can select an appropriate provider and model.

## Discovering Providers

- `provider.list`: Lists configured provider instances, their availability, enabled state, and supported models. Each instance is one account, with its name, whether it is its provider's default, and whether it can take work. Pass an optional `search` filter to narrow results, `host` for another machine, or `allHosts: true` for every bound machine.
- `provider.check`: Runs a live readiness check against a configured provider instance and reports whether binaries, authentication, and runtime prerequisites are healthy.

## Managing Defaults and Availability

- `provider.set_enabled`: Enables or disables a provider instance on the host (requires `providers.manage` capability and a `clientRequestId`).
- `provider.set_default`: Sets the default provider instance used when a thread or task omits explicit model selection.
- `provider.use`: Sets the default account of one provider: the account its new work uses when the work names none. Threads of its other accounts that run or stopped at a limit move to it, unless the person chose otherwise.
- `provider.update`: Names, pauses or orders accounts (`displayName`, `paused`, `accountOrder`), and sets `enabled` and `codeMode`. `shareActiveThreadMcp` lets the `goat2` MCP server of an Aside account act as the GOAT thread whose turn is running; turning it on asks a person outside a full-access run that traces back to one.

## New Machines

- A newly joined machine turns on only the built-in providers installed on it. One that is not installed stays off (`enabled: false`, `installed: false`) and turns on by itself at the next check after it is installed. Once a person turns a provider on or off, GOAT keeps that choice.
- In `host.status`, a switched-on provider that still needs setup reports `needs: "install"` or `needs: "sign_in"` next to its `status`; these are setup steps, not failures.

## Selecting Models per Thread

- Pass `modelSelection` (`instanceId`, `model`, and optional `options`) to `thread.launch`, or `target` (`providerInstanceId`, `model`, `options`) to `task.create` and `thread.start`, to pin a specific provider instance and model. Example: `task.create` with `target:{providerInstanceId:"codex", model:"gpt-6.1-terra", options:[{id:"reasoningEffort", value:"xhigh"}]}`; `thread.launch` with `modelSelection:{instanceId:"codex", model:"gpt-6.1-terra", options:[...]}`. Each tool also accepts the other's provider field as an alias (`target.instanceId`, `modelSelection.providerInstanceId`); sending both with different values is refused.
- Naming an account pins only that thread or task and changes no setting. A paused account is refused (`account_paused`), as is one whose sign-in the provider closed (`account_closed`) and, when a run starts at once, one that is signed out (`provider_unavailable`). Without one, the machine that runs the work uses the default account of the provider, or the next one when that is paused, off or signed out. It also moves past an account whose limits are used up or whose new sign-in is still being checked, unless the person turned `automaticAccountSwitching` off (it is on by default). Then the start is refused. `driver` names another provider than your own. Paid API key accounts, and accounts whose kind is not known yet, are not picked while a subscription is signed in. `no_open_account` says why each account is closed.
- When a provider check fails, inspect the reported reason before launching threads against that instance.
"#,
    },
    BundledDoc {
        path: "bundled/fleet-and-remote.md",
        title: "Connections, Fleet Hosts, and Remote Mesh",
        content: r#"# Connections, Fleet Hosts, and Remote Mesh

GOAT connects bound peer machines across a private overlay mesh or direct HTTPS/SSH links so work can be inspected and dispatched across hosts. For the plain-language step-by-step pairing guide (no SSH needed for desktop-to-desktop GOAT pairing), see `bundled/connecting-computers.md`.

## Peer Connections and Trust

- `machine.status`: Lists bound peer machines, reachability, transport state, and cryptographic identity trust status.
- `machine.connect`: Initiates or refreshes a connection to a peer host endpoint.
- `machine.trust`: Trusts a new peer identity or an identity key change: directly in a person's full-access run, otherwise after a person approves it.
- `machine.forget`: Removes a previously bound peer machine from local trust state.

## Inspecting Fleet Capacity

- `host.status`: Returns local and peer reachability, pressure levels, CPU/memory/disk metrics, and optional placement rankings when `placement` filters are provided.
- `ssh.host_list` / `ssh.host_status`: Lists configured SSH host aliases and checks reachability for remote dispatch.

## Remote Execution

- Pass `host` to supported dispatch paths such as `thread.launch`, `thread.read`, `thread.status`, or `thread.send`, or invoke `ssh.thread_launch` to launch work on a peer host.
- Identity changes and untrusted peer endpoints are refused until trusted through `machine.trust`.

## Sending Files and Images

- `thread.send`, `thread.launch`, `thread.start`, `task.create` and `origin.report` take `attachments`: up to 8 absolute paths of files on this machine. Images (PNG, JPEG, GIF, WebP) arrive as images, anything else as files; the receiving thread's message (for a report, the report that wakes the origin thread) carries them.
- Only files inside the calling thread's workspace or worktree, its thread folder (`<data>/threads/<thread>/`, including `blobs/` and `artifacts/`) and its scratch folder (`GOAT_SCRATCH`) are sent. Links are never followed, secret-like files (`.env`, keys, credential stores, `.git`) and GOAT's own records in the thread folder (`goat.jsonl`, `card.json`, `checkpoints/`, `uploads/`, dot files) are refused, and the caps are 10 MB per image and 50 MB per file. Copy a file into the workspace, thread folder or scratch folder first, and archive a folder (`tar`, `zip`) before sending it.
- One refused path refuses the whole call and nothing is sent. A retry with the same `clientRequestId` sends nothing again.
- Attachments to a thread on another machine need GOAT 2 there to take them; an older machine answers `remote_outdated` before anything is sent.

## Moving Artifacts Between Machines

- `artifact.pull {host, threadId, path, clientRequestId}` copies one file (up to 1 GiB) of a thread on a linked machine into this thread's `artifacts/` folder and answers its local `path`, `sizeBytes` and `sha256`. The other machine serves only files inside that thread's workspace or worktree, its thread folder and its scratch folder, for a thread this thread launched there (or any thread on a full peer).
- `artifact.push {host, threadId, path, clientRequestId}` copies one file of this thread into the `artifacts/` folder of a thread on a linked machine that this thread may write, and answers the remote `path` and `sha256`. Nothing is posted to that thread; send it the path with `thread.send`.
- Both check SHA-256, refuse folders (archive them first), links and secret-like files, and keep 10 GiB free on the receiving volume. A pull that stopped resumes when called again; a file that changed while it was copied answers `artifact_changed`. A name already taken by other bytes gets a `-N` suffix; the same bytes answer the file already there. An older machine answers `remote_outdated` before anything is sent.
"#,
    },
    BundledDoc {
        path: "bundled/settings-and-environment.md",
        title: "Settings, Usage, and Environment Inspection",
        content: r#"# Settings, Usage, and Environment Inspection

Agents can inspect host runtime characteristics, usage aggregates, and allowlisted configuration without accessing secrets.

## Environment and Toolchains

- `environment.read`: Reports OS family/name/arch, safe machine hostname, host crate version, CPU count, workspace status, and bounded `--version` probes for allowlisted toolchains (`git`, `rustc`, `cargo`, `node`, `pnpm`, `python3`). Pass `includeToolchains: false` to skip toolchain probes.

## Host Settings and Global Instructions

- `environment.settings_read`: Reads host settings and reports which keys are a person's choice. Saved secrets are never shown.
- `environment.settings_update`: Applies allowlisted settings patches with `clientRequestId` and `settings.write` authorization.
- `control.find`, `control.plan`, `control.run`, `control.status`, `control.undo`: Find a setting or action with its risk, preview a plan, apply it on one or more machines, read what a run did, and build its reverse. In full access a plan runs directly, except vaultFenceEnabled and identity_set. In other modes GOAT asks the person about anything above routine on one approval card and applies the plan when they approve.
- **Global Instructions (`MEMORY.md`)**: Standing rules applied across all standard bots and threads live in `MEMORY.md` (not in `HostSettings`), editable in **Settings → General → Global Instructions** or by agents via `memory.remember` (`scope: "global"`) and `memory.edit` (`path: "MEMORY.md"`). See `bundled/global-instructions.md`.

## Usage Accounting

- `environment.usage`: Reads aggregated token and estimated cost usage buckets (`today`, `week7d`, `month30d`, `all`).
"#,
    },
    BundledDoc {
        path: "bundled/worktrees.md",
        title: "Worktrees and Project Configuration (goat.json)",
        content: r#"# Worktrees and Project Configuration (`goat.json`)

GOAT can prepare an isolated git worktree for each thread so parallel runs do not collide on uncommitted files or build folders.

## `goat.json` Fields

Place `goat.json` at the repository root to share worktree defaults with your team:

- `defaultThreadEnvMode`: Choose `"local"` or `"worktree"` as the default execution mode.
- `worktreeSubmodules`: Control submodule updates (`"recursive"`, `"top-level"`, or `"none"`).
- `worktreeSparseExclude`: List up to 32 repository-relative directories omitted via sparse checkout.
- `symlinkDirectories`: List up to 32 repository-relative directories to symlink from the project checkout into each new worktree. GOAT validates that every source path stays inside the project root, never overwrites an existing path in the new worktree, and records linked paths in the repository's git exclude file so trailing-slash `.gitignore` rules do not leave `git status` dirty.
- `buildOutputs`: List up to 32 repository-relative build output paths. Configured build outputs are recognized as regenerable artifacts, excluded from `.worktreeinclude` copying, and accounted for during worktree cleanup.
- `scripts`: Project run/check/setup scripts, including `runOnWorktreeCreate`.
- `worktree.agentRules`: One rule or a list of rules GOAT adds to the instructions of agents in this repository's GOAT-managed worktrees, after GOAT's built-in worktree disk rules (Settings > Storage previews those). Each rule becomes one line of at most 400 characters; at most 16 rules and 2,000 characters in total are kept. Threads in the shared checkout get neither.

## `.worktreeinclude`

A repository may also carry `.worktreeinclude` (gitignore pattern syntax) to copy untracked ignored configuration files into new worktrees. Built-in build folders (`target`, `node_modules`, `dist`, `build`, etc.) and configured `buildOutputs` are always skipped.

## Worktree Inspection and Cleanup

- `worktree.list` / `worktree.inventory`: Inspect managed worktrees, branch state, lock status, and disk usage.
- `worktree.remove` / `worktree.cleanup`: Safely remove completed or stale managed worktrees once no active run holds the checkout.
"#,
    },
    BundledDoc {
        path: "bundled/slots-and-cli.md",
        title: "Slots and CLI",
        content: r#"# Slots and CLI

GOAT supports isolated runtime slots and command-line administration so multiple host instances can run side by side without colliding on state or ports.

## Runtime Slots

- **Slot Isolation**: Each named slot binds to its own data directory, Unix/HTTP control endpoint, and lock file, allowing separate stable and development hosts on the same machine.
- **Explicit Targeting**: Always verify which slot or host endpoint you are inspecting before changing settings or dispatching threads.

## CLI Workflows

- **Host Lifecycle**: Start, check status, and stop a host instance with its configured data directory and listen address.
- **Worktree and Project Inspection**: Query active projects, worktrees, and health diagnostics from the CLI or over the authenticated MCP surface.
- **Safe Output**: Never print raw process command lines or full environment dumps when diagnosing slots or CLI invocations, because flags and environment variables may contain auth tokens.
"#,
    },
    BundledDoc {
        path: "bundled/mcp-surface.md",
        title: "Agent MCP Surface",
        content: r#"# Agent MCP Surface

Every agent session connects to the host over an authenticated MCP endpoint exposing two core tools:

- `goat_describe` (`surface.describe`): Search capabilities by query or inspect full schemas, guides, and examples for specific paths.
- `goat_call` (`surface.call`): Invoke any registered host capability path with typed JSON arguments.

## Read vs Write Effects

- **Read paths** (such as `docs.search`, `docs.read`, `environment.read`, `project.list`, `thread.read`, `host.status`) have no side effects and never consume idempotency keys.
- **Write and destructive paths** declare required capabilities and idempotency semantics (`clientRequestId`) so retries safely replay recorded outcomes instead of duplicating mutations.

## Documentation and Pagination

- Call `docs.search` with `query`, optional `limit`, `scope`, and `cursor` to search bundled guides and `<workspace>/docs/`. Follow `nextCursor` when `truncated` is true.
- Call `docs.read` without `path` or `page` to list every available bundled and workspace guide by title.
- Call `docs.read` with `path` (or alias `page`), optional `section` to jump to a heading, `startLine`, `maxLines`, `maxBytes`, and `cursor` to continue reading truncated output cleanly.
"#,
    },
    BundledDoc {
        path: "bundled/threads-and-tasks.md",
        title: "Threads, Delegated Tasks, and Queues",
        content: r#"# Threads, Delegated Tasks, and Queues

GOAT supports both top-level threads and delegated child tasks with structured lifecycle reporting.

## Launching and Waiting

- `thread.launch`: Starts a new top-level thread (locally or on a peer host).
- `thread.launch` with `linked: false`: Starts an independent thread on this machine, as if the person had opened it. It has no launcher, sends no completion wake and has no `origin.report`. A bot, a thread with limited access and a scheduled run cannot use it.
- `thread.organize` with `action: "detach"`: Makes a thread you launched, a stopped child or your own thread independent later. `unparent` only moves the sidebar row.
- `task.create`: Delegates scoped work to a child task owned by the calling thread.
- `task.read` / `task.cancel`: Inspect status or cancel an active delegated child task.
- `thread.wait` / `thread.unwatch`: Wait for completion, or stop the completed-run wakes of a thread you launched (failures and questions still wake you). To get the reply to a message you sent, pass `thread.send`'s `baselineSeq` as `afterSeq` with its `inputId` and `returnReply: true` (also with `host`), or send with `waitForReply: true`.
- MCP clients can also read `goat://threads/<threadId>/replies` (`resources/read`: the latest run end with its answer, whether a run is going, an open request) and subscribe to it with `subscriptions/listen` (MCP 2026-07-28) to get `notifications/resources/updated` when a run starts or ends or a request opens or is answered (and once when the listen starts), for threads on this machine. An outside MCP client that sends with `thread.send` and goes away reads the replies it missed later with `thread.replies_inbox` (by cursor, kept for an hour).
- `thread.report_result` / `origin.report`: Report structured completion or progress back to the caller.

## Completion Wakes

- A thread you launched (`thread.launch`, remote `task.create`) wakes you once when its work is done, with its last answer marked "(observed by GOAT)". A turn that ends while that thread still has a run going or queued, a running child, an active goal, or a launch or remote task of its own that has not reported back sends nothing; the wake is sent once it goes idle, for its newest run.
- An archived thread is never woken. Reports, wakes and agents' queued messages wait in its queue; after it is unarchived the person sees them there and resumes the queue or sends a message to run them.
- A run that sent `origin.report` with `completed` or `failed` sends no second wake when it ends: report your final result that way. A later run (a new message to that thread) wakes you again.
- A failed, interrupted or unknown run end, a question (`needs_input`) and a failed workspace preparation wake you at once, running children or not.
- `notifyOnCompletion: false` or `reportDelivery: "none"` turns off only the wakes for completed runs. Failed, interrupted or unknown run ends, questions and failed workspace preparations still wake you, on this machine and from another one. With `reportDelivery: "none"` the thread's own `origin.report`s are not delivered, so they do not stop a failed run end from waking you.

## Reading and Messaging Other Threads

- `thread.read`, `thread.status`, and `thread.send` reach any thread, not only your children or launches: on this machine, or on another machine with `host`.
- A send is refused when the target's runtime mode is above yours, and a thread in Plan mode cannot send. On another machine, a worker member of the mesh reaches only the threads it launched there.
- `thread.interrupt` and `thread.stop` stay with the thread's parent or launcher.

## Thread Queues and Decisions

- `queue.list`, `queue.read`, `queue.edit`, `queue.reorder`, `queue.cancel`, `queue.resume`: Inspect and manage queued follow-up runs on an owned thread.
- `decision.request`: Ask the person or parent thread to choose among concrete options. Silence never approves a decision.
"#,
    },
    BundledDoc {
        path: "bundled/permissions-and-security.md",
        title: "Permissions, Approvals, and Secret Safety",
        content: r#"# Permissions, Approvals, and Secret Safety

GOAT enforces fail-closed boundaries across workspace paths, host settings, credentials, and process execution.

## Workspace and Docs Boundaries

- Relative paths with `..` traversal, absolute roots, drive prefixes, NUL bytes, disallowed file extensions, or symlinks escaping or linking inside docs are rejected before reading or writing.
- Host private data directories are excluded from workspace file access.

## Secret Hygiene

- Sensitive credentials and environment variables are never dumped by read endpoints such as `environment.read` or `environment.settings_read`.
- When a workflow needs a secret or sensitive approval, use `handoff.create` or `decision.request` so the person handles it explicitly.
"#,
    },
    BundledDoc {
        path: "bundled/troubleshooting.md",
        title: "Troubleshooting GOAT",
        content: r#"# Troubleshooting GOAT

Use GOAT's read-only diagnostic paths first before inspecting internal files or retrying mutating operations. For non-developer issue reporting with automatic secret redaction, see `bundled/reporting-problems.md`.

## Provider and Host Readiness

- **Provider unavailable or failing**: Run `provider.list` and `provider.check` to verify the instance is enabled and healthy, and run `environment.read` to check required CLI toolchains.
- **High host pressure or low disk space**: Run `host.status` to inspect CPU, memory, and disk space. Worktree creation refuses new checkouts when free disk space drops into the critical threshold.

## Worktree Creation and Cleanup Issues

- **Branch already exists**: If a branch has unique commits or an active checkout elsewhere, GOAT refuses to reset or overwrite it. Resume the existing worktree or launch with a new branch name.
- **Dirty status with `symlinkDirectories`**: Ensure paths are listed in `goat.json` `symlinkDirectories`; GOAT records newly linked paths in the repository git exclude file so trailing-slash `.gitignore` rules still keep `git status` clean.
- **Locked worktree**: A creation lock protects a worktree while GOAT prepares it; stale locks from dead processes are recovered automatically, while active or unknown locks require verifying no setup is running before unlocking.

## Permissions, Handoffs, and Remote Connections

- **`needs_human` responses**: Do not retry blindly; wait for the person to approve or complete the handoff card, then reconcile with the corresponding read path.
- **Peer connection or trust errors**: Inspect `machine.status` and `ssh.host_status`. Resolve an identity mismatch with `machine.trust` once you know why it changed.
- **Invalid parameters or unknown fields**: Inspect the live input schema with `goat_describe` for the target path; all paths reject unknown fields (`additionalProperties: false`).
"#,
    },
];

const DEFAULT_SEARCH_LIMIT: u32 = 10;
const MAX_SEARCH_LIMIT: u32 = 50;
const MAX_QUERY_UTF16: usize = 256;
const MAX_SECTION_UTF16: usize = 256;
const MAX_CURSOR_BYTES: usize = 128;

const DEFAULT_GUIDE_LIST_LIMIT: u32 = 50;
const DEFAULT_READ_MAX_LINES: u32 = 200;
const MAX_READ_MAX_LINES: u32 = 500;
const DEFAULT_READ_MAX_BYTES: u32 = 32_768;
const MAX_READ_MAX_BYTES: u32 = 65_536;
const MAX_PATH_BYTES: usize = 512;

/// Maximum per-file size read when scanning workspace docs (256 KiB).
const MAX_SEARCH_FILE_BYTES: u64 = 256 * 1024;
/// Maximum per-file size read when serving a direct `docs.read` call (1 MiB).
const MAX_READ_FILE_BYTES: u64 = 1024 * 1024;
/// Maximum number of workspace files scanned during a single `docs.search` or guide list call.
const MAX_WORKSPACE_FILES_SCANNED: usize = 500;
/// Maximum snippet length in Unicode scalar values.
const MAX_SNIPPET_CHARS: usize = 240;

const ALLOWED_DOC_EXTENSIONS: &[&str] = &["md", "markdown", "txt", "rst", "adoc"];

#[derive(Debug, Clone)]
struct SearchCandidate {
    path: String,
    title: String,
    source: &'static str,
    score: u32,
    snippet: String,
    line: u32,
}

/// Resolves and validates `<workspace>/docs/` so it must exist as a real directory inside the
/// canonical workspace root and outside the host private data directory.
fn resolve_workspace_docs_root(workspace_root: &Path, data_dir: Option<&Path>) -> Option<PathBuf> {
    let canonical_workspace = std::fs::canonicalize(workspace_root).ok()?;
    let docs_candidate = canonical_workspace.join("docs");
    let meta = std::fs::symlink_metadata(&docs_candidate).ok()?;
    if meta.file_type().is_symlink() {
        let target = std::fs::canonicalize(&docs_candidate).ok()?;
        if !target.starts_with(&canonical_workspace) || target == canonical_workspace {
            return None;
        }
    }
    let canonical_docs = std::fs::canonicalize(&docs_candidate).ok()?;
    if !canonical_docs.is_dir() || !canonical_docs.starts_with(&canonical_workspace) {
        return None;
    }
    if let Some(dir) = data_dir
        && let Ok(private) = PrivateData::new(dir)
        && private.contains(&canonical_workspace, &canonical_docs)
    {
        return None;
    }
    Some(canonical_docs)
}

/// The caller's folder with documentation.
enum DocsFolder {
    Path(PathBuf),
    /// For an agent behind the Vault fence. Its guard lists the folders and opens the files.
    Fenced(Box<FencedFolder>),
}

/// [resolve_workspace_docs_root] for a caller that can run behind the Vault fence.
fn docs_folder(
    workspace_root: &Path,
    data_dir: Option<&Path>,
    fenced: Option<&FencedCaller>,
) -> Result<Option<DocsFolder>, FenceRule> {
    let Some(caller) = fenced else {
        let root = resolve_workspace_docs_root(workspace_root, data_dir);
        return Ok(root.map(DocsFolder::Path));
    };
    let files = caller.files()?;
    let folder = files.work_folder(workspace_root).and_then(|work| {
        let docs = work.resolve(Path::new("docs"))?;
        // A link can lead out of the work folder, or to the work folder itself.
        let Some(docs) = docs.filter(|docs| !docs.as_os_str().is_empty()) else {
            return Err(FolderRefusal::Missing);
        };
        files.work_folder(&work.path().join(docs))
    });
    match folder {
        Ok(folder) => Ok(Some(DocsFolder::Fenced(Box::new(folder)))),
        Err(refusal) => FenceRule::of(&refusal).map_or(Ok(None), Err),
    }
}

fn fence_refusal(rule: FenceRule) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        VAULT_FENCE_REASON,
        rule.text(),
        false,
    )
}

impl DocsFolder {
    /// The names in a folder below this one, sorted. None when it cannot be listed.
    fn names(&self, relative: &Path) -> Option<Vec<OsString>> {
        let mut names: Vec<OsString> = match self {
            Self::Path(root) => {
                let entries = std::fs::read_dir(root.join(relative)).ok()?;
                entries.flatten().map(|entry| entry.file_name()).collect()
            }
            Self::Fenced(folder) => {
                let entries = folder.list(relative).ok()?;
                // Links are never followed here.
                let entries = entries.into_iter().filter(|e| e.kind != EntryKind::Link);
                entries.map(|entry| entry.name).collect()
            }
        };
        names.sort();
        Some(names)
    }

    fn read(&self, relative: &Path) -> Option<String> {
        match self {
            Self::Path(root) => read_safe_utf8_file(&root.join(relative), MAX_SEARCH_FILE_BYTES),
            Self::Fenced(folder) => {
                read_safe_utf8(folder.read(relative).ok()?, MAX_SEARCH_FILE_BYTES)
            }
        }
    }

    fn path(&self) -> &Path {
        match self {
            Self::Path(root) => root,
            Self::Fenced(folder) => folder.path(),
        }
    }
}

fn extract_title(path: &str, content: &str) -> String {
    for line in content.lines().take(20) {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("# ") {
            let clean = heading.trim();
            if !clean.is_empty() {
                return clean.to_owned();
            }
        }
    }
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_owned()
}

fn tokenize_query(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut tokens = Vec::new();
    for raw in query.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '.') {
        let lower = raw.trim_matches('.').to_ascii_lowercase();
        if !lower.is_empty() && seen.insert(lower.clone()) {
            tokens.push(lower);
        }
    }
    if tokens.is_empty() {
        let trimmed = query.trim().to_ascii_lowercase();
        if !trimmed.is_empty() {
            tokens.push(trimmed);
        }
    }
    tokens
}

fn clamp_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn score_document(
    path: &str,
    title: &str,
    source: &'static str,
    content: &str,
    query_lower: &str,
    tokens: &[String],
) -> Option<SearchCandidate> {
    let title_lower = title.to_ascii_lowercase();
    let path_lower = path.to_ascii_lowercase();
    let content_lower = content.to_ascii_lowercase();

    let mut score: u32 = 0;
    let mut matched_tokens: u32 = 0;

    if title_lower.contains(query_lower) {
        score += 100;
    }
    if path_lower.contains(query_lower) {
        score += 60;
    }
    if content_lower.contains(query_lower) {
        score += 40;
    }

    for token in tokens {
        let in_title = title_lower.contains(token.as_str());
        let in_path = path_lower.contains(token.as_str());
        let in_body = content_lower.contains(token.as_str());
        if in_title || in_path || in_body {
            matched_tokens += 1;
            if in_title {
                score += 25;
            }
            if in_path {
                score += 15;
            }
            if in_body {
                score += 5;
            }
        }
    }

    if score == 0 || matched_tokens == 0 {
        return None;
    }

    // Strongly boost documents matching all query terms.
    if matched_tokens as usize == tokens.len() {
        score += 50 * matched_tokens;
    }

    // Find best matching line for snippet & 1-based line number.
    let mut best_line_num: u32 = 1;
    let mut best_line_score: u32 = 0;
    let mut best_line_text = "";
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let mut line_score: u32 = 0;
        if lower.contains(query_lower) {
            line_score += 40;
        }
        if trimmed.starts_with('#') {
            line_score += 4;
        }
        for token in tokens {
            if lower.contains(token.as_str()) {
                line_score += 10;
            }
        }
        if line_score > best_line_score {
            best_line_score = line_score;
            best_line_num = (idx + 1) as u32;
            best_line_text = trimmed;
        }
    }

    if best_line_text.is_empty() {
        best_line_text = content
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or(title);
    }

    Some(SearchCandidate {
        path: path.to_owned(),
        title: title.to_owned(),
        source,
        score,
        snippet: clamp_chars(best_line_text, MAX_SNIPPET_CHARS),
        line: best_line_num,
    })
}

const UNSUPPORTED_EXTENSION_MSG: &str = "unsupported documentation file extension; allowed extensions are .md, .markdown, .txt, .rst, .adoc.";

fn has_allowed_doc_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ALLOWED_DOC_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

/// Opens a file read-only without following a final symlink on Unix (`O_NOFOLLOW`),
/// closing the TOCTOU window between metadata checks and opening.
fn open_regular_file_nofollow(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    opts.open(path)
}

fn read_safe_utf8_file(path: &Path, max_bytes: u64) -> Option<String> {
    read_safe_utf8(open_regular_file_nofollow(path).ok()?, max_bytes)
}

fn read_safe_utf8(file: std::fs::File, max_bytes: u64) -> Option<String> {
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > max_bytes {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    file.take(max_bytes + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > max_bytes || buf.contains(&0) {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn parse_offset_cursor(raw: &str) -> Result<usize, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CURSOR_BYTES {
        return Err("cursor is invalid.");
    }
    let num = trimmed
        .strip_prefix("offset:")
        .ok_or("cursor must be a valid pagination cursor returned by nextCursor.")?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return Err("cursor must be a valid pagination cursor returned by nextCursor.");
    }
    num.parse::<usize>()
        .map_err(|_| "cursor offset is out of range.")
}

fn format_offset_cursor(offset: usize) -> String {
    format!("offset:{offset}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReadCursor {
    line: u32,
    byte_offset: usize,
}

fn parse_read_cursor(raw: &str) -> Result<ReadCursor, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CURSOR_BYTES {
        return Err("cursor is invalid.");
    }
    let rest = trimmed
        .strip_prefix("line:")
        .ok_or("cursor must be a valid continuation cursor returned by nextCursor.")?;
    if let Some((line_str, byte_str)) = rest.split_once(":byte:") {
        if line_str.is_empty()
            || byte_str.is_empty()
            || !line_str.bytes().all(|b| b.is_ascii_digit())
            || !byte_str.bytes().all(|b| b.is_ascii_digit())
        {
            return Err("cursor must be a valid continuation cursor returned by nextCursor.");
        }
        let line = line_str
            .parse::<u32>()
            .ok()
            .filter(|&l| l >= 1)
            .ok_or("cursor line is out of range.")?;
        let byte_offset = byte_str
            .parse::<usize>()
            .map_err(|_| "cursor byte offset is out of range.")?;
        Ok(ReadCursor { line, byte_offset })
    } else {
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return Err("cursor must be a valid continuation cursor returned by nextCursor.");
        }
        let line = rest
            .parse::<u32>()
            .ok()
            .filter(|&l| l >= 1)
            .ok_or("cursor line is out of range.")?;
        Ok(ReadCursor {
            line,
            byte_offset: 0,
        })
    }
}

fn format_read_cursor(line: u32, byte_offset: usize) -> String {
    if byte_offset == 0 {
        format!("line:{line}")
    } else {
        format!("line:{line}:byte:{byte_offset}")
    }
}

fn walk_workspace_docs(docs: &DocsFolder, mut visit: impl FnMut(&str, &str, &str)) {
    // Paths below the folder.
    let mut stack: Vec<PathBuf> = vec![PathBuf::new()];
    let mut scanned_files: usize = 0;

    while let Some(dir) = stack.pop() {
        if scanned_files >= MAX_WORKSPACE_FILES_SCANNED {
            break;
        }
        let Some(children) = docs.names(&dir) else {
            continue;
        };

        // Push subdirectories in reverse so sorted order is visited first.
        let mut subdirs: Vec<PathBuf> = Vec::new();
        for child in children {
            if scanned_files >= MAX_WORKSPACE_FILES_SCANNED {
                break;
            }
            let Some(name) = child.to_str() else {
                continue;
            };
            // Ignore hidden files and hidden directories.
            if name.starts_with('.') {
                continue;
            }
            let rel = dir.join(name);
            let Ok(meta) = std::fs::symlink_metadata(docs.path().join(&rel)) else {
                continue;
            };
            // Never follow symlinks during workspace docs walk.
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.file_type().is_dir() {
                subdirs.push(rel);
                continue;
            }
            if !meta.file_type().is_file() || !has_allowed_doc_extension(&rel) {
                continue;
            }
            scanned_files += 1;
            let Some(content) = docs.read(&rel) else {
                continue;
            };
            let rel_str = rel
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            let doc_path = format!("docs/{rel_str}");
            let title = extract_title(&doc_path, &content);
            visit(&doc_path, &title, &content);
        }

        for subdir in subdirs.into_iter().rev() {
            stack.push(subdir);
        }
    }
}

fn collect_workspace_doc_matches(
    docs: &DocsFolder,
    query_lower: &str,
    tokens: &[String],
    out: &mut Vec<SearchCandidate>,
) {
    walk_workspace_docs(docs, |doc_path, title, content| {
        if let Some(candidate) =
            score_document(doc_path, title, "workspace", content, query_lower, tokens)
        {
            out.push(candidate);
        }
    });
}
