//! The macOS side of the Vault fence ([crate::vault_fence]): a Seatbelt profile that allows by default.
//!
//! The text is built and tested on every system. Only macOS can load it. The last matching rule decides,
//! so the rules follow the order of the plan, and the denies for named files come last.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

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
    for step in &plan.mounts {
        match step {
            FenceMount::Cover { path } | FenceMount::Hide { path, .. } => {
                for operation in everything {
                    rule("deny", operation, "subpath", path)?;
                }
                pinned.extend(
                    path.ancestors()
                        .skip(1)
                        .filter(|dir| dir.parent().is_some()),
                );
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
                }
                allow_lookup(plan, path, &mut rule)?;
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
    }
    // Rules follow paths, so moving a folder above a hidden one would show it under a new name.
    for dir in pinned {
        rule("deny", "file-write-unlink", "literal", dir)?;
    }

    for service in DENIED_SERVICES {
        out.push_str(&format!("(deny mach-lookup (global-name \"{service}\"))\n"));
    }
    if let Some(port) = plan.denied_loopback_port {
        out.push_str(&format!(
            "(deny network-outbound (remote ip \"*:{port}\"))\n"
        ));
    }
    Ok(out)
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
    use crate::vault_fence::FenceRefusal;
    let profile = compile_vault_fence_profile(&policy.plan()?)
        .map_err(|err| FenceRefusal::unsupported(err.to_string()))?;
    crate::macos::load_seatbelt_profile(profile)
        .map_err(|err| FenceRefusal::unsupported(err.to_string()))
}

#[cfg(all(test, unix))]
#[path = "macos_vault_fence_tests.rs"]
mod tests;
