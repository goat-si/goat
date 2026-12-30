//! Package install receipts: where a package install put its command, and whether that still holds.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::super::contracts::AcpRegistryDistribution;
use super::super::index::Agent;
use super::super::package::{decode_npm_manifest, parse_npx_package_spec};
use super::{Installer, RegistryError, exists, hex_digest};

/// The package kind of a receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageKind {
    Npx,
    Uvx,
}

impl PackageKind {
    pub fn from_distribution(kind: AcpRegistryDistribution) -> Option<Self> {
        match kind {
            AcpRegistryDistribution::Npx => Some(Self::Npx),
            AcpRegistryDistribution::Uvx => Some(Self::Uvx),
            AcpRegistryDistribution::Binary => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Npx => "npx",
            Self::Uvx => "uvx",
        }
    }
    /// The folder of an agent version that holds this kind's managed installs.
    pub(super) fn directory(self) -> &'static str {
        match self {
            Self::Npx => "npm",
            Self::Uvx => "python",
        }
    }
    pub(super) fn distribution(self) -> AcpRegistryDistribution {
        match self {
            Self::Npx => AcpRegistryDistribution::Npx,
            Self::Uvx => AcpRegistryDistribution::Uvx,
        }
    }
}

/// v1 `AcpRegistrySupport.ts:169-180`: where a package install put its command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageInstallReceipt {
    pub agent_id: String,
    pub agent_version: String,
    pub distribution: PackageKind,
    pub package_spec: String,
    pub manager_path: String,
    pub bin_directory: String,
    pub executable_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_version: Option<String>,
}

impl PackageInstallReceipt {
    /// Whether the recorded command is still in `directory`, the managed bin folder it belongs in.
    pub(super) fn command_is_in(&self, directory: &Path) -> bool {
        Path::new(&self.bin_directory) == directory
            && Path::new(&self.executable_path).parent() == Some(directory)
            && exists(Path::new(&self.executable_path))
    }
}

/// v1 `AcpRegistrySupport.ts:90-99` `BoundedAgentId` / `BoundedVersion`.
pub(crate) fn bounded_agent_id(id: &str) -> bool {
    id.encode_utf16().count() <= 128
        && regex::Regex::new(r"^[a-z0-9][a-z0-9._-]*$")
            .expect("static regex")
            .is_match(id)
}

fn bounded_version(version: &mut String) -> bool {
    super::super::schema::trim_in_place(version);
    version.encode_utf16().count() <= 128
        && regex::Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._+\-]*$")
            .expect("static regex")
            .is_match(version)
}

pub(super) fn decode_receipt(text: &str) -> Option<PackageInstallReceipt> {
    let mut receipt: PackageInstallReceipt = serde_json::from_str(text).ok()?;
    (bounded_agent_id(&receipt.agent_id) && bounded_version(&mut receipt.agent_version))
        .then_some(receipt)
}

impl Installer {
    pub(super) fn package_receipts_directory(&self) -> PathBuf {
        self.registry_directory().join("package-installs")
    }

    /// v1 `AcpRegistrySupport.ts:802-807`.
    fn package_receipt_path(&self, agent_id: &str, kind: PackageKind, manager: &str) -> PathBuf {
        let digest = hex_digest(&format!("{}\0{manager}", kind.as_str()), 16);
        self.package_receipts_directory()
            .join(format!("{agent_id}-{digest}.json"))
    }

    /// v1 `AcpRegistrySupport.ts:809-856`: a receipt that still matches this agent, spec, manager
    /// and the files on disk.
    pub async fn read_package_receipt(
        &self,
        agent: &Agent,
        kind: PackageKind,
        package_spec: &str,
        manager: &str,
    ) -> Option<PackageInstallReceipt> {
        let path = self.package_receipt_path(&agent.id, kind, manager);
        let receipt = decode_receipt(&tokio::fs::read_to_string(path).await.ok()?)?;
        if receipt.agent_id != agent.id
            || receipt.agent_version != agent.version
            || receipt.distribution != kind
            || receipt.package_spec != package_spec
            || receipt.manager_path != manager
            || !receipt.command_is_in(&self.package_bin_directory(agent, kind))
        {
            return None;
        }
        if kind == PackageKind::Npx {
            let identity = parse_npx_package_spec(package_spec);
            let root = receipt.package_root.as_deref()?;
            let version = receipt.package_version.as_deref()?;
            let text = tokio::fs::read_to_string(Path::new(root).join("package.json"))
                .await
                .ok()?;
            let manifest = decode_npm_manifest(&text)?;
            if manifest.name != identity.name
                || manifest.version != identity.version
                || version != identity.version
            {
                return None;
            }
        }
        Some(receipt)
    }

    /// v1 `AcpRegistrySupport.ts:858-881`.
    pub(super) async fn write_package_receipt(
        &self,
        receipt: &PackageInstallReceipt,
    ) -> Result<(), RegistryError> {
        let path = self.package_receipt_path(
            &receipt.agent_id,
            receipt.distribution,
            &receipt.manager_path,
        );
        let write = || -> io::Result<()> {
            // Unique per write: two installs in one host process must never share a temp file.
            let temporary = PathBuf::from(format!(
                "{}.{}.tmp",
                path.display(),
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(self.package_receipts_directory())?;
            let text = serde_json::to_string(receipt).map_err(io::Error::other)?;
            std::fs::write(&temporary, format!("{text}\n"))?;
            // rename replaces the receipt atomically (on Windows too, MoveFileEx REPLACE_EXISTING).
            std::fs::rename(&temporary, &path).inspect_err(|_| {
                let _ = std::fs::remove_file(&temporary);
            })
        };
        write().map_err(|_| {
            RegistryError::install_failed(
                "Could not record the globally installed ACP Registry command.",
            )
        })
    }
}
