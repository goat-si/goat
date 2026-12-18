//! `daemon.log` capping: past 4 MiB the log is copied to `daemon.log.1` and truncated in place, because its
//! writers (a service manager, or the `goat2-pen up` that detached the daemon) hold it open with O_APPEND.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/logcap.go` (`capLog`; `pruneInvites` is P2-B's).

use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;

use goat2_pen_store::atomic::replace;

/// `maxLog`: the size past which daemon.log moves to daemon.log.1.
pub const MAX_LOG: u64 = 4 << 20;
/// The log's file name in the home.
pub const LOG_FILE: &str = "daemon.log";

/// `capLog`.
pub fn cap_log(path: &Path, limit: u64) -> io::Result<()> {
    let size = match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(m) => m.len(),
    };
    if size <= limit {
        return Ok(());
    }
    let mut src = fs::File::open(path)?;
    let mut one = path.as_os_str().to_owned();
    one.push(".1");
    let mut tmp = one.clone();
    tmp.push(".tmp");
    let mut o = OpenOptions::new();
    o.create(true).write(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let copied = o.open(&tmp).and_then(|mut dst| {
        io::copy(&mut src, &mut dst)?;
        dst.sync_all()
    });
    if let Err(e) = copied {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    replace(Path::new(&tmp), Path::new(&one))?;
    OpenOptions::new().write(true).open(path)?.set_len(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_only_past_the_limit() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(LOG_FILE);
        cap_log(&p, 4).unwrap();
        fs::write(&p, b"1234").unwrap();
        cap_log(&p, 4).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"1234");
        fs::write(&p, b"12345").unwrap();
        cap_log(&p, 4).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"");
        assert_eq!(fs::read(d.path().join("daemon.log.1")).unwrap(), b"12345");
    }
}

