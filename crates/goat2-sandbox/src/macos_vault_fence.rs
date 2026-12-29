//! Compile default-allow [crate::vault_fence] profiles anywhere and load only on macOS. Preserve
//! plan order and deny named files last because Seatbelt uses the last match.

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

/// Block service prefixes that run code outside the profile, including `simctl spawn`, Xcode
/// previews and tests, and Shortcuts scripts. Builds using simulator APIs for asset catalogs can
/// also fail.
const DENIED_STARTERS: &[&str] = &[
    "com.apple.CoreSimulator.",
    "com.apple.dt.previewsd",
    "com.apple.testmanagerd",
    "com.apple.siri.VoiceShortcuts",
];

/// Explicitly deny each external launch route under default allow, including launchd jobs,
/// LaunchServices and Apple events.
const DENIED_STARTS: &[&str] = &["job-creation", "lsopen", "appleevent-send"];

/// An older state of the disk would show the hidden folders under a new name.
const DENIED_MOUNTS: &[&str] = &["fs-snapshot-mount"];

/// The tops of the disk that holds the home folders. See `above_hidden`.
const DISK_TOPS: &[&str] = &["/", "/System/Volumes/Data"];

/// Recipients trust GOAT's input permissions without checking the agent profile. Block per-process
/// Accessibility lookups and window server access to prevent injected input. This also prevents
/// windows and screenshots.
const DENIED_INPUT: &[&str] = &[
    "hid-control",
    "mach-lookup (local-name \"com.apple.axserver\")",
    "mach-lookup (global-name-prefix \"com.apple.iphone.axserver\")",
    "mach-lookup (global-name \"com.apple.windowserver.active\")",
];

/// Restrict process inspection and control while preserving visibility within the process tree.
const OWN_PROCESSES_ONLY: &[&str] = &[
    "process-info*",
    "mach-priv-task-port",
    "mach-task-read",
    "mach-task-inspect",
];

/// Deny lookup of this absent service to identify fenced processes in `macos_fenced_processes`.
pub(crate) const FENCE_MARKER: &str = "si.goat.vault-fence.marker";

/// Mark creation denials for missing paths that the kernel cannot query directly.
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
    // `clonefile` checks only the root of a recursive copy. Block ancestors of hidden paths.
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
                // Hard links alias protected files under unchecked names. Clones are independent
                // copies.
                for operation in ["file-write*", "file-link"] {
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
    // Replacing a data link or its ancestor would redirect the next session's fence.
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

/// Fence this process and descendants. Exit without launching the program on refusal.
#[cfg(target_os = "macos")]
pub fn enter_vault_fence(
    policy: &crate::vault_fence::VaultFencePolicy,
) -> Result<(), crate::vault_fence::FenceRefusal> {
    enter_vault_fence_with(policy, None).map(drop)
}

/// [enter_vault_fence] reusing [crate::compile_vault_fence] output only for an exact profile match.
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
