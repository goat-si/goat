//! `docs.search` (`goat_docs_search`) and `docs.read` (`goat_docs_read`) MCP handlers.
//!
//! Serves embedded built-in GOAT documentation alongside safe, strictly-bounded reads of
//! Markdown and plain-text documentation files under the caller's `<workspace>/docs/` folder.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::mcp::workspace_path::PrivateData;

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

// The `docs.search` / `docs.read` arguments live in goat2-host-ports (the router validates with them).
pub use goat2_host_ports::mcp::docs::*;

#[derive(Debug, Clone, Copy)]
struct BundledDoc {
    path: &'static str,
    title: &'static str,
    content: &'static str,
}

const BUNDLED_DOCS: &[BundledDoc] = &[
    BundledDoc {
        path: "bundled/getting-started.md",
        title: "Getting Started with GOAT",
        content: r#"# Getting Started with GOAT

GOAT coordinates coding threads, isolated git worktrees, provider runtimes, and host-managed tools from a single local or fleet host.

## Core Features

- **Projects**: Each project points to a local repository workspace root and may carry a checked-in `goat.json` configuration file.
- **Threads and Delegated Tasks**: Conversations run either in the shared project checkout or in an isolated managed git worktree, and can launch parallel child tasks with structured reporting.
- **Agent MCP Surface**: Agents discover capabilities with `goat_describe` (`surface.describe`) and invoke paths with `goat_call` (`surface.call`).
- **Multi-Machine Fleet**: Bound peer machines share status, placement rankings, and remote thread dispatch over authenticated transports.

## First Steps

1. Inspect projects with `project.list` or `project.read`.
2. Check host readiness with `environment.read`, `provider.list`, and `host.status`.
3. Search built-in and workspace guides with `docs.search`, list all guides with `docs.read {}`, and open full pages or sections with `docs.read`.
"#,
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

- `provider.list`: Lists configured provider instances, their availability, enabled state, default marker, and supported models. Pass an optional `search` filter to narrow results.
- `provider.check`: Runs a live readiness check against a configured provider instance and reports whether binaries, authentication, and runtime prerequisites are healthy.

## Managing Defaults and Availability

- `provider.set_enabled`: Enables or disables a provider instance on the host (requires `providers.manage` capability and a `clientRequestId`).
- `provider.set_default`: Sets the default provider instance used when a thread or task omits explicit model selection.

## New Machines

- A newly joined machine turns on only the built-in providers installed on it. One that is not installed stays off (`enabled: false`, `installed: false`) and turns on by itself at the next check after it is installed. Once a person turns a provider on or off, GOAT keeps that choice.
- In `host.status`, a switched-on provider that still needs setup reports `needs: "install"` or `needs: "sign_in"` next to its `status`; these are setup steps, not failures.

## Selecting Models per Thread

- Pass `modelSelection` (`instanceId`, `model`, and optional `options`) to `thread.launch`, or `target` (`providerInstanceId`, `model`, `options`) to `task.create` and `thread.start`, to pin a specific provider instance and model. Example: `task.create` with `target:{providerInstanceId:"codex", model:"gpt-6.1-terra", options:[{id:"reasoningEffort", value:"xhigh"}]}`; `thread.launch` with `modelSelection:{instanceId:"codex", model:"gpt-6.1-terra", options:[...]}`. Each tool also accepts the other's provider field as an alias (`target.instanceId`, `modelSelection.providerInstanceId`); sending both with different values is refused.
- When a provider check fails, inspect the reported reason before launching threads against that instance.
"#,
    },
    BundledDoc {
        path: "bundled/fleet-and-remote.md",
        title: "Connections, Fleet Hosts, and Remote Mesh",
        content: r#"# Connections, Fleet Hosts, and Remote Mesh

GOAT connects bound peer machines across a private overlay mesh or direct HTTPS/SSH links so work can be inspected and dispatched across hosts.

## Peer Connections and Trust

- `machine.status`: Lists bound peer machines, reachability, transport state, and cryptographic identity trust status.
- `machine.connect`: Initiates or refreshes a connection to a peer host endpoint.
- `machine.trust`: Records explicit person approval when trusting a new peer identity or accepting an identity key change.
- `machine.forget`: Removes a previously bound peer machine from local trust state.

## Inspecting Fleet Capacity

- `host.status`: Returns local and peer reachability, pressure levels, CPU/memory/disk metrics, and optional placement rankings when `placement` filters are provided.
- `ssh.host_list` / `ssh.host_status`: Lists configured SSH host aliases and checks reachability for remote dispatch.

## Remote Execution

- Pass `host` to supported dispatch paths such as `thread.launch`, `thread.read`, `thread.status`, or `thread.send`, or invoke `ssh.thread_launch` to launch work on a peer host.
- Identity changes and untrusted peer endpoints are refused until explicitly approved through `machine.trust`.

## Sending Files and Images

- `thread.send`, `thread.launch`, `thread.start`, `task.create` and `origin.report` take `attachments`: up to 8 absolute paths of files on this machine. Images (PNG, JPEG, GIF, WebP) arrive as images, anything else as files; the receiving thread's message (for a report, the report that wakes the origin thread) carries them.
- Only files inside the calling thread's workspace or worktree, its thread folder (`blobs/`, `artifacts/`) and its scratch folder (`GOAT_SCRATCH`) are sent. Links are never followed, secret-like files (`.env`, keys, credential stores, `.git`) are refused, and the caps are 10 MB per image and 50 MB per file. Copy a file into the workspace or scratch folder first, and archive a folder (`tar`, `zip`) before sending it.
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

## Host Settings

- `environment.settings_read`: Reads allowlisted non-secret host settings and reports which keys agents may modify versus person-only keys.
- `environment.settings_update`: Applies allowlisted settings patches with `clientRequestId` and `settings.write` authorization.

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
- `task.create`: Delegates scoped work to a child task owned by the calling thread.
- `task.read` / `task.cancel`: Inspect status or cancel an active delegated child task.
- `thread.wait` / `thread.unwatch`: Wait for completion, or stop the completed-run wakes of a thread you launched (failures and questions still wake you). To get the reply to a message you sent, pass `thread.send`'s `baselineSeq` as `afterSeq` with its `inputId` and `returnReply: true` (also with `host`), or send with `waitForReply: true`.
- MCP clients can also read `goat://threads/<threadId>/replies` (`resources/read`: the latest run end with its answer, whether a run is going, an open request) and subscribe to it with `subscriptions/listen` (MCP 2026-07-28) to get `notifications/resources/updated` when a run starts or ends or a request opens or is answered (and once when the listen starts), for threads on this machine. An outside MCP client that sends with `thread.send` and goes away reads the replies it missed later with `thread.replies_inbox` (by cursor, kept for an hour).
- `thread.report_result` / `origin.report`: Report structured completion or progress back to the caller.

## Completion Wakes

- A thread you launched (`thread.launch`, remote `task.create`) wakes you once when its work is done, with its last answer marked "(observed by GOAT)". A turn that ends while that thread still has a run going or queued, a running child, an active goal, or a launch or remote task of its own that has not reported back sends nothing; the wake is sent once it goes idle, for its newest run.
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

Use GOAT's read-only diagnostic paths first before inspecting internal files or retrying mutating operations.

## Provider and Host Readiness

- **Provider unavailable or failing**: Run `provider.list` and `provider.check` to verify the instance is enabled and healthy, and run `environment.read` to check required CLI toolchains.
- **High host pressure or low disk space**: Run `host.status` to inspect CPU, memory, and disk space. Worktree creation refuses new checkouts when free disk space drops into the critical threshold.

## Worktree Creation and Cleanup Issues

- **Branch already exists**: If a branch has unique commits or an active checkout elsewhere, GOAT refuses to reset or overwrite it. Resume the existing worktree or launch with a new branch name.
- **Dirty status with `symlinkDirectories`**: Ensure paths are listed in `goat.json` `symlinkDirectories`; GOAT records newly linked paths in the repository git exclude file so trailing-slash `.gitignore` rules still keep `git status` clean.
- **Locked worktree**: A creation lock protects a worktree while GOAT prepares it; stale locks from dead processes are recovered automatically, while active or unknown locks require verifying no setup is running before unlocking.

## Permissions, Handoffs, and Remote Connections

- **`needs_human` responses**: Do not retry blindly; wait for the person to approve or complete the handoff card, then reconcile with the corresponding read path.
- **Peer connection or trust errors**: Inspect `machine.status` and `ssh.host_status`. Identity mismatches require explicit person confirmation via `machine.trust`.
- **Invalid parameters or unknown fields**: Inspect the live input schema with `goat_describe` for the target path; all paths reject unknown fields (`additionalProperties: false`).
"#,
    },
];

#[derive(Debug, Clone)]
struct SearchCandidate {
    path: String,
    title: String,
    source: &'static str,
    score: u32,
    snippet: String,
    line: u32,
}

fn invalid_params(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

/// Resolves the caller's workspace root directory from their thread card, if any.
pub(crate) async fn caller_workspace_root(host: &Host, caller: &Caller) -> Option<PathBuf> {
    let card = host.store().card(&caller.thread_id)?;
    let raw = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    let probe = path.clone();
    goat2_host_worktree::fs_gate::probe(path.clone(), move || probe.is_dir())
        .await
        .ok()?
        .then_some(path)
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
    let file = open_regular_file_nofollow(path).ok()?;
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

fn walk_workspace_docs(docs_root: &Path, mut visit: impl FnMut(&str, &str, &str)) {
    let mut stack: Vec<PathBuf> = vec![docs_root.to_path_buf()];
    let mut scanned_files: usize = 0;

    while let Some(dir) = stack.pop() {
        if scanned_files >= MAX_WORKSPACE_FILES_SCANNED {
            break;
        }
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = read_dir.flatten().map(|e| e.path()).collect();
        children.sort();

        // Push subdirectories in reverse so sorted order is visited first.
        let mut subdirs: Vec<PathBuf> = Vec::new();
        for child in children {
            if scanned_files >= MAX_WORKSPACE_FILES_SCANNED {
                break;
            }
            let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            // Ignore hidden files and hidden directories.
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&child) else {
                continue;
            };
            // Never follow symlinks during workspace docs walk.
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.file_type().is_dir() {
                subdirs.push(child);
                continue;
            }
            if !meta.file_type().is_file() || !has_allowed_doc_extension(&child) {
                continue;
            }
            scanned_files += 1;
            let Some(content) = read_safe_utf8_file(&child, MAX_SEARCH_FILE_BYTES) else {
                continue;
            };
            let Ok(rel) = child.strip_prefix(docs_root) else {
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
    docs_root: &Path,
    query_lower: &str,
    tokens: &[String],
    out: &mut Vec<SearchCandidate>,
) {
    walk_workspace_docs(docs_root, |doc_path, title, content| {
        if let Some(candidate) =
            score_document(doc_path, title, "workspace", content, query_lower, tokens)
        {
            out.push(candidate);
        }
    });
}

/// Executes `docs.search` with an explicit optional workspace root and host data directory.
pub(crate) fn search_docs(
    args: DocsSearchArgs,
    workspace_root: Option<&Path>,
    data_dir: Option<&Path>,
) -> SurfaceResult {
    let query_trimmed = args.query.trim();
    if query_trimmed.is_empty() {
        return invalid_params("query must not be empty.");
    }
    if query_trimmed.encode_utf16().count() > MAX_QUERY_UTF16 {
        return invalid_params(format!(
            "query must be at most {MAX_QUERY_UTF16} UTF-16 code units."
        ));
    }
    if query_trimmed
        .chars()
        .any(|c| c.is_control() && c != ' ' && c != '\t')
    {
        return invalid_params("query must not contain control characters.");
    }

    let limit = args.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
    if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
        return invalid_params(format!("limit must be between 1 and {MAX_SEARCH_LIMIT}."));
    }

    let offset = match args.cursor.as_deref() {
        Some(raw) => match parse_offset_cursor(raw) {
            Ok(v) => v,
            Err(msg) => return invalid_params(msg),
        },
        None => 0,
    };

    let scope = args.scope.unwrap_or_default();
    let query_lower = query_trimmed.to_ascii_lowercase();
    let tokens = tokenize_query(query_trimmed);
    if tokens.is_empty() {
        return invalid_params("query must contain searchable text.");
    }

    let mut matches: Vec<SearchCandidate> = Vec::new();

    if matches!(scope, DocsScope::All | DocsScope::Bundled) {
        for doc in BUNDLED_DOCS {
            if let Some(candidate) = score_document(
                doc.path,
                doc.title,
                "bundled",
                doc.content,
                &query_lower,
                &tokens,
            ) {
                matches.push(candidate);
            }
        }
    }

    if matches!(scope, DocsScope::All | DocsScope::Workspace)
        && let Some(ws) = workspace_root
        && let Some(docs_root) = resolve_workspace_docs_root(ws, data_dir)
    {
        collect_workspace_doc_matches(&docs_root, &query_lower, &tokens, &mut matches);
    }

    matches.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| match (a.source, b.source) {
                ("bundled", "workspace") => Ordering::Less,
                ("workspace", "bundled") => Ordering::Greater,
                _ => Ordering::Equal,
            })
            .then_with(|| a.path.cmp(&b.path))
    });

    let total = matches.len();
    let page_matches: Vec<SearchCandidate> = matches
        .into_iter()
        .skip(offset)
        .take(limit as usize)
        .collect();
    let next_offset = offset.saturating_add(page_matches.len());
    let truncated = next_offset < total;
    let next_cursor: Option<String> = truncated.then(|| format_offset_cursor(next_offset));

    let items: Vec<Value> = page_matches
        .into_iter()
        .map(|m| {
            json!({
                "path": m.path,
                "title": m.title,
                "source": m.source,
                "snippet": m.snippet,
                "line": m.line,
            })
        })
        .collect();

    SurfaceResult::ok(json!({
        "query": query_trimmed,
        "scope": scope.as_str(),
        "matches": items,
        "total": total,
        "truncated": truncated,
        "nextCursor": next_cursor,
    }))
}

/// Validates a caller-provided documentation path strictly against traversal or OS escapes.
///
/// A backslash is refused on every OS. On Windows it is a separator (`..\x.md` would traverse), on
/// Unix it is a filename character; refusing it everywhere means one `path` names the same page on
/// every host. GOAT 1 never opened a caller path at all: `docs.read` looked the page up by exact name
/// among its bundled guides (v1 `userDocs/UserDocs.ts:219-222`), so no separator of either kind ever
/// reached the file system there.
fn validate_doc_path(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("path must not be empty.");
    }
    if trimmed.len() > MAX_PATH_BYTES {
        return Err("path is too long.");
    }
    if trimmed.contains('\0') {
        return Err("path must not contain NUL bytes.");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("path must not contain control characters.");
    }
    if trimmed.contains('\\') {
        return Err("path must use forward slashes ('/').");
    }
    if trimmed.starts_with('/') || Path::new(trimmed).is_absolute() {
        return Err("absolute paths are not allowed.");
    }
    if trimmed.starts_with('~') {
        return Err("home-relative paths are not allowed.");
    }
    if trimmed.as_bytes().get(1) == Some(&b':') && trimmed.as_bytes()[0].is_ascii_alphabetic() {
        return Err("drive-prefixed paths are not allowed.");
    }

    let mut segments: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            return Err("path must not contain empty segments or leading/trailing slashes.");
        }
        if seg == "." || seg == ".." {
            return Err("path traversal segments ('.' or '..') are not allowed.");
        }
        let cleaned = seg
            .split(':')
            .next()
            .unwrap_or("")
            .trim_end_matches(['.', ' '])
            .to_ascii_uppercase();
        if cleaned == ".GIT" || cleaned == "GIT~1" {
            return Err("restricted path segment is not allowed.");
        }
        segments.push(seg);
    }

    if segments.is_empty() {
        return Err("path must not be empty.");
    }

    Ok(segments.join("/"))
}

fn find_bundled_doc(normalized_path: &str) -> Option<&'static BundledDoc> {
    if let Some(found) = BUNDLED_DOCS.iter().find(|d| d.path == normalized_path) {
        return Some(found);
    }
    if !normalized_path.contains('/') {
        let with_prefix = format!("bundled/{normalized_path}");
        if let Some(found) = BUNDLED_DOCS.iter().find(|d| d.path == with_prefix) {
            return Some(found);
        }
        if !normalized_path.ends_with(".md") {
            let with_ext = format!("bundled/{normalized_path}.md");
            if let Some(found) = BUNDLED_DOCS.iter().find(|d| d.path == with_ext) {
                return Some(found);
            }
        }
    }
    None
}

fn normalize_heading_key(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('#')
        .trim()
        .replace('`', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn find_section_line(content: &str, query: &str) -> Option<(u32, String)> {
    let target = normalize_heading_key(query);
    if target.is_empty() {
        return None;
    }
    let mut best_contains: Option<(u32, String)> = None;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if !(1..=6).contains(&hashes) {
            continue;
        }
        let rest = &trimmed[hashes..];
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let heading_text = rest.trim().trim_end_matches('#').trim();
        if heading_text.is_empty() {
            continue;
        }
        let key = normalize_heading_key(heading_text);
        let line_no = (idx + 1) as u32;
        if key == target {
            return Some((line_no, heading_text.to_owned()));
        }
        if best_contains.is_none() && key.contains(&target) {
            best_contains = Some((line_no, heading_text.to_owned()));
        }
    }
    best_contains
}

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[allow(clippy::too_many_arguments)]
fn slice_doc_content(
    path: &str,
    source: &'static str,
    title: &str,
    content: &str,
    start_line: u32,
    start_byte_offset: usize,
    max_lines: u32,
    max_bytes: u32,
    matched_section: Option<&str>,
) -> Value {
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let mut effective_start_line = start_line as usize;
    let mut first_line_offset = start_byte_offset;

    if total_lines > 0 && effective_start_line <= total_lines && first_line_offset > 0 {
        let first_line = lines[effective_start_line - 1];
        if first_line_offset >= first_line.len() {
            effective_start_line += 1;
            first_line_offset = 0;
        } else {
            while first_line_offset > 0 && !first_line.is_char_boundary(first_line_offset) {
                first_line_offset -= 1;
            }
        }
    }

    if total_lines == 0 || effective_start_line > total_lines {
        let mut response = json!({
            "path": path,
            "source": source,
            "title": title,
            "content": "",
            "totalLines": total_lines,
            "startLine": effective_start_line,
            "endLine": if total_lines == 0 { 0 } else { effective_start_line.saturating_sub(1) },
            "truncated": false,
            "nextCursor": Value::Null,
        });
        if let Some(sec) = matched_section {
            response["section"] = json!(sec);
        }
        return response;
    }

    let start_idx = effective_start_line - 1;
    let max_bytes = max_bytes as usize;
    let mut out = String::new();
    let mut lines_taken: usize = 0;
    let mut truncated_by_bytes = false;
    let mut mid_line_next: Option<(u32, usize)> = None;

    for (rel_idx, line) in lines
        .iter()
        .skip(start_idx)
        .take(max_lines as usize)
        .enumerate()
    {
        let line_slice = if rel_idx == 0 && first_line_offset > 0 {
            &line[first_line_offset..]
        } else {
            *line
        };
        let sep_len = usize::from(!out.is_empty());
        if out.len() + sep_len + line_slice.len() <= max_bytes {
            if sep_len == 1 {
                out.push('\n');
            }
            out.push_str(line_slice);
            lines_taken += 1;
        } else if out.is_empty() {
            let cut = floor_char_boundary(line_slice, max_bytes);
            out.push_str(&line_slice[..cut]);
            lines_taken = 1;
            truncated_by_bytes = true;
            let next_offset = if rel_idx == 0 {
                first_line_offset + cut
            } else {
                cut
            };
            if cut > 0 && next_offset < line.len() {
                mid_line_next = Some((effective_start_line as u32, next_offset));
            }
            break;
        } else {
            truncated_by_bytes = true;
            break;
        }
    }

    let end_line = effective_start_line + lines_taken.saturating_sub(1);
    let truncated = truncated_by_bytes || end_line < total_lines;
    let next_cursor: Option<String> = if !truncated {
        None
    } else if let Some((line_no, byte_off)) = mid_line_next {
        Some(format_read_cursor(line_no, byte_off))
    } else if end_line < total_lines {
        Some(format_read_cursor((end_line + 1) as u32, 0))
    } else {
        None
    };

    let mut response = json!({
        "path": path,
        "source": source,
        "title": title,
        "content": out,
        "totalLines": total_lines,
        "startLine": effective_start_line,
        "endLine": end_line,
        "truncated": truncated,
        "nextCursor": next_cursor,
    });
    if let Some(sec) = matched_section {
        response["section"] = json!(sec);
    }
    response
}

enum WorkspaceReadError {
    NotFound,
    PermissionDenied(&'static str),
    Invalid(&'static str),
}

/// Safely reads a workspace documentation file strictly confined inside `<workspace>/docs/`.
/// Enforces the documentation extension allowlist, rejects symlinks in every path segment,
/// and opens files with `O_NOFOLLOW` on Unix to prevent TOCTOU symlink swaps.
/// Never includes absolute host filesystem paths in any error.
fn read_workspace_doc(
    docs_root: &Path,
    rel_under_docs: &str,
) -> Result<(String, String), WorkspaceReadError> {
    let rel_path = Path::new(rel_under_docs);
    // Reject hidden segments and any non-Normal component.
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => {
                if seg.to_string_lossy().starts_with('.') {
                    return Err(WorkspaceReadError::PermissionDenied(
                        "hidden documentation files are not accessible.",
                    ));
                }
            }
            _ => {
                return Err(WorkspaceReadError::Invalid(
                    "path must stay within the workspace docs directory.",
                ));
            }
        }
    }

    if !has_allowed_doc_extension(rel_path) {
        return Err(WorkspaceReadError::Invalid(UNSUPPORTED_EXTENSION_MSG));
    }

    // Walk every component from docs_root rejecting any symlink before opening.
    let mut cur = docs_root.to_path_buf();
    for comp in rel_path.components() {
        let Component::Normal(seg) = comp else {
            return Err(WorkspaceReadError::Invalid(
                "path must stay within the workspace docs directory.",
            ));
        };
        cur.push(seg);
        let meta = match std::fs::symlink_metadata(&cur) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(WorkspaceReadError::NotFound);
            }
            Err(_) => {
                return Err(WorkspaceReadError::PermissionDenied(
                    "documentation path cannot be accessed.",
                ));
            }
        };
        if meta.file_type().is_symlink() {
            return Err(WorkspaceReadError::PermissionDenied(
                "symlinked documentation paths are not accessible.",
            ));
        }
    }

    let canonical_target = std::fs::canonicalize(&cur).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            WorkspaceReadError::NotFound
        } else {
            WorkspaceReadError::PermissionDenied("documentation path cannot be resolved.")
        }
    })?;
    if !canonical_target.starts_with(docs_root) || canonical_target == docs_root {
        return Err(WorkspaceReadError::PermissionDenied(
            "requested documentation path escapes the workspace docs root.",
        ));
    }

    let file = open_regular_file_nofollow(&cur).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            return WorkspaceReadError::NotFound;
        }
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ELOOP) {
            return WorkspaceReadError::PermissionDenied(
                "symlinked documentation paths are not accessible.",
            );
        }
        WorkspaceReadError::PermissionDenied("documentation file cannot be opened.")
    })?;

    let meta = file
        .metadata()
        .map_err(|_| WorkspaceReadError::PermissionDenied("documentation file cannot be read."))?;
    if !meta.file_type().is_file() {
        return Err(WorkspaceReadError::Invalid(
            "requested documentation path is not a regular file.",
        ));
    }
    if meta.len() > MAX_READ_FILE_BYTES {
        return Err(WorkspaceReadError::Invalid(
            "documentation file exceeds maximum readable size.",
        ));
    }

    let mut buf = Vec::with_capacity(meta.len().min(MAX_READ_FILE_BYTES) as usize);
    file.take(MAX_READ_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| WorkspaceReadError::PermissionDenied("documentation file cannot be read."))?;
    if buf.len() as u64 > MAX_READ_FILE_BYTES {
        return Err(WorkspaceReadError::Invalid(
            "documentation file exceeds maximum readable size.",
        ));
    }
    if buf.contains(&0) {
        return Err(WorkspaceReadError::Invalid(
            "binary files cannot be read through docs.read.",
        ));
    }
    let content = String::from_utf8(buf)
        .map_err(|_| WorkspaceReadError::Invalid("documentation file is not valid UTF-8 text."))?;

    let display_path = format!("docs/{rel_under_docs}");
    Ok((display_path, content))
}

struct GuideEntry {
    path: String,
    title: String,
    source: &'static str,
}

fn list_docs(
    args: DocsReadArgs,
    workspace_root: Option<&Path>,
    data_dir: Option<&Path>,
) -> SurfaceResult {
    if args.section.is_some() {
        return invalid_params("section requires path or page.");
    }
    if args.start_line.is_some() {
        return invalid_params("startLine requires path or page.");
    }
    let limit = match args.max_lines {
        Some(n) => {
            if !(1..=MAX_READ_MAX_LINES).contains(&n) {
                return invalid_params(format!(
                    "maxLines must be between 1 and {MAX_READ_MAX_LINES}."
                ));
            }
            n as usize
        }
        None => DEFAULT_GUIDE_LIST_LIMIT as usize,
    };
    if let Some(max_bytes) = args.max_bytes
        && !(1..=MAX_READ_MAX_BYTES).contains(&max_bytes)
    {
        return invalid_params(format!(
            "maxBytes must be between 1 and {MAX_READ_MAX_BYTES}."
        ));
    }
    let offset = match args.cursor.as_deref() {
        Some(raw) => match parse_offset_cursor(raw) {
            Ok(v) => v,
            Err(msg) => return invalid_params(msg),
        },
        None => 0,
    };

    let mut guides: Vec<GuideEntry> = BUNDLED_DOCS
        .iter()
        .map(|doc| GuideEntry {
            path: doc.path.to_owned(),
            title: doc.title.to_owned(),
            source: "bundled",
        })
        .collect();

    if let Some(ws) = workspace_root
        && let Some(docs_root) = resolve_workspace_docs_root(ws, data_dir)
    {
        let mut ws_guides: Vec<GuideEntry> = Vec::new();
        walk_workspace_docs(&docs_root, |doc_path, title, _content| {
            ws_guides.push(GuideEntry {
                path: doc_path.to_owned(),
                title: title.to_owned(),
                source: "workspace",
            });
        });
        ws_guides.sort_by(|a, b| a.path.cmp(&b.path));
        guides.extend(ws_guides);
    }

    let total = guides.len();
    let page_guides: Vec<Value> = guides
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|g| {
            json!({
                "path": g.path,
                "title": g.title,
                "source": g.source,
            })
        })
        .collect();
    let next_offset = offset.saturating_add(page_guides.len());
    let truncated = next_offset < total;
    let next_cursor: Option<String> = truncated.then(|| format_offset_cursor(next_offset));

    SurfaceResult::ok(json!({
        "guides": page_guides,
        "total": total,
        "truncated": truncated,
        "nextCursor": next_cursor,
    }))
}

#[allow(clippy::too_many_arguments)]
fn render_doc_response(
    path: &str,
    source: &'static str,
    title: &str,
    content: &str,
    cursor: Option<ReadCursor>,
    section: Option<&str>,
    start_line_arg: Option<u32>,
    max_lines: u32,
    max_bytes: u32,
) -> SurfaceResult {
    let (start_line, start_byte_offset, matched_section) = if let Some(cur) = cursor {
        let matched = section.and_then(|q| find_section_line(content, q).map(|(_, h)| h));
        (cur.line, cur.byte_offset, matched)
    } else if let Some(sec_query) = section {
        let Some((line_no, heading)) = find_section_line(content, sec_query) else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "section_not_found",
                "Requested documentation section was not found.",
                false,
            );
        };
        (line_no, 0, Some(heading))
    } else {
        (start_line_arg.unwrap_or(1), 0, None)
    };

    SurfaceResult::ok(slice_doc_content(
        path,
        source,
        title,
        content,
        start_line,
        start_byte_offset,
        max_lines,
        max_bytes,
        matched_section.as_deref(),
    ))
}

/// Executes `docs.read` with an explicit optional workspace root and host data directory.
pub(crate) fn read_doc(
    args: DocsReadArgs,
    workspace_root: Option<&Path>,
    data_dir: Option<&Path>,
) -> SurfaceResult {
    // When neither `path` nor `page` is supplied, list all available bundled and workspace guides.
    if args.path.is_none() && args.page.is_none() {
        return list_docs(args, workspace_root, data_dir);
    }

    let raw_path = match (&args.path, &args.page) {
        (Some(p), Some(pg)) => {
            if p.trim() != pg.trim() {
                return invalid_params("specify either path or page, not both.");
            }
            p.as_str()
        }
        (Some(p), None) => p.as_str(),
        (None, Some(pg)) => pg.as_str(),
        (None, None) => unreachable!(),
    };

    let normalized = match validate_doc_path(raw_path) {
        Ok(p) => p,
        Err(msg) => return invalid_params(msg),
    };

    if let Some(start_line) = args.start_line
        && start_line == 0
    {
        return invalid_params("startLine must be >= 1.");
    }
    let max_lines = args.max_lines.unwrap_or(DEFAULT_READ_MAX_LINES);
    if !(1..=MAX_READ_MAX_LINES).contains(&max_lines) {
        return invalid_params(format!(
            "maxLines must be between 1 and {MAX_READ_MAX_LINES}."
        ));
    }
    let max_bytes = args.max_bytes.unwrap_or(DEFAULT_READ_MAX_BYTES);
    if !(1..=MAX_READ_MAX_BYTES).contains(&max_bytes) {
        return invalid_params(format!(
            "maxBytes must be between 1 and {MAX_READ_MAX_BYTES}."
        ));
    }

    let cursor = match args.cursor.as_deref() {
        Some(raw) => match parse_read_cursor(raw) {
            Ok(cur) => Some(cur),
            Err(msg) => return invalid_params(msg),
        },
        None => None,
    };

    let section = match args.section.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return invalid_params("section must not be empty.");
            }
            if trimmed.encode_utf16().count() > MAX_SECTION_UTF16 {
                return invalid_params(format!(
                    "section must be at most {MAX_SECTION_UTF16} UTF-16 code units."
                ));
            }
            if trimmed
                .chars()
                .any(|c| c.is_control() && c != ' ' && c != '\t')
            {
                return invalid_params("section must not contain control characters.");
            }
            Some(trimmed)
        }
        None => None,
    };

    // Explicit `bundled/...` always resolves against bundled docs only.
    if normalized.starts_with("bundled/") {
        return match find_bundled_doc(&normalized) {
            Some(doc) => render_doc_response(
                doc.path,
                "bundled",
                doc.title,
                doc.content,
                cursor,
                section,
                args.start_line,
                max_lines,
                max_bytes,
            ),
            None => SurfaceResult::err(
                ErrorCode::NotFound,
                "doc_not_found",
                "Requested bundled documentation page was not found.",
                false,
            ),
        };
    }

    let explicit_workspace_prefix = normalized.starts_with("docs/");
    let rel_under_docs = normalized.strip_prefix("docs/").unwrap_or(&normalized);

    // Allow bare bundled topic lookup (e.g. `worktrees`) before enforcing workspace doc extensions.
    if !has_allowed_doc_extension(Path::new(rel_under_docs)) {
        if !explicit_workspace_prefix && let Some(doc) = find_bundled_doc(&normalized) {
            return render_doc_response(
                doc.path,
                "bundled",
                doc.title,
                doc.content,
                cursor,
                section,
                args.start_line,
                max_lines,
                max_bytes,
            );
        }
        return invalid_params(UNSUPPORTED_EXTENSION_MSG);
    }

    // Try workspace `<workspace>/docs/` first.
    if let Some(ws) = workspace_root
        && let Some(docs_root) = resolve_workspace_docs_root(ws, data_dir)
    {
        match read_workspace_doc(&docs_root, rel_under_docs) {
            Ok((display_path, content)) => {
                let title = extract_title(&display_path, &content);
                return render_doc_response(
                    &display_path,
                    "workspace",
                    &title,
                    &content,
                    cursor,
                    section,
                    args.start_line,
                    max_lines,
                    max_bytes,
                );
            }
            Err(WorkspaceReadError::PermissionDenied(msg)) => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "doc_path_denied",
                    msg,
                    false,
                );
            }
            Err(WorkspaceReadError::Invalid(msg)) => {
                return invalid_params(msg);
            }
            Err(WorkspaceReadError::NotFound) => {}
        }
    }

    // Fall back to bundled topic by bare filename when not explicitly scoped to `docs/`.
    if !explicit_workspace_prefix && let Some(doc) = find_bundled_doc(&normalized) {
        return render_doc_response(
            doc.path,
            "bundled",
            doc.title,
            doc.content,
            cursor,
            section,
            args.start_line,
            max_lines,
            max_bytes,
        );
    }

    SurfaceResult::err(
        ErrorCode::NotFound,
        "doc_not_found",
        "Requested documentation page was not found.",
        false,
    )
}

/// Host entrypoint for `docs.search`.
pub(crate) async fn handle_search(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: DocsSearchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let workspace_root = caller_workspace_root(host, caller).await;
    let data_dir = host.options().data_dir.clone();
    tokio::task::spawn_blocking(move || {
        search_docs(args, workspace_root.as_deref(), Some(&data_dir))
    })
    .await
    .unwrap_or_else(|_| {
        SurfaceResult::err(
            ErrorCode::Internal,
            "docs_search_failed",
            "Documentation search failed unexpectedly.",
            true,
        )
    })
}

/// Host entrypoint for `docs.read`.
pub(crate) async fn handle_read(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: DocsReadArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let workspace_root = caller_workspace_root(host, caller).await;
    let data_dir = host.options().data_dir.clone();
    tokio::task::spawn_blocking(move || read_doc(args, workspace_root.as_deref(), Some(&data_dir)))
        .await
        .unwrap_or_else(|_| {
            SurfaceResult::err(
                ErrorCode::Internal,
                "docs_read_failed",
                "Documentation read failed unexpectedly.",
                true,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_docs_search_ranks_paginates_and_truncates() {
        let res = search_docs(
            DocsSearchArgs {
                query: "symlinkDirectories buildOutputs".into(),
                limit: Some(5),
                scope: Some(DocsScope::Bundled),
                cursor: None,
            },
            None,
            None,
        );
        let SurfaceResult::Ok { value, .. } = res else {
            panic!("expected ok: {res:?}");
        };
        let matches = value["matches"].as_array().unwrap();
        assert!(!matches.is_empty());
        assert_eq!(matches[0]["path"], "bundled/worktrees.md");
        assert_eq!(matches[0]["source"], "bundled");
        assert!(matches[0]["line"].as_u64().unwrap() >= 1);
        assert_eq!(value["truncated"], false);
        assert!(value["nextCursor"].is_null());

        // Paginate across all bundled docs matching "GOAT" with limit=2.
        let mut cursor: Option<String> = None;
        let mut seen_paths: Vec<String> = Vec::new();
        let mut expected_total: Option<usize> = None;
        let mut pages = 0;
        loop {
            pages += 1;
            assert!(pages <= 20, "cursor pagination did not terminate");
            let page = search_docs(
                DocsSearchArgs {
                    query: "GOAT".into(),
                    limit: Some(2),
                    scope: Some(DocsScope::Bundled),
                    cursor: cursor.clone(),
                },
                None,
                None,
            );
            let SurfaceResult::Ok { value: pv, .. } = page else {
                panic!("expected ok page {pages}: {page:?}");
            };
            let total = pv["total"].as_u64().unwrap() as usize;
            assert!(total >= 8, "expected broad bundled guide coverage");
            if let Some(prev_total) = expected_total {
                assert_eq!(total, prev_total);
            } else {
                expected_total = Some(total);
            }
            let page_matches = pv["matches"].as_array().unwrap();
            assert!(!page_matches.is_empty());
            assert!(page_matches.len() <= 2);
            for item in page_matches {
                let p = item["path"].as_str().unwrap().to_owned();
                assert!(!seen_paths.contains(&p), "duplicate path across pages: {p}");
                seen_paths.push(p);
            }
            if pv["truncated"] == true {
                cursor = Some(
                    pv["nextCursor"]
                        .as_str()
                        .expect("truncated search must emit nextCursor")
                        .to_owned(),
                );
            } else {
                assert!(pv["nextCursor"].is_null());
                break;
            }
        }
        assert_eq!(seen_paths.len(), expected_total.unwrap());
        assert!(pages >= 2);
    }

    #[test]
    fn bundled_guides_cover_all_advertised_topics() {
        let listed = read_doc(DocsReadArgs::default(), None, None);
        let SurfaceResult::Ok { value, .. } = listed else {
            panic!("expected ok guide listing: {listed:?}");
        };
        let guides = value["guides"].as_array().unwrap();
        assert_eq!(guides.len(), BUNDLED_DOCS.len());
        assert_eq!(
            value["total"].as_u64().unwrap() as usize,
            BUNDLED_DOCS.len()
        );
        assert_eq!(value["truncated"], false);
        assert!(value["nextCursor"].is_null());

        for topic in [
            "getting-started",
            "setup-and-configuration",
            "providers",
            "fleet-and-remote",
            "settings-and-environment",
            "worktrees",
            "slots-and-cli",
            "troubleshooting",
        ] {
            let expected = format!("bundled/{topic}.md");
            assert!(
                guides.iter().any(|g| g["path"] == expected),
                "missing bundled guide {expected} in listing"
            );
        }

        // Verify search finds dedicated guides for advertised topics.
        for (query, expected_path) in [
            (
                "provider.check provider.set_default",
                "bundled/providers.md",
            ),
            ("machine.trust remote mesh", "bundled/fleet-and-remote.md"),
            ("runtime slots CLI", "bundled/slots-and-cli.md"),
            (
                "troubleshooting locked worktree",
                "bundled/troubleshooting.md",
            ),
        ] {
            let res = search_docs(
                DocsSearchArgs {
                    query: query.into(),
                    limit: Some(3),
                    scope: Some(DocsScope::Bundled),
                    cursor: None,
                },
                None,
                None,
            );
            let SurfaceResult::Ok { value: sv, .. } = res else {
                panic!("expected ok for {query}: {res:?}");
            };
            assert_eq!(
                sv["matches"][0]["path"], expected_path,
                "unexpected top match for {query}: {sv}"
            );
        }
    }

    #[test]
    fn search_rejects_empty_and_invalid_queries_and_cursors() {
        for bad in ["", "   ", "hello\0world", "line1\nline2"] {
            let res = search_docs(
                DocsSearchArgs {
                    query: bad.into(),
                    limit: None,
                    scope: None,
                    cursor: None,
                },
                None,
                None,
            );
            assert!(
                matches!(res, SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest),
                "expected invalid request for {bad:?}, got {res:?}"
            );
        }
        let bad_limit = search_docs(
            DocsSearchArgs {
                query: "worktree".into(),
                limit: Some(0),
                scope: None,
                cursor: None,
            },
            None,
            None,
        );
        assert!(matches!(
            bad_limit,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest
        ));
        for bad_cursor in ["", "bogus", "offset:-1", "offset:abc", "line:1"] {
            let res = search_docs(
                DocsSearchArgs {
                    query: "worktree".into(),
                    limit: Some(5),
                    scope: None,
                    cursor: Some(bad_cursor.into()),
                },
                None,
                None,
            );
            assert!(
                matches!(res, SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest),
                "expected invalid cursor rejection for {bad_cursor:?}, got {res:?}"
            );
        }
    }

    #[test]
    fn docs_read_without_path_lists_bundled_and_workspace_guides_with_pagination() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(docs.join("guides")).unwrap();
        std::fs::write(docs.join("guides/alpha.md"), "# Alpha Guide\nDetails.\n").unwrap();
        std::fs::write(docs.join("notes.adoc"), "# AsciiDoc Notes\nDetails.\n").unwrap();
        // Non-doc extension must not appear in guide list.
        std::fs::write(docs.join("helper.sh"), "#!/bin/sh\necho hi\n").unwrap();

        let first = read_doc(
            DocsReadArgs {
                max_lines: Some(3),
                ..Default::default()
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: fv, .. } = first else {
            panic!("expected ok: {first:?}");
        };
        let total = fv["total"].as_u64().unwrap() as usize;
        assert_eq!(total, BUNDLED_DOCS.len() + 2);
        assert_eq!(fv["guides"].as_array().unwrap().len(), 3);
        assert_eq!(fv["truncated"], true);
        let mut cursor = fv["nextCursor"].as_str().unwrap().to_owned();
        let mut all_paths: Vec<String> = fv["guides"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["path"].as_str().unwrap().to_owned())
            .collect();

        loop {
            let next = read_doc(
                DocsReadArgs {
                    max_lines: Some(4),
                    cursor: Some(cursor),
                    ..Default::default()
                },
                Some(dir.path()),
                None,
            );
            let SurfaceResult::Ok { value: nv, .. } = next else {
                panic!("expected ok: {next:?}");
            };
            for g in nv["guides"].as_array().unwrap() {
                all_paths.push(g["path"].as_str().unwrap().to_owned());
            }
            if nv["truncated"] == true {
                cursor = nv["nextCursor"].as_str().unwrap().to_owned();
            } else {
                assert!(nv["nextCursor"].is_null());
                break;
            }
        }
        assert_eq!(all_paths.len(), total);
        assert!(all_paths.contains(&"docs/guides/alpha.md".to_owned()));
        assert!(all_paths.contains(&"docs/notes.adoc".to_owned()));
        assert!(!all_paths.iter().any(|p| p.ends_with(".sh")));
    }

    #[test]
    fn docs_read_supports_page_alias_section_jump_and_cursor_continuation() {
        // Jump to section via `page` alias and paginate with `nextCursor`.
        let first = read_doc(
            DocsReadArgs {
                page: Some("bundled/worktrees.md".into()),
                section: Some("goat.json Fields".into()),
                max_lines: Some(3),
                ..Default::default()
            },
            None,
            None,
        );
        let SurfaceResult::Ok { value: fv, .. } = first else {
            panic!("expected ok: {first:?}");
        };
        assert_eq!(fv["path"], "bundled/worktrees.md");
        assert_eq!(fv["section"], "`goat.json` Fields");
        assert!(
            fv["content"]
                .as_str()
                .unwrap()
                .starts_with("## `goat.json` Fields")
        );
        assert_eq!(fv["truncated"], true);
        let next_cursor = fv["nextCursor"].as_str().unwrap().to_owned();
        let end_line_1 = fv["endLine"].as_u64().unwrap();

        let second = read_doc(
            DocsReadArgs {
                page: Some("bundled/worktrees.md".into()),
                cursor: Some(next_cursor),
                max_lines: Some(100),
                ..Default::default()
            },
            None,
            None,
        );
        let SurfaceResult::Ok { value: sv, .. } = second else {
            panic!("expected ok: {second:?}");
        };
        assert_eq!(sv["startLine"].as_u64().unwrap(), end_line_1 + 1);
        assert_eq!(sv["truncated"], false);
        assert!(sv["nextCursor"].is_null());
        assert!(
            sv["content"]
                .as_str()
                .unwrap()
                .contains("symlinkDirectories")
        );

        // Missing section returns NotFound cleanly.
        let missing = read_doc(
            DocsReadArgs {
                path: Some("bundled/worktrees.md".into()),
                section: Some("Nonexistent Heading".into()),
                ..Default::default()
            },
            None,
            None,
        );
        assert!(matches!(
            missing,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::NotFound && error.reason == "section_not_found"
        ));

        // Conflicting path and page returns InvalidRequest.
        let conflict = read_doc(
            DocsReadArgs {
                path: Some("bundled/worktrees.md".into()),
                page: Some("bundled/providers.md".into()),
                ..Default::default()
            },
            None,
            None,
        );
        assert!(matches!(
            conflict,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest
        ));
    }

    #[test]
    fn workspace_docs_search_and_read_with_utf8_byte_and_line_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(docs.join("guides")).unwrap();
        std::fs::write(
            docs.join("guides/deploy.md"),
            "# Deployment Guide\nLine 2: alpha 😀 beta\nLine 3: gamma\nLine 4: delta\n",
        )
        .unwrap();
        // Hidden file and binary file must be ignored by search.
        std::fs::write(docs.join(".secret.md"), "Deployment Guide secret").unwrap();
        std::fs::write(docs.join("binary.md"), b"Deployment\0Guide").unwrap();

        let search = search_docs(
            DocsSearchArgs {
                query: "Deployment Guide".into(),
                limit: Some(10),
                scope: Some(DocsScope::Workspace),
                cursor: None,
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: sv, .. } = search else {
            panic!("expected ok: {search:?}");
        };
        let matches = sv["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["path"], "docs/guides/deploy.md");
        assert_eq!(matches[0]["source"], "workspace");
        assert_eq!(matches[0]["title"], "Deployment Guide");

        // Read bounded by startLine + maxLines, then follow nextCursor to EOF.
        let read = read_doc(
            DocsReadArgs {
                path: Some("guides/deploy.md".into()),
                start_line: Some(2),
                max_lines: Some(2),
                max_bytes: Some(1024),
                ..Default::default()
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: rv, .. } = read else {
            panic!("expected ok: {read:?}");
        };
        assert_eq!(rv["path"], "docs/guides/deploy.md");
        assert_eq!(rv["source"], "workspace");
        assert_eq!(rv["totalLines"], 4);
        assert_eq!(rv["startLine"], 2);
        assert_eq!(rv["endLine"], 3);
        assert_eq!(rv["truncated"], true);
        assert_eq!(rv["nextCursor"], "line:4");
        assert_eq!(rv["content"], "Line 2: alpha 😀 beta\nLine 3: gamma");

        let cont = read_doc(
            DocsReadArgs {
                path: Some("guides/deploy.md".into()),
                cursor: Some(rv["nextCursor"].as_str().unwrap().into()),
                max_lines: Some(2),
                max_bytes: Some(1024),
                ..Default::default()
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: cv, .. } = cont else {
            panic!("expected ok: {cont:?}");
        };
        assert_eq!(cv["startLine"], 4);
        assert_eq!(cv["endLine"], 4);
        assert_eq!(cv["truncated"], false);
        assert!(cv["nextCursor"].is_null());
        assert_eq!(cv["content"], "Line 4: delta");

        // Read bounded by maxBytes in the middle of a multi-byte UTF-8 emoji and continue!
        let tiny = read_doc(
            DocsReadArgs {
                path: Some("docs/guides/deploy.md".into()),
                start_line: Some(2),
                max_lines: Some(10),
                max_bytes: Some(16), // lands inside the 4-byte emoji
                ..Default::default()
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: tv, .. } = tiny else {
            panic!("expected ok: {tiny:?}");
        };
        let content = tv["content"].as_str().unwrap();
        assert!(content.len() <= 16);
        assert_eq!(content, "Line 2: alpha ");
        assert_eq!(tv["truncated"], true);
        let mid_cursor = tv["nextCursor"].as_str().unwrap().to_owned();

        let tiny_next = read_doc(
            DocsReadArgs {
                path: Some("docs/guides/deploy.md".into()),
                cursor: Some(mid_cursor),
                max_lines: Some(10),
                max_bytes: Some(16),
                ..Default::default()
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: tnv, .. } = tiny_next else {
            panic!("expected ok: {tiny_next:?}");
        };
        assert_eq!(tnv["content"], "😀 beta");
        assert_eq!(tnv["truncated"], true);
        assert_eq!(tnv["nextCursor"], "line:3");
    }

    #[test]
    fn docs_read_enforces_extension_allowlist() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("run.sh"), "#!/bin/sh\necho secret\n").unwrap();
        std::fs::write(docs.join("main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(docs.join("config.json"), "{\"token\": \"nope\"}\n").unwrap();
        std::fs::write(docs.join("guide.adoc"), "# AsciiDoc Guide\nHello.\n").unwrap();

        for disallowed in [
            "docs/run.sh",
            "run.sh",
            "docs/main.rs",
            "main.rs",
            "docs/config.json",
            "config.json",
        ] {
            let res = read_doc(
                DocsReadArgs {
                    path: Some(disallowed.into()),
                    ..Default::default()
                },
                Some(dir.path()),
                None,
            );
            assert!(
                matches!(res, SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest),
                "expected InvalidRequest for disallowed extension {disallowed:?}, got {res:?}"
            );
        }

        // Allowed .adoc extension succeeds.
        let allowed = read_doc(
            DocsReadArgs {
                path: Some("docs/guide.adoc".into()),
                ..Default::default()
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value, .. } = allowed else {
            panic!("expected ok for .adoc: {allowed:?}");
        };
        assert_eq!(value["title"], "AsciiDoc Guide");

        // Bare bundled topic name without extension still resolves to bundled guide.
        let bare = read_doc(
            DocsReadArgs {
                path: Some("worktrees".into()),
                ..Default::default()
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: bv, .. } = bare else {
            panic!("expected ok for bare bundled topic: {bare:?}");
        };
        assert_eq!(bv["path"], "bundled/worktrees.md");
        assert_eq!(bv["source"], "bundled");
    }

    #[cfg(unix)]
    #[test]
    fn docs_read_rejects_traversal_and_symlink_escapes_without_leaking_paths() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let docs = workspace.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let outside_secret = dir.path().join("outside-secret.txt");
        std::fs::write(&outside_secret, "TOP_SECRET_OUTSIDE_FILE").unwrap();
        let real_doc = docs.join("real.md");
        std::fs::write(&real_doc, "# Real Doc\nAllowed content.\n").unwrap();

        // Symlink inside docs/ pointing outside docs/.
        std::os::unix::fs::symlink(&outside_secret, docs.join("escape.md")).unwrap();
        // Symlink inside docs/ pointing to another file inside docs/ (must also be rejected).
        let internal_link = docs.join("internal-link.md");
        std::os::unix::fs::symlink(&real_doc, &internal_link).unwrap();
        // Dangling symlink inside docs/.
        std::os::unix::fs::symlink(dir.path().join("missing.md"), docs.join("dangling.md"))
            .unwrap();
        // Subdirectory (non-regular file).
        std::fs::create_dir_all(docs.join("subdir")).unwrap();

        // Direct O_NOFOLLOW syscall check: opening a symlink directly must fail with ELOOP.
        let open_err = open_regular_file_nofollow(&internal_link)
            .expect_err("O_NOFOLLOW must reject opening a symlink");
        assert_eq!(open_err.raw_os_error(), Some(libc::ELOOP));

        let traversal_cases = [
            "../outside-secret.txt",
            "docs/../../outside-secret.txt",
            "/etc/passwd",
            "C:\\Windows\\win.ini",
            "guides\\..\\secret.md",
            "foo\0bar.md",
            "~/.ssh/id_rsa",
            ".git/config",
            "escape.md",
            "docs/escape.md",
            "internal-link.md",
            "docs/internal-link.md",
            "dangling.md",
            "subdir",
        ];

        let dir_str = dir.path().display().to_string();
        for bad in traversal_cases {
            let res = read_doc(
                DocsReadArgs {
                    path: Some(bad.into()),
                    ..Default::default()
                },
                Some(&workspace),
                None,
            );
            let SurfaceResult::Error { error } = res else {
                panic!("expected rejection for {bad:?}, got {res:?}");
            };
            assert!(
                matches!(
                    error.code,
                    ErrorCode::InvalidRequest | ErrorCode::PermissionDenied
                ),
                "unexpected error code for {bad:?}: {error:?}"
            );
            assert!(
                !error.message.contains(&dir_str)
                    && !error.message.contains("TOP_SECRET_OUTSIDE_FILE"),
                "error leaked host path or secret for {bad:?}: {}",
                error.message
            );
        }
    }
}
