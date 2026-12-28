//! Host-owned workspace settings. Only the host data directory supplies
//! policy. A checkout can neither opt into a grant nor clear an ancestor's distrust.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::{fs, io};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    root: PathBuf,
    #[serde(skip)]
    initial: Option<PathBuf>,
    #[serde(default)]
    untrusted_project: bool,
    #[serde(default)]
    acknowledge_sensitive_root: bool,
}

#[derive(Default)]
pub struct WorkspacePolicy {
    pub untrusted_project: bool,
    pub config_dir: Option<PathBuf>,
}

struct Rules {
    config_dir: PathBuf,
    entries: Vec<Entry>,
}

// Some instruction readers receive a workspace path alone. The live project
// stores contribute restrictions by union, never grants to another store.
static ACTIVE: Mutex<Vec<Weak<Rules>>> = Mutex::new(Vec::new());

pub struct WorkspacePolicies(Arc<Rules>);

impl WorkspacePolicies {
    pub fn load(config_dir: &Path) -> io::Result<Self> {
        let config_dir = fs::canonicalize(config_dir)?;
        let file = config_dir.join("workspace-policy.json");
        let mut entries: Vec<Entry> = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        for entry in &mut entries {
            if !entry.root.is_absolute() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "workspace policy requires absolute roots",
                ));
            }
            // Removable volumes and deleted checkouts cannot grant exceptions.
            // Keep the restriction by name and resolve again when they return.
            let Ok(real) = fs::canonicalize(&entry.root) else {
                entry.acknowledge_sensitive_root = false;
                continue;
            };
            if entry.acknowledge_sensitive_root
                && goat2_engine_api::verbatim::plain_path(&real).as_ref() != entry.root
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "acknowledgements require canonical roots",
                ));
            }
            entry.initial = Some(real);
        }
        let rules = Arc::new(Rules {
            config_dir,
            entries,
        });
        if rules.entries.iter().any(|e| e.untrusted_project) {
            let mut active = ACTIVE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            active.retain(|r| r.strong_count() != 0);
            active.push(Arc::downgrade(&rules));
        }
        Ok(Self(rules))
    }

    /// The caller supplies a verified canonical root. No descendant inherits an acknowledgement.
    pub fn acknowledged(&self, root: &Path) -> bool {
        self.0.entries.iter().any(|entry| {
            entry.acknowledge_sensitive_root
                && goat2_engine_api::verbatim::plain_path(&entry.root)
                    == goat2_engine_api::verbatim::plain_path(root)
        })
    }
}

pub fn for_path(path: &Path) -> WorkspacePolicy {
    let rules: Vec<_> = ACTIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter_map(Weak::upgrade)
        .collect();
    if rules.is_empty() {
        return WorkspacePolicy::default();
    }
    let real = path.ancestors().find_map(|p| fs::canonicalize(p).ok());
    for rule in rules {
        if rule.entries.iter().any(|e| {
            e.untrusted_project
                && (path.starts_with(&e.root)
                    || real.as_ref().is_some_and(|p| {
                        e.initial
                            .as_ref()
                            .is_some_and(|original| p.starts_with(original))
                            || p.starts_with(&e.root)
                            || fs::canonicalize(&e.root).is_ok_and(|now| p.starts_with(now))
                    }))
        }) {
            return WorkspacePolicy {
                untrusted_project: true,
                config_dir: Some(rule.config_dir.clone()),
            };
        }
    }
    WorkspacePolicy::default()
}

#[cfg(all(test, unix))]
#[test]
fn distrust_follows_the_configured_name_and_original_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("current");
    let old = dir.path().join("old");
    let new = dir.path().join("new");
    fs::create_dir_all(old.join("child")).unwrap();
    fs::create_dir_all(new.join("child")).unwrap();
    std::os::unix::fs::symlink(&old, &root).unwrap();
    fs::write(
        dir.path().join("workspace-policy.json"),
        serde_json::json!([{"root":root,"untrusted_project":true}]).to_string(),
    )
    .unwrap();
    let _policy = WorkspacePolicies::load(dir.path()).unwrap();
    fs::remove_file(&root).unwrap();
    std::os::unix::fs::symlink(&new, &root).unwrap();
    for path in [old, new, root] {
        assert!(for_path(&path.join("child")).untrusted_project, "{path:?}");
    }
}
