//! The document worker: `goat2-host --document-text-worker <pdf|docx|xlsx|pptx>` reads one file from
//! its stdin and writes its text to stdout, then exits.
//!
//! The reply is one JSON line ([Header]) followed by the text. Before the first byte is read the
//! process limits itself ([confine]), so a file that gets past the counted limits of the readers
//! ends this process and never the host.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use super::{DocumentFormat, MAX_INPUT_BYTES, ReadError, extract};

/// The hidden `goat2-host` argument that turns the process into a document worker.
pub const WORKER_FLAG: &str = "--document-text-worker";
/// Memory the worker may use on top of what the process holds when it starts.
pub(super) const MEMORY_BYTES: u64 = 384 * 1024 * 1024;
/// Processor seconds the worker may use (Unix).
#[cfg(unix)]
const CPU_SECONDS: u64 = 20;
/// Exit code when the worker could not limit itself.
const EXIT_NOT_CONFINED: i32 = 3;
/// Exit code when the watchdog saw too much memory in use (macOS).
#[cfg(target_os = "macos")]
const EXIT_MEMORY: i32 = 4;

/// The reply's first line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Header {
    /// Bytes of text after this line; none when the file was refused.
    pub(super) bytes: usize,
    #[serde(default)]
    pub(super) truncated: bool,
    /// Why the file gave no text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) refused: Option<String>,
}

/// Runs the worker when this process was started as one, and returns its exit code.
pub fn maybe_run_from_args() -> Option<i32> {
    let mut argv = std::env::args_os().skip(1);
    (argv.next().as_deref() == Some(OsStr::new(WORKER_FLAG))).then(|| run(argv))
}

fn run(mut args: impl Iterator<Item = OsString>) -> i32 {
    let format = match (args.next(), args.next()) {
        (Some(format), None) => format.to_str().and_then(DocumentFormat::parse),
        _ => None,
    };
    let Some(format) = format else {
        eprintln!("usage: goat2-host {WORKER_FLAG} <pdf|docx|xlsx|pptx>");
        return 2;
    };
    if let Err(error) = confine() {
        eprintln!("document worker: {error}");
        return EXIT_NOT_CONFINED;
    }
    match serve(io::stdin().lock(), &mut io::stdout().lock(), format) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// Reads one file from `input` and writes the reply.
pub(super) fn serve(
    input: impl Read,
    output: &mut impl Write,
    format: DocumentFormat,
) -> io::Result<()> {
    let mut bytes = Vec::new();
    input
        .take(MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let result = if bytes.len() > MAX_INPUT_BYTES {
        Err(ReadError::Limit("the file is too large"))
    } else {
        extract(&bytes, format)
    };
    let (header, text) = match result {
        Ok(read) => (
            Header {
                bytes: read.text.len(),
                truncated: read.truncated,
                refused: None,
            },
            read.text,
        ),
        Err(why) => (
            Header {
                bytes: 0,
                truncated: false,
                refused: Some(why.to_string()),
            },
            String::new(),
        ),
    };
    serde_json::to_writer(&mut *output, &header)?;
    output.write_all(b"\n")?;
    output.write_all(text.as_bytes())?;
    output.flush()
}

/// Limits this process: no core dump, no file writes, bounded processor time and memory.
#[cfg(unix)]
fn confine() -> io::Result<()> {
    limit(libc::RLIMIT_CORE, 0)?;
    limit(libc::RLIMIT_FSIZE, 0)?;
    limit(libc::RLIMIT_CPU, CPU_SECONDS)?;
    #[cfg(target_os = "linux")]
    limit(libc::RLIMIT_AS, address_space()? + MEMORY_BYTES)?;
    // macOS accepts RLIMIT_AS and does not enforce it: watch the memory in use instead.
    #[cfg(target_os = "macos")]
    watch_memory()?;
    Ok(())
}

#[cfg(unix)]
fn limit(resource: Resource, value: u64) -> io::Result<()> {
    let limit = libc::rlimit {
        rlim_cur: value as libc::rlim_t,
        rlim_max: value as libc::rlim_t,
    };
    // SAFETY: `limit` is a complete struct that outlives the call.
    if unsafe { libc::setrlimit(resource, &limit) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
type Resource = libc::__rlimit_resource_t;
#[cfg(all(unix, not(all(target_os = "linux", target_env = "gnu"))))]
type Resource = libc::c_int;

/// The address space the process has mapped now (its program and libraries).
#[cfg(target_os = "linux")]
fn address_space() -> io::Result<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm")?;
    let pages: u64 = statm
        .split_whitespace()
        .next()
        .and_then(|pages| pages.parse().ok())
        .ok_or_else(|| io::Error::other("unreadable /proc/self/statm"))?;
    // SAFETY: a plain query without pointers.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    Ok(pages * u64::try_from(page).unwrap_or(4096))
}

/// Ends the process when its peak resident size passes the limit. The process lives for one file,
/// so the short interval costs nothing while the host is idle.
#[cfg(target_os = "macos")]
fn watch_memory() -> io::Result<()> {
    std::thread::Builder::new()
        .name("document-memory".into())
        .spawn(|| {
            loop {
                let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
                // SAFETY: getrusage fills the struct it is given; ru_maxrss is in bytes on macOS.
                let peak = unsafe {
                    if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) == 0 {
                        usage.assume_init().ru_maxrss
                    } else {
                        0
                    }
                };
                if u64::try_from(peak).unwrap_or(0) > MEMORY_BYTES {
                    // SAFETY: ends the process at once; it owns nothing that needs cleaning up.
                    unsafe { libc::_exit(EXIT_MEMORY) }
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        })
        .map(|_| ())
}

/// Puts this process in a job of its own with a memory limit, and forbids it any child process.
#[cfg(windows)]
fn confine() -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let job = goat2_engine_api::windows_job::new_kill_on_close_job()?;
    // SAFETY: an all-zero limit structure is valid; the fields used are set below.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    limits.ProcessMemoryLimit = MEMORY_BYTES as usize;
    // SAFETY: the job handle is live and `limits` is the structure this class expects;
    // GetCurrentProcess answers a pseudo handle that needs no close.
    let done = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) != 0
            && AssignProcessToJobObject(job.as_raw_handle(), GetCurrentProcess()) != 0
    };
    if !done {
        return Err(io::Error::last_os_error());
    }
    // Closing the last handle would end this process: the job lives as long as the process does.
    std::mem::forget(job);
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// Runs in a child process only: it limits the process it is in.
    #[test]
    #[ignore = "started by the_worker_cannot_use_more_memory_than_its_limit"]
    fn confined_child() {
        confine().unwrap();
        let some = vec![1u8; 64 * 1024 * 1024];
        assert_eq!(some.iter().filter(|b| **b == 1).count(), some.len());
        println!("small-ok");
        let more: Vec<u8> = Vec::with_capacity(MEMORY_BYTES as usize + 1);
        println!("large-ok {}", more.capacity());
    }

    #[test]
    fn the_worker_cannot_use_more_memory_than_its_limit() {
        let out = std::process::Command::new(goat2_host_testkit::test_self_exe())
            .args([
                "--exact",
                "search::documents::worker::tests::confined_child",
            ])
            .args(["--ignored", "--nocapture", "--test-threads=1"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(said.contains("small-ok"), "{said}");
        assert!(
            !said.contains("large-ok") && !out.status.success(),
            "{said}"
        );
    }
}
