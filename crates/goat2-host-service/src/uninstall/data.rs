//! The data folder: kept by default, removed with --purge-data only when it holds nothing but GOAT's own files.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_fleet::decommission::{WipeCategory, WipeRoots, WipeTarget, check_wipe_path};

use super::{Entry, Kind, Plan, Report, Request, users};
use crate::decommission::{FinalizeWipeItem, STORE_LOCK, SystemEffects, wipe_data_folder};
use crate::keepalive::same_folder;

/// Files every host start leaves in its data folder; a folder without them is not one of GOAT's.
const MARKERS: [&str; 2] = [STORE_LOCK, "generation"];
/// What a person loses with the data folder, as the uninstall tells them.
const CONTENTS: &str =
    "conversations, settings, sign-ins, and the apps installed in GOAT with their data";
/// The folders GOAT's channels use. They are GOAT's alone.
const CHANNEL_FOLDERS: [&str; 3] = [".goat2", ".goat2-release", ".goat2-dev"];
/// Folders in `~/.goat2` that every data folder of this user shares: the workspace leases that keep two hosts out of
/// one checkout (goat2-host-worktree lease_registry.rs) and the update locks (update/activation.rs).
const SHARED: [&str; 2] = ["workspace-leases", "update-locks"];
/// What a host writes at the top of a data folder. A folder with any other name in it (chosen with --data-dir) may
/// hold a person's own files, so it is not purged. A missing name here only makes a purge refuse and say which.
const KNOWN: &[&str] = &[
    ".goat2-service.lock",
    "account-health.json",
    "acp-registry",
    "agent-downloads",
    "antigravity-tmp",
    "approved-setup-scripts.json",
    "apps",
    "artifact-ai",
    "artifact-shares",
    "artifacts",
    "attachment-uploads",
    "attention.jsonl",
    "attention.seq",
    "audit",
    "auth",
    "auto-raft",
    "auto-resume-breaker.json",
    "auto-update.json",
    "auto-update.log",
    "auto_hub",
    "bin",
    "board-mesh",
    "bot",
    "bot-api-scratch",
    "bot-api.json",
    "bot-board-flows.json",
    "bot-reply-obligations.json",
    "bot-reply-sinks.json",
    "bot-waits.json",
    "bot-work-ledger.json",
    "bots",
    "builtin-skills",
    "cache",
    "caches",
    "cards.sqlite",
    "channel-attachment-staging",
    "channels",
    "checkpoints",
    "chrome-bridge",
    "claude-cwd-links",
    "claude-home",
    "claude-processes",
    "client-tokens.json",
    "client-tokens.lock",
    "cloud",
    "code_cell_journals.sqlite",
    "cold-threads-v1.jsonl",
    "computer-audit.jsonl",
    "computer-audit.lock",
    "computer-use-helper",
    "connector-access",
    "connector-auto-review",
    "connector-bot-readonly-allows.json",
    "connector-google-ai-transfer.json",
    "connector-packages",
    "connector-private-output-threads.log",
    "connector-purge",
    "connector-standing-grants.json",
    "connector-tool-tiers.json",
    "connector_peer_bot_bindings.json",
    "connectors",
    "control",
    "control-runs.json",
    "control-adoption.json",
    "cua",
    "cua-driver",
    "decision-routes.json",
    "decommission-finalize.json",
    "decommission-hooks.json",
    "deleted-threads",
    "device",
    "device-replacement-intent.json",
    "diagnostics-consent-tickets.json",
    "email-triggers",
    "environment-id",
    "external_jobs.sqlite",
    "external_mailboxes.sqlite",
    "fleet",
    "fleet-assignment.json",
    "fleet-rollout.json",
    "forge-credentials",
    "fork-snapshot-repositories",
    "gateway.sqlite",
    "generation",
    "github-app.json",
    "goat1-sign-in-checked",
    "goat2-publish-intent.json",
    "held-queues.json",
    "host.json",
    "html-preview-profiles",
    "hub-transfer.sqlite",
    "hub-writes.frozen",
    "identity-confirmed",
    "keybindings.json",
    "keys",
    "live-actions.sqlite",
    "live-heads-epoch",
    "live_progress.sqlite",
    "logs",
    "machine-decommissions.json",
    "managed-secrets.json",
    "mcp-keys",
    "mcp-keys.refused",
    "mcp-keys.sqlite",
    "media-gen",
    "memory",
    "memory_policy_stamps.json",
    "mesh",
    "models",
    "observed-checks.json",
    "offload",
    "opencodex-child-link.json",
    "opencodex-home-links.json",
    "outbound_webhooks.sqlite",
    "overlay-mesh.json",
    "owh-secrets",
    "peer-request-key-salt",
    "pen",
    "phones.json",
    "pool",
    "pr-links.json",
    "pr-watches.json",
    "proactive",
    "proactive-activity.sqlite",
    "proactive-default-on-v1.done",
    "project-servers.sqlite",
    "projects.json",
    "projects.json.lock",
    "provider-catalog-cache.json",
    "provider-homes",
    "provider-instances.json",
    "provider-managed-installs.json",
    "provider-secrets.json",
    "provider-secrets.json.wal",
    "providers",
    "push-relay.json",
    "push-seal.json",
    "push-seal.used",
    "question-clock-freeze.json",
    "queue-revisions.json",
    "release-keyring.json",
    "remote-dispatch",
    "remote_cards.sqlite",
    "remote_mcp.json",
    "repos",
    "reverts.json",
    "review-findings",
    "run",
    "runtime-locations",
    "sandbox_probe.json",
    "scheduled-tasks.sqlite",
    "scratch",
    "search.sqlite",
    "secret-burn.current",
    "secret-files",
    "secret-providers.json",
    "secrets",
    "server-owner.log",
    "server-update.log",
    "service.env",
    "service.log",
    "session-catalog-cache.json",
    "settings",
    "settings.json",
    "shell-env-cache.json",
    "sidecars",
    "site_notes.sqlite",
    "skills",
    "slots",
    "speech",
    "ssh-home-unavailable",
    "ssh-scratch",
    "stall-monitor.json",
    "stalls.ndjson",
    "storage-reclaim-moves.json",
    "storage-reclaim.json",
    "store.lock",
    "team-routines",
    "terminal-sessions.json",
    "thread-delete-receipts.json",
    "thread-files",
    "thread-groups",
    "thread-prs.json",
    "threads",
    "tool-output",
    "tools",
    "trash",
    "ui-state.json",
    "update-locks",
    "upload-parts",
    "uploads",
    "usage-ledger-cursor.json",
    "usage-ledger-cursor.sqlite3",
    "usage-ledger-cursor.sqlite3.lock",
    "usage-pricing-cache.json",
    "vault-state.json",
    "workspace-leases",
    "worktree-cleanup-preview.json",
    "worktree-launch",
    "worktree-removals.json",
    "worktree-restore-pending",
    "worktree-snapshots.json",
    "worktrees",
];

/// The database that SQLite keeps this file beside (cards.sqlite for cards.sqlite-wal). Every other name stays as it is,
/// a person's logs-journal too.
fn database(name: &str) -> &str {
    ["-wal", "-shm", "-journal"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .filter(|base| base.ends_with(".sqlite") || base.ends_with(".sqlite3"))
        .unwrap_or(name)
}

fn is_known(name: &str) -> bool {
    // Match save_cache's nonce before stripping SQLite suffixes.
    if let Some(suffix) = name.strip_prefix("shell-env-cache.json")
        && !suffix.is_empty()
    {
        return suffix.strip_prefix(".tmp.").is_some_and(|nonce| {
            nonce.len() == 32
                && nonce
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
    }
    KNOWN.contains(&database(name))
        || (name.starts_with("server-update-") && name.ends_with(".fence"))
        // A finalizer that ended early did not take it away.
        || (name.starts_with("goat2-decommission-") && name.ends_with(".go"))
}

/// Names in [KNOWN] that a person's own folder can have just as well, with what a host keeps in them. Anything else in
/// them is the person's (private keys, for one).
const ORDINARY_NAMES: [(&str, &[&str]); 3] = [
    ("apps", &["apps.sqlite", "assets", "blobs", "kv", "run"]),
    ("keys", &["mcp-lazy.key"]),
    (
        "settings",
        &["client.json", "client.initialized", "theme-backgrounds"],
    ),
];

/// Whether a write of this file that was cut off leaves that name, .FILE.<process id>.<random>.tmp. Of the files in
/// [ORDINARY_NAMES] only these two are written that way, each with its own random part.
fn is_cut_off_write(name: &str, file: &str) -> bool {
    let is_random_part: fn(&str) -> bool = match file {
        // A u64 (goat2-host-gateway mcp_servers/lazy.rs).
        "mcp-lazy.key" => {
            |text| u64::from_str_radix(text, 16).is_ok_and(|number| format!("{number:x}") == text)
        }
        // A random UUID (goat2-host-kit durable_fs.rs).
        "client.json" => |text| {
            uuid::Uuid::try_parse(text).is_ok_and(|id| {
                id.get_version() == Some(uuid::Version::Random)
                    && id.get_variant() == uuid::Variant::RFC4122
                    && id.simple().to_string() == text
            })
        },
        _ => return false,
    };
    name.strip_prefix('.')
        .and_then(|rest| {
            let rest = rest.strip_prefix(file)?.strip_prefix('.')?;
            rest.strip_suffix(".tmp")?.split_once('.')
        })
        .is_some_and(|(pid, random)| {
            pid.parse::<std::num::NonZeroU32>()
                .is_ok_and(|id| id.to_string() == pid)
                && is_random_part(random)
        })
}

/// Whether this name in the data folder can be a host's: always, except for one of [ORDINARY_NAMES] that is no
/// folder, cannot be read or has other files in it.
fn holds_hosts_files(dir: &Path, name: &str) -> bool {
    let Some((_, files)) = ORDINARY_NAMES.iter().find(|(known, _)| *known == name) else {
        return true;
    };
    let folder = dir.join(name);
    let hosts = |entry: std::io::Result<std::fs::DirEntry>| {
        entry.is_ok_and(|entry| {
            let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
            let name = entry.file_name();
            let name = name.to_string_lossy();
            files.contains(&database(&name))
                || (is_file && files.iter().any(|file| is_cut_off_write(&name, file)))
        })
    };
    std::fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir())
        && std::fs::read_dir(&folder).is_ok_and(|mut entries| entries.all(hosts))
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn is_data_folder(dir: &Path) -> bool {
    MARKERS
        .iter()
        .all(|name| std::fs::symlink_metadata(dir.join(name)).is_ok_and(|m| m.is_file()))
}

/// The other data folders of this account that GOAT's channels use.
fn other_data_folders(request: &Request) -> Vec<PathBuf> {
    CHANNEL_FOLDERS
        .iter()
        .map(|name| request.home.join(name))
        .filter(|dir| is_data_folder(dir) && !same_folder(dir, &request.data_dir))
        .collect()
}

/// How many servers hold a workspace lease registration (each holds the lock of its file for its life).
fn lease_holders(leases: &Path) -> usize {
    names_in(leases)
        .iter()
        .filter(|name| name.ends_with(".holder"))
        .filter(|name| match std::fs::File::open(leases.join(name)) {
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
            Ok(file) => match file.try_lock_shared() {
                Ok(()) => {
                    let _ = file.unlock();
                    false
                }
                Err(_) => true,
            },
        })
        .count()
}

/// The shared folders that must stay when this data folder is purged. Its own host, while it runs, is one holder.
fn shared_to_keep(request: &Request) -> Vec<&'static str> {
    let dir = &request.data_dir;
    if !same_folder(dir, &request.home.join(".goat2")) {
        return Vec::new();
    }
    let present: Vec<&'static str> = SHARED
        .into_iter()
        .filter(|name| dir.join(name).is_dir())
        .collect();
    let used = !other_data_folders(request).is_empty()
        || lease_holders(&dir.join(SHARED[0])) > usize::from(users::live_host(dir).is_some());
    if used { present } else { Vec::new() }
}

fn roots(request: &Request) -> WipeRoots {
    WipeRoots {
        home: request.home.clone(),
        data_dir: request.data_dir.clone(),
    }
}

/// Why the data folder must not be deleted; None when it may be.
fn refusal(request: &Request, used_by: &[String]) -> Option<String> {
    let dir = &request.data_dir;
    let target = WipeTarget {
        category: WipeCategory::GoatData,
        path: dir.clone(),
    };
    if let Err(refusal) = check_wipe_path(&target, &roots(request)) {
        return Some(refusal.message);
    }
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Some(format!(
            "{} is a link; pass the folder it leads to with --data-dir to delete its data",
            dir.display()
        ));
    }
    if !is_data_folder(dir) {
        return Some(format!(
            "{} does not look like a GOAT 2 data folder (no {}), so --purge-data does not delete it",
            dir.display(),
            MARKERS.join(" and ")
        ));
    }
    let names = names_in(dir);
    let channel = CHANNEL_FOLDERS
        .iter()
        .any(|name| *dir == request.home.join(name));
    let strange: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| {
            *name == ".git"
                || is_data_folder(&dir.join(name))
                || (!channel && (!is_known(name) || !holds_hosts_files(dir, name)))
        })
        .collect();
    if !strange.is_empty() {
        return Some(format!(
            "{} also holds what GOAT did not create ({}); move it away, or delete the folder yourself",
            dir.display(),
            strange.join(", ")
        ));
    }
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if !used_by.is_empty() && real(&request.prefix).starts_with(real(dir)) {
        return Some(format!(
            "{} holds an install that is still used by {}",
            dir.display(),
            used_by.join(", ")
        ));
    }
    None
}

/// Takes the lock a Pen 2 node holds on its folder for its life (pen/internal/daemon lockDaemon), whichever install
/// started it and whether or not it answers. Err when one still runs after `wait`; None when none ever ran here.
pub(super) fn pen_lock(dir: &Path, wait: Duration) -> Result<Option<std::fs::File>, String> {
    let path = dir.join("pen/daemon.lock");
    let file = match std::fs::File::options().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot open {}: {e}", path.display())),
    };
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(format!(
                    "a Pen 2 node that this uninstall does not stop still uses {}; stop it with goat2-pen down first",
                    dir.join("pen").display()
                ));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!("cannot lock {}: {e}", path.display()));
            }
        }
    }
}

/// Worktrees GOAT manages (`<data>/worktrees/<project>/<worktree>`).
fn worktrees(dir: &Path) -> usize {
    let root = dir.join("worktrees");
    names_in(&root)
        .iter()
        .map(|project| names_in(&root.join(project)).len())
        .sum()
}

pub(super) fn plan(request: &Request, used_by: &[String], plan: &mut Plan) {
    let dir = &request.data_dir;
    if std::fs::symlink_metadata(dir).is_err() {
        return;
    }
    if !request.purge_data {
        plan.kept.push(Entry::new(
            Kind::Data,
            dir.clone(),
            format!("{CONTENTS} (--purge-data deletes them)"),
        ));
        return;
    }
    if let Some(why) = refusal(request, used_by) {
        plan.blockers.push(why);
        return;
    }
    let stops_node = plan
        .remove
        .iter()
        .any(|e| matches!(e.kind, Kind::PenNode | Kind::PenService));
    if !stops_node && let Err(why) = pen_lock(dir, Duration::ZERO) {
        plan.blockers.push(why);
        return;
    }
    let mut detail = format!("all {CONTENTS}");
    let count = worktrees(dir);
    if count > 0 {
        detail.push_str(&format!(
            ", and the {count} git worktree(s) GOAT manages with any work in them that is not committed or pushed"
        ));
    }
    plan.remove
        .push(Entry::new(Kind::Data, dir.clone(), detail));
    keep_shared(request, &shared_to_keep(request), &mut plan.kept);
}

fn keep_shared(request: &Request, names: &[&str], kept: &mut Vec<Entry>) {
    kept.extend(names.iter().map(|name| {
        Entry::new(
            Kind::Data,
            request.data_dir.join(name),
            "every GOAT data folder of this account shares it",
        )
    }));
}

pub(super) fn apply(request: &Request, used_by: &[String], report: &mut Report) {
    let dir = &request.data_dir;
    if !request.purge_data || std::fs::symlink_metadata(dir).is_err() {
        return;
    }
    let entry = Entry::new(Kind::Data, dir.clone(), format!("all {CONTENTS}"));
    if let Some(why) = refusal(request, used_by) {
        report.failed.push(Entry {
            detail: why,
            ..entry
        });
        return;
    }
    // Held until the folder is gone, so that no node starts in it meanwhile. Windows cannot delete an open file.
    let pen = match pen_lock(dir, Duration::from_secs(10)) {
        Ok(lock) => lock.filter(|_| !cfg!(windows)),
        Err(why) => {
            report.failed.push(Entry {
                detail: why,
                ..entry
            });
            return;
        }
    };
    let keep = shared_to_keep(request);
    let item = FinalizeWipeItem {
        category: WipeCategory::GoatData.as_str().to_owned(),
        path: dir.clone(),
    };
    let outcome = wipe_data_folder(&roots(request), &item, &SystemEffects::default(), &keep);
    drop(pen);
    match outcome["outcome"].as_str() {
        Some("removed") => {
            report.removed.push(entry);
            keep_shared(request, &keep, &mut report.kept);
        }
        Some("absent") => {}
        _ => report.failed.push(Entry {
            detail: outcome["message"]
                .as_str()
                .unwrap_or("it was not removed")
                .to_owned(),
            ..entry
        }),
    }
}
