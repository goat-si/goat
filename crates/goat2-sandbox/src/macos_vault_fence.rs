//! The macOS side of the Vault fence ([crate::vault_fence]): a Seatbelt profile that allows by default.
//!
//! The text is built and tested on every system. Only macOS can load it. The last matching rule decides,
//! so the rules follow the order of the plan, and the denies for named files come last.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::SandboxError;
use crate::macos::{escape_sbpl_string, push_with_macos_firmlinks};
use crate::vault_fence::{FenceMount, FencePlan};

/// The Keychain's services, and those that ask for Touch ID or the login password.
const DENIED_SERVICES: &[&str] = &[
    "com.apple.SecurityServer",
    "com.apple.secd",
    "com.apple.securityd.xpc",
    "com.apple.CoreAuthentication.agent",
    "com.apple.CoreAuthentication.agent.libxpc",
    "com.apple.CoreAuthentication.daemon",
    "com.apple.CoreAuthentication.daemon.libxpc",
];

/// Services of the system that start a program for whoever asks, outside the profile of the one that asked. All of a
/// service's names begin with one of these.
///
/// `simctl spawn` runs any program in a simulator, where it reads the files of this Mac. Previews and tests of Xcode and
/// Shortcuts with a shell script run what an agent wrote too. Builds that ask the simulator service, for example for an asset
/// catalog, may fail.
const DENIED_STARTERS: &[&str] = &[
    "com.apple.CoreSimulator.",
    "com.apple.dt.previewsd",
    "com.apple.testmanagerd",
    "com.apple.siri.VoiceShortcuts",
];

/// Asking launchd or another program to start something, which would then run without this profile: a launchd
/// job, a document or program opened through LaunchServices, and an Apple event. The profile allows by default,
/// so each needs its own rule.
const DENIED_STARTS: &[&str] = &["job-creation", "lsopen", "appleevent-send"];

/// An older state of the disk would show the hidden folders under a new name.
const DENIED_MOUNTS: &[&str] = &["fs-snapshot-mount"];

/// The tops of the disk that holds the home folders. See `above_hidden`.
const DISK_TOPS: &[&str] = &["/", "/System/Volumes/Data"];

/// Ways to press keys and buttons in other programs. The agent runs in GOAT's name, so a permission a person gave GOAT
/// for this counts for the agent too. A program that receives input checks only that permission, never the sender's
/// profile, so the sender must not get as far as sending.
///
/// The Accessibility API finds a program by a name of its own for each process, which makes it a local name. Posted
/// events go through the window server. Without it an agent cannot show windows or take screenshots either.
const DENIED_INPUT: &[&str] = &[
    "hid-control",
    "mach-lookup (local-name \"com.apple.axserver\")",
    "mach-lookup (global-name-prefix \"com.apple.iphone.axserver\")",
    "mach-lookup (global-name \"com.apple.windowserver.active\")",
];

/// Looking into other processes and getting control of them. A program and what it started stay visible to
/// each other.
const OWN_PROCESSES_ONLY: &[&str] = &[
    "process-info*",
    "mach-priv-task-port",
    "mach-task-read",
    "mach-task-inspect",
];

/// The name of a service that does not exist. Only a fence profile denies its lookup, which is how the host finds what still
/// runs behind one (`macos_fenced_processes`).
pub(crate) const FENCE_MARKER: &str = "si.goat.vault-fence.marker";

/// A name of the same kind for one path at which a fence lets nobody make anything. The kernel answers for files that are there
/// only, and this tells the host about the others.
pub(crate) fn kept_free_marker(path: &Path) -> String {
    let digest = Sha256::digest(path.as_os_str().as_encoded_bytes());
    let digest: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("si.goat.vault-fence.kept.{digest}")
}

/// Compile the Seatbelt profile for a plan.
pub fn compile_vault_fence_profile(plan: &FencePlan) -> Result<String, SandboxError> {
    let mut out = String::from("(version 1)\n(allow default)\n");
    let mut rule = |action: &str, operation: &str, matcher: &str, path: &Path| {
        for name in names(plan, path)? {
            out.push_str(&format!("({action} {operation} ({matcher} \"{name}\"))\n"));
        }
        Ok::<(), SandboxError>(())
    };
    let everything = [
        "file-read*",
        "file-write*",
        "file-link",
        "file-clone",
        "network-outbound",
    ];

    let mut pinned: BTreeSet<&Path> = BTreeSet::new();
    // `clonefile` copies a folder with everything in it, and the kernel asks about the folder alone. So nobody may clone one
    // that something hidden lies in.
    let mut above_hidden: BTreeSet<&Path> = DISK_TOPS.iter().map(Path::new).collect();
    for step in &plan.mounts {
        match step {
            FenceMount::Cover { path } | FenceMount::Hide { path, .. } => {
                for operation in everything {
                    rule("deny", operation, "subpath", path)?;
                }
                pinned.extend(folders_above(path));
                above_hidden.extend(folders_above(path));
            }
            FenceMount::Show {
                path, read_only, ..
            } => {
                rule("allow", "file-read*", "subpath", path)?;
                if *read_only {
                    for operation in ["file-write*", "file-link", "file-clone"] {
                        rule("deny", operation, "subpath", path)?;
                    }
                } else {
                    for operation in &everything[1..] {
                        rule("allow", operation, "subpath", path)?;
                    }
                    pinned.insert(path);
                }
                allow_lookup(plan, path, &mut rule)?;
            }
            FenceMount::Protect { path } => {
                // A hard link would give the file a second name, which these rules do not cover. A clone is a file of its own and
                // is denied as in the other places that agents only read.
                for operation in ["file-write*", "file-link", "file-clone"] {
                    rule("deny", operation, "subpath", path)?;
                }
                pinned.extend(folders_above(path));
            }
            FenceMount::Pin { path, .. } => {
                pinned.insert(path);
            }
            FenceMount::Link { path, .. } => {
                rule("allow", "file-read*", "literal", path)?;
                allow_lookup(plan, path, &mut rule)?;
            }
        }
    }
    for path in &plan.denied {
        for operation in everything {
            rule("deny", operation, "subpath", path)?;
        }
        // Also when nothing is there yet: whoever moves a folder above away can put a link in its place.
        pinned.extend(folders_above(path));
        above_hidden.extend(folders_above(path));
    }
    for path in &plan.denied_prefixes {
        for operation in everything {
            rule("deny", operation, "prefix", path)?;
        }
        pinned.extend(folders_above(path));
        above_hidden.extend(folders_above(path));
    }
    for path in &plan.startup {
        for operation in ["file-write*", "file-link"] {
            rule("deny", operation, "subpath", path)?;
        }
        pinned.extend(folders_above(path));
    }
    for path in &plan.missing_parents {
        rule("deny", "file-write-create", "literal", path)?;
    }
    // A data folder given as a link: whoever replaces the link or a folder above it decides what the next
    // session hides.
    for (given, _) in &plan.aliases {
        pinned.insert(given);
        pinned.extend(folders_above(given));
    }
    // Rules follow paths, so moving a folder above a hidden one would show it under a new name.
    for dir in pinned {
        rule("deny", "file-write-unlink", "literal", dir)?;
    }
    for dir in above_hidden {
        rule("deny", "file-clone", "literal", dir)?;
    }

    for service in DENIED_SERVICES.iter().chain([&FENCE_MARKER]) {
        out.push_str(&format!("(deny mach-lookup (global-name \"{service}\"))\n"));
    }
    for starter in DENIED_STARTERS {
        out.push_str(&format!(
            "(deny mach-lookup (global-name-prefix \"{starter}\"))\n"
        ));
    }
    for path in &plan.startup {
        let marker = kept_free_marker(path);
        out.push_str(&format!("(deny mach-lookup (global-name \"{marker}\"))\n"));
    }
    let denied = [DENIED_STARTS, DENIED_MOUNTS, DENIED_INPUT];
    for operation in denied.into_iter().flatten() {
        out.push_str(&format!("(deny {operation})\n"));
    }
    for operation in OWN_PROCESSES_ONLY {
        out.push_str(&format!(
            "(deny {operation})\n(allow {operation} (target same-sandbox))\n"
        ));
    }
    // Process numbers alone. Without them lsof fails even for the agent's own processes.
    out.push_str("(allow process-info-listpids)\n");
    for port in &plan.denied_loopback_ports {
        out.push_str(&format!(
            "(deny network-outbound (remote ip \"*:{port}\"))\n"
        ));
    }
    Ok(out)
}

fn folders_above(path: &Path) -> impl Iterator<Item = &Path> {
    path.ancestors()
        .skip(1)
        .filter(|dir| dir.parent().is_some())
}

/// Let the program look up the folders between a data folder and a visible one, without listing them.
fn allow_lookup(
    plan: &FencePlan,
    path: &Path,
    rule: &mut impl FnMut(&str, &str, &str, &Path) -> Result<(), SandboxError>,
) -> Result<(), SandboxError> {
    for dir in path.ancestors().skip(1) {
        let covered = plan.mounts.iter().any(
            |step| matches!(step, FenceMount::Cover { path: cover } if dir.starts_with(cover)),
        );
        if covered {
            rule("allow", "file-read-metadata", "literal", dir)?;
        }
    }
    Ok(())
}

/// Every name of `path`, escaped: itself, below a data folder as given, and its firmlinks.
fn names(plan: &FencePlan, path: &Path) -> Result<Vec<String>, SandboxError> {
    let mut paths: Vec<PathBuf> = vec![path.to_path_buf()];
    for (given, real) in &plan.aliases {
        if let Ok(rest) = path.strip_prefix(real) {
            paths.push(given.join(rest).components().collect());
        }
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for path in paths {
        let text = path.to_str().ok_or_else(|| SandboxError::InvalidPath {
            field: "vault_fence",
            path: path.to_string_lossy().into_owned(),
            reason: "path must be valid UTF-8",
        })?;
        push_with_macos_firmlinks(&mut out, &mut seen, text);
    }
    out.iter().map(|name| escape_sbpl_string(name)).collect()
}

/// Put this process and everything it starts behind the fence of `policy`. After a refusal the caller must
/// exit without starting the program.
#[cfg(target_os = "macos")]
pub fn enter_vault_fence(
    policy: &crate::vault_fence::VaultFencePolicy,
) -> Result<(), crate::vault_fence::FenceRefusal> {
    enter_vault_fence_with(policy, None).map(drop)
}

/// [enter_vault_fence] with the profile that [crate::compile_vault_fence] made earlier. It is used only when it belongs to
/// the profile this process needs now.
#[cfg(target_os = "macos")]
pub fn enter_vault_fence_with(
    policy: &crate::vault_fence::VaultFencePolicy,
    compiled: Option<&[u8]>,
) -> Result<crate::macos_compiled_profile::ProfileForm, crate::vault_fence::FenceRefusal> {
    use crate::macos_compiled_profile::{ProfileForm, apply, check_hidden};
    use crate::vault_fence::FenceRefusal;
    let plan = policy.plan()?;
    plan.require_protected(std::env::current_exe())?;
    let profile = compile_vault_fence_profile(&plan)
        .map_err(|err| FenceRefusal::unsupported(err.to_string()))?;
    if compiled.is_some_and(|compiled| apply(&profile, compiled)) {
        check_hidden(&plan)?;
        return Ok(ProfileForm::Compiled);
    }
    crate::macos::load_seatbelt_profile(profile)
        .map_err(|err| FenceRefusal::unsupported(err.to_string()))?;
    Ok(ProfileForm::Text)
}

#[cfg(all(test, unix))]
#[path = "macos_vault_fence_tests.rs"]
mod tests;
