//! CLI binary deduplication & stale symlink drift diagnostics for unified Grok Build / Cursor.
//!
//! When `grok`, `cursor-agent`, and `agent` on PATH resolve to the same unified binary
//! (e.g. `agent-host-2.0.9`), canonicalization (`fs::canonicalize` / `realpath`) + SHA-256 +
//! `--version` fingerprinting deduplicates them into a single runtime. When an older binary
//! (such as stale `~/.grok/bin/grok` at `2.0.1`) shadows a newer unified runtime,
//! this module emits an explicit diagnostic warning.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Candidate CLI entry discovered on PATH or well-known Grok/Cursor binary locations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrokBinaryCandidate {
    /// Invocation alias (e.g. `"grok"`, `"cursor-agent"`, `"agent"`).
    pub alias: String,
    /// Discovered path prior to symlink canonicalization.
    pub path: PathBuf,
    /// Priority order in PATH / probe search (0 = highest precedence, shadows later entries).
    pub search_rank: usize,
    /// Optional `--version` output captured for this candidate.
    pub version_output: Option<String>,
}

/// Canonicalized, content-addressed fingerprint of one candidate binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrokBinaryFingerprint {
    pub alias: String,
    pub path: PathBuf,
    pub canonical_path: PathBuf,
    pub sha256: String,
    pub version: Option<String>,
    pub semver: Option<(u64, u64, u64)>,
    pub is_unified: bool,
    pub search_rank: usize,
}

/// One deduplicated physical runtime representing 1..N aliases/symlinks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupedGrokRuntime {
    pub canonical_path: PathBuf,
    pub sha256: String,
    pub version: Option<String>,
    pub semver: Option<(u64, u64, u64)>,
    pub is_unified: bool,
    pub aliases: Vec<String>,
    pub paths: Vec<PathBuf>,
    pub earliest_search_rank: usize,
}

/// Diagnostic warning emitted when a stale binary shadows or drifts behind a newer runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrokDriftWarning {
    pub shadowed_by_path: PathBuf,
    pub shadowed_by_version: Option<String>,
    pub newer_path: PathBuf,
    pub newer_version: Option<String>,
    pub message: String,
}

/// Full deduplication and drift diagnostic summary.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GrokBinaryDedupReport {
    pub runtimes: Vec<DedupedGrokRuntime>,
    pub preferred: Option<DedupedGrokRuntime>,
    pub drift_warnings: Vec<GrokDriftWarning>,
}

impl GrokBinaryDedupReport {
    /// Human-readable diagnostic note when drift warnings exist.
    pub fn drift_summary(&self) -> Option<String> {
        if self.drift_warnings.is_empty() {
            return None;
        }
        Some(
            self.drift_warnings
                .iter()
                .map(|w| w.message.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        )
    }
}

/// Stream SHA-256 hex digest of the file at `path`.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Extract the first `MAJOR.MINOR.PATCH` semver tuple from a CLI `--version` string.
pub fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64)> {
    let version = crate::probe::support::parse_generic_cli_version(raw)?;
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    Some((major, minor, patch))
}

fn clean_version_line(raw: Option<&str>) -> Option<String> {
    raw.and_then(|s| s.lines().find(|line| !line.trim().is_empty()))
        .map(|line| line.trim().to_owned())
}

fn detect_unified(version: Option<&str>, aliases: &[String]) -> bool {
    if let Some(v) = version {
        let lower = v.to_ascii_lowercase();
        if lower.contains("[unified]") || lower.contains("unified") {
            return true;
        }
    }
    let has_grok = aliases.iter().any(|a| a == "grok");
    let has_cursor = aliases.iter().any(|a| a == "cursor-agent" || a == "agent");
    has_grok && has_cursor
}

/// Fingerprint and deduplicate discovered `grok` / `cursor-agent` / `agent` candidates by
/// `fs::canonicalize` (`realpath`) + SHA-256 + `--version`, and emit drift warnings when an older
/// binary (e.g. `~/.grok/bin/grok` `2.0.1`) shadows a newer unified binary (`2.0.6`).
pub fn deduplicate_grok_candidates(candidates: Vec<GrokBinaryCandidate>) -> GrokBinaryDedupReport {
    let mut sha256_by_canonical: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut fingerprints = Vec::new();
    for candidate in candidates {
        let Ok(canonical_path) = std::fs::canonicalize(&candidate.path) else {
            continue;
        };
        if !canonical_path.is_file() {
            continue;
        }
        let sha256 = if let Some(cached) = sha256_by_canonical.get(&canonical_path) {
            cached.clone()
        } else {
            let Ok(computed) = sha256_file(&canonical_path) else {
                continue;
            };
            sha256_by_canonical.insert(canonical_path.clone(), computed.clone());
            computed
        };
        let version = clean_version_line(candidate.version_output.as_deref());
        let semver = version.as_deref().and_then(parse_semver_tuple);
        let is_unified = detect_unified(version.as_deref(), std::slice::from_ref(&candidate.alias));
        fingerprints.push(GrokBinaryFingerprint {
            alias: candidate.alias,
            path: candidate.path,
            canonical_path,
            sha256,
            version,
            semver,
            is_unified,
            search_rank: candidate.search_rank,
        });
    }

    // Group identical binaries by SHA-256 (covers symlinks to same realpath AND byte-identical copies).
    let mut grouped: BTreeMap<String, Vec<GrokBinaryFingerprint>> = BTreeMap::new();
    for fp in fingerprints {
        grouped.entry(fp.sha256.clone()).or_default().push(fp);
    }

    let mut runtimes: Vec<DedupedGrokRuntime> = grouped
        .into_iter()
        .map(|(sha256, mut items)| {
            items.sort_by_key(|item| item.search_rank);
            let earliest_search_rank = items[0].search_rank;
            let canonical_path = items[0].canonical_path.clone();
            let mut alias_set = BTreeSet::new();
            let mut aliases = Vec::new();
            let mut paths = Vec::new();
            let mut version = None;
            let mut semver = None;
            for item in &items {
                if alias_set.insert(item.alias.clone()) {
                    aliases.push(item.alias.clone());
                }
                if !paths.contains(&item.path) {
                    paths.push(item.path.clone());
                }
                if version.is_none() && item.version.is_some() {
                    version = item.version.clone();
                }
                if semver.is_none() && item.semver.is_some() {
                    semver = item.semver;
                }
            }
            let is_unified = detect_unified(version.as_deref(), &aliases);
            DedupedGrokRuntime {
                canonical_path,
                sha256,
                version,
                semver,
                is_unified,
                aliases,
                paths,
                earliest_search_rank,
            }
        })
        .collect();

    // Order by highest semver (unified preferred on tie), then earliest PATH rank.
    runtimes.sort_by(|a, b| {
        b.semver
            .cmp(&a.semver)
            .then_with(|| b.is_unified.cmp(&a.is_unified))
            .then_with(|| a.earliest_search_rank.cmp(&b.earliest_search_rank))
    });

    let preferred = runtimes.first().cloned();
    let mut drift_warnings = Vec::new();

    if let Some(best) = &preferred
        && let Some(best_ver) = best.semver
    {
        for other in runtimes.iter().skip(1) {
            let Some(other_ver) = other.semver else {
                continue;
            };
            if other_ver < best_ver {
                let stale_path = other
                    .paths
                    .first()
                    .cloned()
                    .unwrap_or_else(|| other.canonical_path.clone());
                let newer_path = best
                    .paths
                    .first()
                    .cloned()
                    .unwrap_or_else(|| best.canonical_path.clone());
                let shadows = other.earliest_search_rank < best.earliest_search_rank;
                let stale_label = other
                    .version
                    .clone()
                    .unwrap_or_else(|| format!("{}.{}.{}", other_ver.0, other_ver.1, other_ver.2));
                let newer_label = best
                    .version
                    .clone()
                    .unwrap_or_else(|| format!("{}.{}.{}", best_ver.0, best_ver.1, best_ver.2));
                let verb = if shadows {
                    "shadows newer"
                } else {
                    "drifts behind newer"
                };
                let message = format!(
                    "Stale Grok CLI at {} ({}) {} {} ({}). Remove the stale symlink or place the newer binary earlier on PATH.",
                    stale_path.display(),
                    stale_label,
                    verb,
                    newer_path.display(),
                    newer_label
                );
                drift_warnings.push(GrokDriftWarning {
                    shadowed_by_path: stale_path,
                    shadowed_by_version: other.version.clone(),
                    newer_path,
                    newer_version: best.version.clone(),
                    message,
                });
            }
        }
    }

    GrokBinaryDedupReport {
        runtimes,
        preferred,
        drift_warnings,
    }
}

/// Collect candidate `grok`, `cursor-agent`, and `agent` paths from `PATH` plus standard user
/// locations (`~/.grok/bin/grok`, `~/.local/bin/{grok,cursor-agent,agent}`), preserving exact
/// PATH precedence order.
pub fn discover_grok_candidates(
    path_env: Option<&str>,
    user_home: Option<&Path>,
) -> Vec<GrokBinaryCandidate> {
    const NAMES: [&str; 3] = ["grok", "cursor-agent", "agent"];
    let mut dirs: Vec<PathBuf> = path_env
        .map(goat2_engine_api::path_env::executable_folders)
        .into_iter()
        .flatten()
        .collect();
    if let Some(home) = user_home.filter(|home| home.is_absolute()) {
        for extra in [
            home.join(".grok").join("bin"),
            home.join(".local").join("bin"),
        ] {
            if !dirs.contains(&extra) {
                dirs.push(extra);
            }
        }
    }
    let mut seen_paths = BTreeSet::new();
    let mut candidates = Vec::new();
    let mut rank = 0usize;
    for dir in dirs {
        for name in NAMES {
            // Windows installs native Grok aliases. Never open an extensionless
            // POSIX launcher as a version probe.
            let candidate = if cfg!(windows) {
                dir.join(format!("{name}.exe"))
            } else {
                dir.join(name)
            };
            if seen_paths.insert(candidate.clone()) && candidate.is_file() {
                candidates.push(GrokBinaryCandidate {
                    alias: name.to_owned(),
                    path: candidate,
                    search_rank: rank,
                    version_output: None,
                });
                rank += 1;
            }
        }
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn canonicalize_and_sha256_deduplicate_unified_symlinks_to_one_runtime() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().join(".grok").join("downloads");
        let local_bin = dir.path().join(".local").join("bin");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::create_dir_all(&local_bin).unwrap();

        let unified_bin = downloads.join("agent-host-2.0.6-macos-aarch64");
        std::fs::write(&unified_bin, b"#!/bin/sh\necho 'grok 2.0.6 [unified]'\n").unwrap();

        let grok_link = local_bin.join("grok");
        let cursor_link = local_bin.join("cursor-agent");
        let agent_link = local_bin.join("agent");
        symlink(&unified_bin, &grok_link).unwrap();
        symlink(&unified_bin, &cursor_link).unwrap();
        symlink(&unified_bin, &agent_link).unwrap();

        let report = deduplicate_grok_candidates(vec![
            GrokBinaryCandidate {
                alias: "grok".into(),
                path: grok_link,
                search_rank: 0,
                version_output: Some("grok 2.0.6 [unified]".into()),
            },
            GrokBinaryCandidate {
                alias: "cursor-agent".into(),
                path: cursor_link,
                search_rank: 1,
                version_output: Some("grok 2.0.6 [unified]".into()),
            },
            GrokBinaryCandidate {
                alias: "agent".into(),
                path: agent_link,
                search_rank: 2,
                version_output: Some("grok 2.0.6 [unified]".into()),
            },
        ]);

        assert_eq!(
            report.runtimes.len(),
            1,
            "3 symlinks must dedup to 1 runtime"
        );
        let rt = &report.runtimes[0];
        assert_eq!(
            rt.canonical_path,
            std::fs::canonicalize(&unified_bin).unwrap()
        );
        assert_eq!(rt.sha256.len(), 64);
        assert_eq!(rt.aliases, vec!["grok", "cursor-agent", "agent"]);
        assert_eq!(rt.semver, Some((2, 0, 6)));
        assert!(rt.is_unified);
        assert!(report.drift_warnings.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn stale_grok_2_0_1_shadowing_newer_2_0_6_emits_drift_warning() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let grok_bin_dir = dir.path().join(".grok").join("bin");
        let local_bin_dir = dir.path().join(".local").join("bin");
        let downloads = dir.path().join(".grok").join("downloads");
        std::fs::create_dir_all(&grok_bin_dir).unwrap();
        std::fs::create_dir_all(&local_bin_dir).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();

        let stale_target = downloads.join("agent-host-2.0.1");
        let newer_target = downloads.join("agent-host-2.0.6");
        std::fs::write(&stale_target, b"binary-payload-2.0.1").unwrap();
        std::fs::write(&newer_target, b"binary-payload-2.0.6").unwrap();

        let stale_grok = grok_bin_dir.join("grok");
        let newer_grok = local_bin_dir.join("grok");
        let newer_cursor = local_bin_dir.join("cursor-agent");
        symlink(&stale_target, &stale_grok).unwrap();
        symlink(&newer_target, &newer_grok).unwrap();
        symlink(&newer_target, &newer_cursor).unwrap();

        // Stale ~/.grok/bin/grok appears FIRST on PATH (rank 0), shadowing 2.0.6 (rank 1).
        let report = deduplicate_grok_candidates(vec![
            GrokBinaryCandidate {
                alias: "grok".into(),
                path: stale_grok.clone(),
                search_rank: 0,
                version_output: Some("grok 2.0.1".into()),
            },
            GrokBinaryCandidate {
                alias: "grok".into(),
                path: newer_grok.clone(),
                search_rank: 1,
                version_output: Some("grok 2.0.6 [unified]".into()),
            },
            GrokBinaryCandidate {
                alias: "cursor-agent".into(),
                path: newer_cursor,
                search_rank: 2,
                version_output: Some("grok 2.0.6 [unified]".into()),
            },
        ]);

        assert_eq!(report.runtimes.len(), 2);
        let preferred = report.preferred.as_ref().expect("preferred 2.0.6");
        assert_eq!(preferred.semver, Some((2, 0, 6)));
        assert_eq!(preferred.aliases, vec!["grok", "cursor-agent"]);

        assert_eq!(report.drift_warnings.len(), 1);
        let warning = &report.drift_warnings[0];
        assert_eq!(warning.shadowed_by_path, stale_grok);
        assert_eq!(warning.newer_path, newer_grok);
        assert!(
            warning.message.contains("shadows newer"),
            "{}",
            warning.message
        );
        assert!(warning.message.contains("2.0.1"), "{}", warning.message);
        assert!(warning.message.contains("2.0.6"), "{}", warning.message);
    }

    #[test]
    fn parse_semver_handles_grok_unified_and_legacy_formats() {
        assert_eq!(parse_semver_tuple("grok 2.0.6 [unified]"), Some((2, 0, 6)));
        assert_eq!(parse_semver_tuple("grok 1.0.92 [stable]"), Some((1, 0, 92)));
        assert_eq!(parse_semver_tuple("v2.0.1"), Some((2, 0, 1)));
        assert_eq!(
            parse_semver_tuple("grok 2.0.6-rc.1+build.4"),
            Some((2, 0, 6))
        );
        assert_eq!(parse_semver_tuple("1.2.3.4"), None);
        assert_eq!(parse_semver_tuple("node_1.2.3"), None);
        assert_eq!(parse_semver_tuple("no version here"), None);
    }
}
