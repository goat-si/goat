//! The `import_goat1_threads` command (#5518) without the running host: the host gathers what it
//! knows into a [HostImport] and runs [import] off its async runtime. Kept out of goat2-host-core
//! (`host-core-src-lines` ratchet).

use std::sync::{Arc, Mutex, PoisonError};

use goat2_host_projects::Projects;
use goat2_host_store::goat1_import::{Goat1ImportError, HostImport, import_for_host};

use crate::api::{CommandValue, Reason};
use crate::store::ThreadStore;

/// Import GOAT 1 threads into `store` (blocking). `one_import` is the host's import lock, shared
/// with the Dev import, so one import runs at a time. Without the host's project list the threads
/// come without projects. An error is the refusal's reason and message.
pub fn import(
    request: HostImport,
    one_import: &Mutex<()>,
    store: &dyn ThreadStore,
    projects: &Result<Arc<Projects>, String>,
) -> Result<CommandValue, (Reason, String)> {
    let _one_import = one_import.lock().unwrap_or_else(PoisonError::into_inner);
    let mut projects = projects.as_ref().ok().map(|p| &**p);
    match import_for_host(request, store, &mut projects) {
        Ok(report) => Ok(CommandValue {
            goat1_import: Some(Box::new(report)),
            ..CommandValue::default()
        }),
        Err(Goat1ImportError::Invalid(message)) => Err((Reason::InvalidRequest, message)),
        Err(e) => Err((Reason::NotAvailable, e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::LaneAStore;

    fn request(from: Option<&str>, home: &std::path::Path, data: &std::path::Path) -> HostImport {
        HostImport {
            from: from.map(str::to_owned),
            dry_run: false,
            home: Some(home.to_path_buf()),
            data_dir: data.to_path_buf(),
            known_instances: Vec::new(),
            fallback_model: None,
        }
    }

    #[test]
    fn a_relative_goat1_folder_is_an_invalid_request() {
        let (home, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (store, _) = LaneAStore::open(data.path()).unwrap();
        let refused = import(
            request(Some("goat1/userdata"), home.path(), data.path()),
            &Mutex::new(()),
            &store,
            &Err("no projects".into()),
        )
        .unwrap_err();
        assert_eq!(refused.0, Reason::InvalidRequest, "{refused:?}");
        assert!(refused.1.contains("absolute"), "{refused:?}");
    }

    #[test]
    fn no_goat1_database_is_not_available_and_writes_nothing() {
        let (home, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (store, _) = LaneAStore::open(data.path()).unwrap();
        let named = home.path().join("userdata");
        std::fs::create_dir_all(&named).unwrap();
        for from in [None, Some(named.to_str().unwrap())] {
            let refused = import(
                request(from, home.path(), data.path()),
                &Mutex::new(()),
                &store,
                &Err("no projects".into()),
            )
            .unwrap_err();
            assert_eq!(refused.0, Reason::NotAvailable, "{from:?}: {refused:?}");
        }
        assert!(store.cards().is_empty());
        let staged = std::fs::read_dir(data.path().join("threads"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains("goat1"))
            .count();
        assert_eq!(staged, 0, "no staging folder is left behind");
    }

    #[test]
    fn a_poisoned_import_lock_does_not_block_the_next_import() {
        let (home, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (store, _) = LaneAStore::open(data.path()).unwrap();
        let lock = Mutex::new(());
        let _ = std::panic::catch_unwind(|| {
            let _held = lock.lock().unwrap();
            panic!("an earlier import panicked");
        });
        assert!(lock.is_poisoned());
        let refused = import(
            request(None, home.path(), data.path()),
            &lock,
            &store,
            &Err("no projects".into()),
        )
        .unwrap_err();
        assert_eq!(refused.0, Reason::NotAvailable, "{refused:?}");
    }
}
