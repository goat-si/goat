//! Refuses a driver state folder that another Windows account could change or replace.
//!
//! The folder holds the capability manifest, which decides what the driver may do, and is the
//! driver's home. The Windows part lives in [goat2_engine_api::private_fs::hold_private_dir].

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_engine_api::private_fs::{DirHold, ForeignControl, hold_private_dir};

/// Whether the latest check refused, for the Windows preflight to name the reason.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Checks dir and its parent and holds both until the answer is dropped.
pub(super) fn hold(dir: &Path) -> std::io::Result<DirHold> {
    let held = hold_private_dir(dir);
    REFUSED.store(
        held.as_ref().is_err_and(ForeignControl::is),
        Ordering::Release,
    );
    held
}

/// True when the latest driver start was refused because another account controls the folder.
pub(crate) fn refused() -> bool {
    REFUSED.load(Ordering::Acquire)
}
