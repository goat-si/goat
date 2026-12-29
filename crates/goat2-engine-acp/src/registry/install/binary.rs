//! Binary agents: download, verify, extract beside the install root, then publish by rename.

use std::io;
use std::path::{Path, PathBuf};

use super::super::archive::{self, ArchiveKind};
use super::super::contracts::AcpRegistryOperationErrorReason as Reason;
use super::super::index::{Agent, BinaryTarget};
use super::super::platform_candidates;

use super::{Fault, Installer, OrRegistry, RegistryError, exists, join_segments};

/// Removes a scoped temp directory (v1 `makeTempDirectoryScoped`).
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An extraction error as tar's own stderr would name it in v1 (AcpRegistrySupport.ts:1411-1416):
/// entries relative to the destination. The tar crate wraps errors as ``failed to unpack `<absolute
/// path>` ``; the destination lives under the tools directory, in the home directory, so it is cut
/// and any other home path becomes ~ (round 7 part 6a.1).
fn extraction_error_text(error: &io::Error, extraction: &Path) -> String {
    let mut text = error.to_string();
    let mut destinations = vec![extraction.display().to_string()];
    if let Ok(real) = std::fs::canonicalize(extraction) {
        destinations.push(real.display().to_string());
    }
    for destination in destinations {
        text = text
            .replace(&format!("{destination}{}", std::path::MAIN_SEPARATOR), "")
            .replace(&destination, ".");
    }
    crate::stderr::sanitize_stderr_excerpt(&text, &crate::stderr::home_directories())
}

/// Paths of one binary install (v1 `binaryPaths`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryPaths {
    pub command_segments: Vec<String>,
    pub install_root: PathBuf,
    pub platform_target: &'static str,
    pub executable_path: PathBuf,
}

impl Installer {
    /// v1 `AcpRegistrySupport.ts:1180-1207`: the command's real path is inside the install root
    /// and is a regular executable file; only then is it made executable.
    pub(crate) fn assert_executable_in_root(
        &self,
        root: &Path,
        executable: &Path,
        #[cfg_attr(not(unix), allow(unused_variables))] make_executable: bool,
    ) -> Result<PathBuf, Fault> {
        let root_real = std::fs::canonicalize(root)?;
        let executable_real = std::fs::canonicalize(executable)?;
        if !executable_real.starts_with(&root_real) {
            return Err(RegistryError::archive_invalid(
                "ACP Registry archive command resolves outside its installation directory.",
            )
            .into());
        }
        // chmod follows symlinks, so only change the mode once the real path is known to be inside.
        #[cfg(unix)]
        if make_executable && self.platform != "win32" {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&executable_real, std::fs::Permissions::from_mode(0o755))?;
        }
        let info = std::fs::metadata(&executable_real)?;
        #[cfg(unix)]
        let executable_mode = {
            use std::os::unix::fs::PermissionsExt;
            self.platform == "win32" || info.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let executable_mode = true;
        if !info.is_file() || !executable_mode {
            return Err(RegistryError::archive_invalid(
                "ACP Registry archive command is not a regular executable file.",
            )
            .into());
        }
        Ok(executable_real)
    }

    /// v1 `AcpRegistrySupport.ts:1209-1223`. The platform directory is the candidate whose entry
    /// equals `target` (v1 compares the object it resolved).
    pub fn binary_paths(&self, agent: &Agent, target: &BinaryTarget) -> Option<BinaryPaths> {
        let segments = archive::normalize_registry_command_path(&target.cmd)?;
        let own = self.platform_target();
        let matched = platform_candidates(own)
            .into_iter()
            .find(|c| agent.distribution.binary.as_ref().and_then(|b| b.get(*c)) == Some(target))
            .or(own)?;
        let install_root = self.agent_install_root(agent).join(matched);
        let executable_path = join_segments(install_root.clone(), &segments);
        Some(BinaryPaths {
            command_segments: segments,
            install_root,
            platform_target: matched,
            executable_path,
        })
    }

    /// v1 `AcpRegistrySupport.ts:1225-1244`: any version installed for this platform.
    pub fn has_installed_binary_version(&self, agent_id: &str) -> bool {
        let agent_root = self.tools_dir.join(agent_id);
        let Ok(versions) = std::fs::read_dir(&agent_root) else {
            return false;
        };
        versions.flatten().any(|version| {
            platform_candidates(self.platform_target())
                .into_iter()
                .any(|t| exists(&version.path().join(t)))
        })
    }

    /// v1 `AcpRegistrySupport.ts:1246-1444`: download, verify, extract into a temp directory next
    /// to the install root, then move it into place under the install lock.
    pub async fn install_binary(
        &self,
        agent: &Agent,
        target: &BinaryTarget,
    ) -> Result<PathBuf, RegistryError> {
        if self.platform_target().is_none() {
            return Err(RegistryError::new(
                Reason::UnsupportedPlatform,
                format!(
                    "ACP Registry does not support platform {}-{}.",
                    self.platform, self.architecture
                ),
            ));
        }
        let Some(paths) = self.binary_paths(agent, target) else {
            return Err(RegistryError::archive_invalid(format!(
                "ACP Registry agent {} declares an unsafe command path '{}'.",
                agent.id, target.cmd
            )));
        };
        if exists(&paths.executable_path) {
            return self
                .assert_executable_in_root(&paths.install_root, &paths.executable_path, false)
                .or_registry(
                    Reason::InstallFailed,
                    format!("Could not validate cached ACP Registry agent {}.", agent.id),
                );
        }
        let parent = paths
            .install_root
            .parent()
            .unwrap_or(&self.tools_dir)
            .to_path_buf();
        tokio::fs::create_dir_all(&parent).await.map_err(|_| {
            RegistryError::install_failed(format!(
                "Could not create ACP Registry cache for {}.",
                agent.id
            ))
        })?;
        let _lock = self
            .lock_install(agent, &format!("binary\0{}", paths.install_root.display()))
            .await?;
        self.install_locked(agent, target, &paths, &parent)
            .await
            .or_registry(
                Reason::InstallFailed,
                format!("Could not install ACP Registry agent {}.", agent.id),
            )
    }

    async fn install_locked(
        &self,
        agent: &Agent,
        target: &BinaryTarget,
        paths: &BinaryPaths,
        parent: &Path,
    ) -> Result<PathBuf, Fault> {
        if exists(&paths.executable_path) {
            return self.assert_executable_in_root(
                &paths.install_root,
                &paths.executable_path,
                false,
            );
        }
        let temporary = TempDir(super::super::runtime_temp::make_temp_directory(
            parent,
            &format!(".{}-install-", agent.id),
        )?);
        let extraction_root = temporary.0.join("extracted");
        std::fs::create_dir_all(&extraction_root)?;
        let kind = archive::archive_kind(&target.archive);
        let archive_path = temporary.0.join(archive::archive_file_name(kind));
        self.download(agent, target, &archive_path).await?;

        if kind == ArchiveKind::Raw {
            let staged = join_segments(extraction_root.clone(), &paths.command_segments);
            if let Some(dir) = staged.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::rename(&archive_path, &staged)?;
        } else {
            let (archive_path, extraction) = (archive_path.clone(), extraction_root.clone());
            let id = agent.id.clone();
            let tool = if kind == ArchiveKind::Zip && self.platform != "win32" {
                "unzip"
            } else {
                "tar"
            };
            tokio::task::spawn_blocking(move || -> Result<(), Fault> {
                // Final review 6 finding C1: past the expansion limit is an invalid archive.
                let too_large = || {
                    Fault::from(RegistryError::archive_invalid(format!(
                        "ACP Registry agent {id} archive expands past {} GiB or {} entries.",
                        archive::MAX_EXTRACTED_BYTES / (1024 * 1024 * 1024),
                        archive::MAX_ARCHIVE_ENTRIES
                    )))
                };
                let unsafe_path = || {
                    RegistryError::archive_invalid(format!(
                        "ACP Registry agent {id} archive contains an unsafe path."
                    ))
                };
                let listed = match archive::list_entries(kind, &archive_path) {
                    Err(e) if e.kind() == io::ErrorKind::FileTooLarge => return Err(too_large()),
                    listed => listed?,
                };
                let Some(listing) = listed else {
                    return Err(RegistryError::archive_invalid(format!(
                        "ACP Registry install command '{tool}' produced more output than expected."
                    ))
                    .into());
                };
                if !archive::validate_archive_entries(&listing) {
                    return Err(unsafe_path().into());
                }
                archive::extract(kind, &archive_path, &extraction).map_err(|e| {
                    if e.kind() == io::ErrorKind::FileTooLarge {
                        return too_large();
                    }
                    if e.kind() == io::ErrorKind::InvalidData {
                        unsafe_path()
                    } else {
                        RegistryError::install_failed(format!(
                            "ACP Registry install command '{tool}' exited with code 1: {}",
                            extraction_error_text(&e, &extraction)
                        ))
                    }
                    .into()
                })
            })
            .await
            .map_err(|_| Fault::Other)??;
        }

        let staged = join_segments(extraction_root.clone(), &paths.command_segments);
        if std::fs::symlink_metadata(&staged).is_err() {
            return Err(RegistryError::archive_invalid(format!(
                "ACP Registry archive for {} did not contain '{}'.",
                agent.id, target.cmd
            ))
            .into());
        }
        self.assert_executable_in_root(&extraction_root, &staged, true)?;
        // Published by renaming the whole extraction directory once every file in it is closed
        // (download and extract drop their fds first). The chmod above goes by path and opens no
        // fd. A child forked while a file was still open can still hold a copy until its exec;
        // the agent's spawn retries that case (process::retry_text_busy).
        let _ = std::fs::remove_dir_all(&paths.install_root);
        std::fs::rename(&extraction_root, &paths.install_root)?;
        self.assert_executable_in_root(&paths.install_root, &paths.executable_path, false)
    }

    /// Stream archive to a partial file with HTTP `Range` resume and backoff, verify SHA-256,
    /// and atomically activate at `archive_path`.
    async fn download(
        &self,
        agent: &Agent,
        target: &BinaryTarget,
        archive_path: &Path,
    ) -> Result<(), Fault> {
        super::super::download_resume::download_archive(
            self.download.as_ref(),
            agent,
            target,
            archive_path,
        )
        .await
    }
}
