//! Restore and immediately save `--meter-state` to catch unwritable files at startup (`relaycmd.go:625-670`).
//! Save changes periodically, retry failures and always save on shutdown.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::LogSink;
use super::files::{go_path_error, remove_stale_temps, write_file_atomic};
use crate::Error;

/// Restore, track changes and persist the relay meter (`meterstate.go`).
pub trait MeterState: Send + Sync {
    /// `RestoreMeter`: replace the counts with a saved state file's; the error is Go's text.
    fn restore(&self, saved: &[u8]) -> Result<(), String>;
    /// `TakeMeterChange`: whether an account was charged since the last call, clearing the mark.
    fn take_change(&self) -> bool;
    /// `MarkMeterChanged`: mark the counts changed, so the next save writes them.
    fn mark_changed(&self);
    /// `WriteMeter`: the state file's bytes.
    fn write(&self, out: &mut dyn Write) -> io::Result<()>;
}

/// Saves `--meter-state`; built by [`MeterKeeper::start`].
pub struct MeterKeeper {
    inner: Option<(PathBuf, Arc<dyn MeterState>)>,
    lock: Mutex<()>,
}

impl MeterKeeper {
    /// Remove stale temporaries and restore before saving. Missing files start at zero, unreadable files fail
    /// startup. Without a path, warn metered relays that restart resets counts.
    pub fn start(
        state_file: Option<&Path>,
        metering: bool,
        meter: Option<Arc<dyn MeterState>>,
        log: Option<&LogSink>,
    ) -> Result<MeterKeeper, Error> {
        let Some(path) = state_file else {
            if metering && let Some(log) = log {
                log(
                    "goat2-pen relay: metering without --meter-state: a restart starts every count at zero",
                );
            }
            return Ok(MeterKeeper {
                inner: None,
                lock: Mutex::new(()),
            });
        };
        let meter = meter.ok_or_else(|| {
            Error::Config("--meter-state: the relay core keeps no meter state".to_owned())
        })?;
        remove_stale_temps(path);
        match std::fs::read(path) {
            Ok(saved) => meter
                .restore(&saved)
                .map_err(|e| Error::Config(format!("--meter-state {}: {e}", path.display())))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(Error::Config(format!(
                    "--meter-state: {}",
                    go_path_error("open", path, &e)
                )));
            }
        }
        let keeper = MeterKeeper {
            inner: Some((path.to_path_buf(), meter)),
            lock: Mutex::new(()),
        };
        keeper.save(true).map_err(|e| {
            Error::Config(format!(
                "--meter-state {} cannot be written: {e}",
                path.display()
            ))
        })?;
        Ok(keeper)
    }

    /// Whether a state file is kept.
    pub fn keeps_state(&self) -> bool {
        self.inner.is_some()
    }

    /// Save changes or force a final save when configured. Mark dirty again on failure.
    pub fn save(&self, final_save: bool) -> io::Result<()> {
        let Some((path, meter)) = &self.inner else {
            return Ok(());
        };
        let _one_at_a_time = match self.lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if !meter.take_change() && !final_save {
            return Ok(());
        }
        if let Err(e) = write_file_atomic(path, 0o600, |w| meter.write(w)) {
            meter.mark_changed();
            return Err(e);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;

    #[derive(Default)]
    struct FakeMeter {
        counts: Mutex<Vec<u8>>,
        changed: AtomicBool,
        writes: AtomicUsize,
        fail_write: AtomicBool,
    }

    impl MeterState for FakeMeter {
        fn restore(&self, saved: &[u8]) -> Result<(), String> {
            if saved.starts_with(b"bad") {
                return Err("meter state: bad version".into());
            }
            *self.counts.lock().unwrap() = saved.to_vec();
            Ok(())
        }
        fn take_change(&self) -> bool {
            self.changed.swap(false, Ordering::SeqCst)
        }
        fn mark_changed(&self) {
            self.changed.store(true, Ordering::SeqCst);
        }
        fn write(&self, out: &mut dyn Write) -> io::Result<()> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            if self.fail_write.load(Ordering::SeqCst) {
                return Err(io::Error::other("disk full"));
            }
            out.write_all(&self.counts.lock().unwrap())
        }
    }

    fn logs() -> (LogSink, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        (
            Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_owned())),
            lines,
        )
    }

    #[test]
    fn p3d_without_a_state_file_a_metering_relay_warns_and_saves_nothing() {
        let (log, lines) = logs();
        let k = MeterKeeper::start(None, true, None, Some(&log)).unwrap();
        assert!(!k.keeps_state());
        k.save(true).unwrap();
        assert_eq!(
            lines.lock().unwrap().as_slice(),
            [
                "goat2-pen relay: metering without --meter-state: a restart starts every count at zero"
            ]
        );
        let (log, lines) = logs();
        MeterKeeper::start(None, false, None, Some(&log)).unwrap();
        assert!(lines.lock().unwrap().is_empty());
    }

    #[test]
    fn p3d_state_is_restored_written_at_once_and_saved_only_when_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meter.json");
        std::fs::write(&path, b"saved counts").unwrap();
        std::fs::write(dir.path().join(".meter.json.tmp42"), b"stale").unwrap();
        let meter = Arc::new(FakeMeter::default());
        let k = MeterKeeper::start(Some(&path), true, Some(meter.clone()), None).unwrap();
        assert_eq!(meter.counts.lock().unwrap().as_slice(), b"saved counts");
        assert_eq!(
            meter.writes.load(Ordering::SeqCst),
            1,
            "saved once at start"
        );
        assert!(!dir.path().join(".meter.json.tmp42").exists());
        k.save(false).unwrap();
        assert_eq!(meter.writes.load(Ordering::SeqCst), 1, "nothing changed");
        *meter.counts.lock().unwrap() = b"new counts".to_vec();
        meter.mark_changed();
        k.save(false).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new counts");
        k.save(true).unwrap();
        assert_eq!(
            meter.writes.load(Ordering::SeqCst),
            3,
            "a final save always writes"
        );
    }

    #[test]
    fn p3d_a_failed_save_is_retried() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m");
        let meter = Arc::new(FakeMeter::default());
        let k = MeterKeeper::start(Some(&path), true, Some(meter.clone()), None).unwrap();
        meter.fail_write.store(true, Ordering::SeqCst);
        meter.mark_changed();
        assert_eq!(k.save(false).unwrap_err().to_string(), "disk full");
        meter.fail_write.store(false, Ordering::SeqCst);
        k.save(false).unwrap();
        assert_eq!(meter.writes.load(Ordering::SeqCst), 3);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn p3d_unreadable_unrestorable_or_unwritable_state_stops_the_relay() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad");
        std::fs::write(&bad, b"bad bytes").unwrap();
        let meter: Arc<dyn MeterState> = Arc::new(FakeMeter::default());
        let e = MeterKeeper::start(Some(&bad), true, Some(meter.clone()), None)
            .err()
            .unwrap();
        assert_eq!(
            e.to_string(),
            format!("--meter-state {}: meter state: bad version", bad.display())
        );
        // A directory cannot be read as a state file.
        let e = MeterKeeper::start(Some(dir.path()), true, Some(meter.clone()), None)
            .err()
            .unwrap();
        assert!(e.to_string().starts_with("--meter-state: open "), "{e}");
        // A file in a folder that does not exist cannot be written.
        let nowhere = dir.path().join("no").join("m");
        let e = MeterKeeper::start(Some(&nowhere), true, Some(meter.clone()), None)
            .err()
            .unwrap();
        assert!(
            e.to_string().starts_with(&format!(
                "--meter-state {} cannot be written: ",
                nowhere.display()
            )),
            "{e}"
        );
        // A core without a meter cannot keep one.
        let e = MeterKeeper::start(Some(&dir.path().join("x")), true, None, None)
            .err()
            .unwrap();
        assert_eq!(
            e.to_string(),
            "--meter-state: the relay core keeps no meter state"
        );
    }
}
