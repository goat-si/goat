//! What is installed under the tools folder: listing its command folders and removing an agent's binaries.

use std::io;
use std::path::{Path, PathBuf};

use super::super::archive;
use super::super::platform_candidates;

use super::receipt::decode_receipt;
use super::{Installer, RegistryError, encode_uri_component, exists, join_segments};

/// Version directories sort like `localeCompare(.., {numeric: true})`: digit runs by value.
pub(super) fn numeric_compare(left: &str, right: &str) -> std::cmp::Ordering {
    fn chunks(s: &str) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for c in s.chars() {
            let digit = c.is_ascii_digit();
            match out.last_mut() {
                Some((d, run)) if *d == digit => run.push(c),
                _ => out.push((digit, c.to_string())),
            }
        }
        out
    }
    let (a, b) = (chunks(left), chunks(right));
    for (x, y) in a.iter().zip(&b) {
        let order = if x.0 && y.0 {
            let (xs, ys) = (x.1.trim_start_matches('0'), y.1.trim_start_matches('0'));
            xs.len().cmp(&ys.len()).then_with(|| xs.cmp(ys))
        } else {
            x.1.to_lowercase().cmp(&y.1.to_lowercase())
        };
        if order.is_ne() {
            return order;
        }
    }
    a.len().cmp(&b.len()).then_with(|| left.cmp(right))
}

fn dedupe(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for p in paths {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

impl Installer {
    /// v1 `AcpRegistrySupport.ts:229-318`: directories holding managed registry commands (package
    /// bin directories with a valid receipt, then installed binaries for this platform).
    pub fn managed_binary_directories(&self) -> Vec<PathBuf> {
        let mut directories: Vec<PathBuf> = Vec::new();
        let list = |dir: &Path| -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .map(|it| {
                    it.flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        };
        let receipts = self.package_receipts_directory();
        for file in list(&receipts) {
            let Some(receipt) = std::fs::read_to_string(receipts.join(&file))
                .ok()
                .and_then(|t| decode_receipt(&t))
            else {
                continue;
            };
            if receipt.command_is_in(&self.package_bin_in(
                &receipt.agent_id,
                &receipt.agent_version,
                receipt.distribution,
            )) {
                directories.push(PathBuf::from(&receipt.bin_directory));
            }
        }
        let Some(target) = self.platform_target() else {
            return dedupe(directories);
        };
        let cached = std::fs::read(self.registry_directory().join("registry.json"))
            .ok()
            .and_then(|b| super::super::index::decode(&b).ok())
            .map(|i| i.agents)
            .unwrap_or_default();
        for agent in list(&self.tools_dir) {
            let mut versions = list(&self.tools_dir.join(&agent));
            versions.sort_by(|a, b| numeric_compare(b, a));
            for version in versions {
                for candidate in platform_candidates(Some(target)) {
                    let install_root = self.tools_dir.join(&agent).join(&version).join(candidate);
                    if !exists(&install_root) {
                        continue;
                    }
                    let segments = cached
                        .iter()
                        .find(|a| a.id == agent && encode_uri_component(&a.version) == version)
                        .and_then(|a| a.distribution.binary.as_ref()?.get(candidate))
                        .and_then(|t| archive::normalize_registry_command_path(&t.cmd));
                    let directory = match segments {
                        None => install_root,
                        Some(s) => join_segments(install_root, &s[..s.len() - 1]),
                    };
                    if exists(&directory) {
                        directories.push(directory);
                    }
                }
            }
        }
        dedupe(directories)
    }

    /// v1 `AcpRegistrySupport.ts:1903-1943`: remove every platform directory of the agent, then
    /// empty version and agent directories. Returns whether anything was removed.
    pub fn remove_managed_binaries(&self, agent_id: &str) -> Result<bool, RegistryError> {
        let agent_root = self.tools_dir.join(agent_id);
        let existed = agent_root.try_exists().map_err(|_| {
            RegistryError::install_failed(format!(
                "Could not inspect the managed binary cache for ACP Registry agent {agent_id}."
            ))
        })?;
        if !existed {
            return Ok(false);
        }
        let platform_dir = regex::Regex::new(r"^(?:darwin|linux|windows)-(?:aarch64|x86_64)$")
            .expect("static regex");
        let mut removed = false;
        let mut remove = || -> io::Result<()> {
            for version in std::fs::read_dir(&agent_root)? {
                let version_root = version?.path();
                for entry in std::fs::read_dir(&version_root)? {
                    let entry = entry?;
                    if !platform_dir.is_match(&entry.file_name().to_string_lossy()) {
                        continue;
                    }
                    let path = entry.path();
                    if path.is_dir() {
                        std::fs::remove_dir_all(&path)?;
                    } else {
                        std::fs::remove_file(&path)?;
                    }
                    removed = true;
                }
                if std::fs::read_dir(&version_root)?.next().is_none() {
                    std::fs::remove_dir(&version_root)?;
                }
            }
            if std::fs::read_dir(&agent_root)?.next().is_none() {
                std::fs::remove_dir(&agent_root)?;
            }
            Ok(())
        };
        remove().map_err(|_| {
            RegistryError::install_failed(format!(
                "Could not remove managed binaries for ACP Registry agent {agent_id}."
            ))
        })?;
        Ok(removed)
    }
}
