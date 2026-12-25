//! Installed packages: `<dataDir>/connector-packages/<id>.json`.
//!
//! The registry record is what makes a connector exist. A package without a record is a leftover of an interrupted
//! install and is removed at the next start.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use goat2_contracts::is_valid_connector_id;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::manifest::{ConnectorDefinition, ToolEffect};
use super::validate::Author;
use crate::registry::{ToolSurfaceDescriptor, compute_surface_hash};

/// Where an installed definition came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PackageSource {
    /// GOAT's own, with a fixed address.
    BuiltIn { preset: String },
    /// GOAT's own, with the person's address.
    Template { preset: String },
    /// Imported from a `.zip` with this SHA-256.
    Archive { sha256: String },
}

impl PackageSource {
    pub fn author(&self) -> Author<'_> {
        match self {
            Self::BuiltIn { preset } => Author::BuiltIn { preset },
            Self::Template { .. } | Self::Archive { .. } => Author::Person,
        }
    }

    pub fn preset(&self) -> Option<&str> {
        match self {
            Self::BuiltIn { preset } | Self::Template { preset } => Some(preset),
            Self::Archive { .. } => None,
        }
    }
}

/// The beginning of the stored name of every secret of any installation of connector `id`, so they can be deleted also
/// when the package that names them is gone. An ID has no underscore, so no other ID gives the same beginning.
pub fn vault_prefix(id: &str) -> String {
    format!("connector-install-{id}_")
}

/// An installed definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Connector {
    /// New for every install, so nothing saved for an earlier one under the same ID is ever read.
    pub installation_id: String,
    pub source: PackageSource,
    pub definition: ConnectorDefinition,
}

impl Connector {
    pub fn new(source: PackageSource, definition: ConnectorDefinition) -> Self {
        Self {
            installation_id: uuid::Uuid::new_v4().simple().to_string(),
            source,
            definition,
        }
    }

    /// The name a secret of this installation is stored under.
    pub fn vault_key(&self, slot: &str) -> String {
        let prefix = vault_prefix(&self.definition.id);
        format!("{prefix}{}-{slot}", self.installation_id)
    }

    pub fn host(&self) -> String {
        url::Url::parse(&self.definition.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// One descriptor per tool. Its digest covers the tool and everything all tools share (address, sign-in, headers),
    /// so any edit changes the surface hash a person agreed to.
    pub fn surface(&self) -> Vec<ToolSurfaceDescriptor> {
        let mut shared = self.definition.clone();
        shared.tools.clear();
        self.definition
            .tools
            .iter()
            .map(|tool| ToolSurfaceDescriptor {
                name: tool.name.clone(),
                read_only_hint: Some(tool.effect == ToolEffect::Read),
                destructive_hint: Some(tool.effect == ToolEffect::Destructive),
                schema_digest: format!("sha256:{}", digest(&(&shared, tool))),
            })
            .collect()
    }

    pub fn surface_hash(&self) -> String {
        compute_surface_hash(&self.surface(), &[self.host()])
    }
}

fn digest(value: &impl Serialize) -> String {
    sha256_hex(&serde_json::to_vec(value).unwrap_or_default())
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The package folder.
pub struct PackageStore {
    dir: PathBuf,
}

impl PackageStore {
    /// Opens the folder and removes what interrupted installs left: temporary files, and packages whose ID is not in
    /// `known` (installed or corrupt records).
    pub fn open(data_dir: &Path, known: &BTreeSet<String>) -> std::io::Result<Self> {
        let dir = data_dir.join("connector-packages");
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let id = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".json"));
            let leftover = match id {
                Some(id) if is_valid_connector_id(id) => !known.contains(id),
                _ => path.extension().is_some_and(|e| e == "tmp"),
            };
            if leftover && let Err(error) = fs::remove_file(&path) {
                tracing::warn!(%error, "a leftover connector package could not be removed");
            }
        }
        Ok(Self { dir })
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// Writes a package completely before it gets its name.
    pub fn write(&self, connector: &Connector) -> std::io::Result<()> {
        let id = &connector.definition.id;
        if !is_valid_connector_id(id) {
            return Err(std::io::Error::other("invalid connector id"));
        }
        let staged = self
            .dir
            .join(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
        let written = (|| {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&staged)?;
            file.write_all(&serde_json::to_vec_pretty(connector)?)?;
            file.sync_all()?;
            fs::rename(&staged, self.path(id))
        })();
        if written.is_err() {
            let _ = fs::remove_file(&staged);
        }
        written
    }

    /// `Ok(None)` when there is no package for `id`.
    pub fn read(&self, id: &str) -> std::io::Result<Option<Connector>> {
        if !is_valid_connector_id(id) {
            return Ok(None);
        }
        match fs::read(self.path(id)) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn remove(&self, id: &str) -> std::io::Result<()> {
        if !is_valid_connector_id(id) {
            return Ok(());
        }
        match fs::remove_file(self.path(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}
