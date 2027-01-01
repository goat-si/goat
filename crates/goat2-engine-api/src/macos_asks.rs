//! Programs that macOS asks a person about before it opens them for the first time. A check that starts one brings the question up on
//! the screen of that Mac, and waits until somebody answers.
use std::path::{Path, PathBuf};

use goat2_contracts::ProviderProbeResult;

/// What GOAT says about such a program. Shell scripts print it between single quotes.
pub const MACOS_ASKS: &str = "macOS asks before it opens this program. Start it once, in GOAT or in Terminal on that Mac, and the question comes up on its screen. Press Open there. Without an Open button, allow it in System Settings under Privacy & Security.";

/// Whether macOS would ask about `program` now. Only reads the mark that a download leaves on a file. False without a mark, and when it
/// cannot be read.
pub fn would_ask(program: &Path) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if test_support::asks_about(program) {
        return true;
    }
    #[cfg(target_os = "macos")]
    let asks = mac::would_ask(program, mac::gatekeeper_is_off);
    #[cfg(not(target_os = "macos"))]
    let asks = {
        let _ = program;
        false
    };
    asks
}

/// The mark itself, with that of the app `program` is in. It changes when a person allows the program.
pub fn mark(program: &Path) -> Option<String> {
    #[cfg(any(test, feature = "test-support"))]
    if test_support::asks_about(program) {
        return Some("asks".into());
    }
    #[cfg(target_os = "macos")]
    let mark = mac::mark(program);
    #[cfg(not(target_os = "macos"))]
    let mark = {
        let _ = program;
        None
    };
    mark
}

/// Whether a check left this row because macOS would ask about the program. A person may start it. Nothing else does.
pub fn is_held(probe: &ProviderProbeResult) -> bool {
    probe.message.as_deref() == Some(MACOS_ASKS)
}

/// The copies of a program that a check may try. It passes over those behind the first one that macOS would ask about. Whether the check
/// starts at all with the first one is for the caller.
pub fn for_a_check(mut copies: impl Iterator<Item = PathBuf>) -> impl Iterator<Item = PathBuf> {
    let first = copies.next();
    first
        .into_iter()
        .chain(copies.filter(|copy| !would_ask(copy)))
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{Path, PathBuf};
    use std::os::unix::ffi::OsStrExt as _;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// Set in the mark once a person allowed the file.
    const ANSWERED: u32 = 0x40;

    pub(super) fn would_ask(program: &Path, asks_nobody: impl FnOnce() -> bool) -> bool {
        let (program, opened) = opened(program);
        let answered = |path| quarantine(path).as_deref().and_then(answered);
        answered(&opened) == Some(false)
            && answered(&program) != Some(true)
            && !is_script(&program)
            && !asks_nobody()
    }

    pub(super) fn mark(program: &Path) -> Option<String> {
        let (program, opened) = opened(program);
        let marks = [quarantine(&opened), quarantine(&program)];
        let marks: Vec<String> = marks.into_iter().flatten().collect();
        (!marks.is_empty()).then(|| marks.join(" "))
    }

    /// The file itself, and what macOS asks about, which is the whole app for a program in one.
    fn opened(program: &Path) -> (PathBuf, PathBuf) {
        let program = program
            .canonicalize()
            .unwrap_or_else(|_| program.to_owned());
        let app = (program.ancestors().skip(1))
            .filter(|folder| folder.extension().is_some_and(|kind| kind == "app"))
            .last()
            .map(Path::to_owned);
        let opened = app.unwrap_or_else(|| program.clone());
        (program, opened)
    }

    fn quarantine(path: &Path) -> Option<String> {
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut mark = [0_u8; 1024];
        // SAFETY: both names end with a NUL, and `mark` is as long as said.
        let len = unsafe {
            libc::getxattr(
                path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                mark.as_mut_ptr().cast(),
                mark.len(),
                0,
                0,
            )
        };
        let mark = mark.get(..usize::try_from(len).ok()?)?;
        Some(String::from_utf8_lossy(mark).into_owned())
    }

    fn answered(mark: &str) -> Option<bool> {
        let flags = u32::from_str_radix(mark.split(';').next()?, 16).ok()?;
        Some(flags & ANSWERED != 0)
    }

    /// macOS opens the interpreter of a script.
    fn is_script(program: &Path) -> bool {
        use std::io::Read as _;
        let mut start = [0; 2];
        std::fs::File::open(program)
            .and_then(|mut file| file.read_exact(&mut start))
            .is_ok_and(|()| start == *b"#!")
    }

    /// With Gatekeeper switched off macOS asks nobody. No answer within two seconds means that it is on.
    pub(super) fn gatekeeper_is_off() -> bool {
        let spctl = crate::spawn_guard::spawn_locked(|| {
            Command::new("/usr/sbin/spctl")
                .arg("--status")
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
        });
        let Ok(mut spctl) = spctl else { return false };
        let started = Instant::now();
        while matches!(spctl.try_wait(), Ok(None)) {
            if started.elapsed() > Duration::from_secs(2) {
                let _ = spctl.kill();
                let _ = spctl.wait();
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let said = spctl.wait_with_output();
        said.is_ok_and(|said| {
            [said.stdout, said.stderr]
                .iter()
                .any(|text| String::from_utf8_lossy(text).contains("disabled"))
        })
    }
}

/// Programs that macOS asks about, on every system.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static ASKED_ABOUT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    /// Until it is dropped, as when a person presses Open.
    #[must_use]
    pub struct AsksAbout(PathBuf);

    pub fn ask_about(program: &Path) -> AsksAbout {
        ASKED_ABOUT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(program.to_owned());
        AsksAbout(program.to_owned())
    }

    impl Drop for AsksAbout {
        fn drop(&mut self) {
            let mut asked = ASKED_ABOUT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(at) = asked.iter().position(|program| *program == self.0) {
                asked.swap_remove(at);
            }
        }
    }

    pub(super) fn asks_about(program: &Path) -> bool {
        ASKED_ABOUT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|asked| asked == program)
    }
}

#[cfg(test)]
#[path = "macos_asks_tests.rs"]
mod tests;
