//! The file with what GOAT wrote down about the providers' programs and the accounts' homes.
//!
//! It has two parts. `recorded` is what a person trusted when the setting was turned on, and goes when it is turned off.
//! `fenced_homes` stays: an agent could write to those homes, and turning the setting off and on does not undo that.
//!
//! The file counts more than what this process remembers, because the fence before this one can still be deciding a start.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use goat2_host_kit::durable_fs::write_file_atomic_with_mode;
use serde::{Deserialize, Serialize};

const FILE: &str = "vault-fence-programs.json";
const VERSION: u32 = 2;

/// Where the parts of something really were when it was written down. Every policy since then protects these files and
/// folders. What lies elsewhere now was not protected, so an agent could have changed it.
pub(super) type Covers = BTreeSet<PathBuf>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Named {
    pub(super) path: PathBuf,
    pub(super) covers: Covers,
}

/// What was there when the setting was turned on, and what a person or GOAT itself installed since.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Recorded {
    pub(super) names: BTreeMap<String, Named>,
    pub(super) programs: BTreeMap<PathBuf, Covers>,
    pub(super) arguments: BTreeMap<PathBuf, Covers>,
    pub(super) homes: BTreeMap<PathBuf, Covers>,
    /// Files and folders with settings in homes that fenced sessions write to.
    #[serde(default)]
    pub(super) settings: BTreeMap<PathBuf, Covers>,
    /// The settings that chose a path, in words for a person. Also for a path that no longer counts.
    pub(super) sources: BTreeMap<PathBuf, String>,
}

/// None when nobody knows which homes agents could write to. Then no home in the data folder counts.
pub(super) type FencedHomes = Option<BTreeSet<PathBuf>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct List {
    version: u32,
    /// None while the setting is off, and until the programs were looked for.
    pub(super) recorded: Option<Recorded>,
    /// The field itself must be there.
    #[serde(deserialize_with = "Option::deserialize")]
    pub(super) fenced_homes: FencedHomes,
}

impl List {
    /// For a file that cannot be used. Making a new list could write down what an agent put there.
    pub(super) fn unusable() -> Self {
        Self {
            version: VERSION,
            recorded: Some(Recorded::default()),
            fenced_homes: None,
        }
    }

    fn parse(bytes: &[u8]) -> Self {
        let list = serde_json::from_slice::<Self>(bytes)
            .map_err(|error| error.to_string())
            .and_then(|list| {
                let is_known = list.version == VERSION;
                is_known.then_some(list).ok_or("another version".into())
            });
        list.unwrap_or_else(|error| {
            tracing::warn!(%error, "the list of the providers' programs cannot be used");
            Self::unusable()
        })
    }

    fn write(&self, data_dir: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        write_file_atomic_with_mode(&data_dir.join(FILE), &bytes, 0o600)
    }
}

/// Held while the file is read and written again.
fn lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// None when there is no file. One that is broken, or of another version, is [List::unusable]. An error can be gone the
/// next time, so nothing may be written over the file then.
fn read_locked(data_dir: &Path) -> io::Result<Option<List>> {
    match std::fs::read(data_dir.join(FILE)) {
        Ok(bytes) => Ok(Some(List::parse(&bytes))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn read(data_dir: &Path) -> io::Result<Option<List>> {
    let _lock = lock();
    read_locked(data_dir)
}

/// Save what is trusted now, and leave the homes that are in the file.
pub(super) fn save(
    data_dir: &Path,
    recorded: &Recorded,
    fenced_homes: &FencedHomes,
) -> io::Result<()> {
    let _lock = lock();
    let saved = read_locked(data_dir)?;
    let list = List {
        version: VERSION,
        recorded: Some(recorded.clone()),
        fenced_homes: match saved {
            Some(list) => together(list.fenced_homes, fenced_homes),
            None => fenced_homes.clone(),
        },
    };
    list.write(data_dir)
}

/// Write down that an agent may write to these homes from now on. Gives all of them.
pub(super) fn note(data_dir: &Path, homes: &BTreeSet<PathBuf>) -> io::Result<FencedHomes> {
    let _lock = lock();
    let mut list = read_locked(data_dir)?.unwrap_or(List {
        version: VERSION,
        recorded: None,
        fenced_homes: Some(BTreeSet::new()),
    });
    // Without a list no home in the data folder counts anyway, and it stays so.
    let Some(known) = &mut list.fenced_homes else {
        return Ok(None);
    };
    let before = known.len();
    known.extend(homes.iter().cloned());
    if known.len() != before {
        list.write(data_dir)?;
    }
    Ok(list.fenced_homes)
}

/// The setting is off. What a person trusted goes, and the homes that agents could write to stay.
pub(super) fn forget(data_dir: &Path) -> io::Result<()> {
    let _lock = lock();
    let Some(list) = read_locked(data_dir)? else {
        return Ok(());
    };
    if list.fenced_homes.as_ref().is_some_and(BTreeSet::is_empty) {
        return std::fs::remove_file(data_dir.join(FILE));
    }
    if list.recorded.is_none() {
        return Ok(());
    }
    let list = List {
        recorded: None,
        ..list
    };
    list.write(data_dir)
}

/// The homes of both. Those that this process does not know count when the file names them.
pub(super) fn together(saved: FencedHomes, own: &FencedHomes) -> FencedHomes {
    let mut all = saved?;
    all.extend(own.iter().flatten().cloned());
    Some(all)
}
