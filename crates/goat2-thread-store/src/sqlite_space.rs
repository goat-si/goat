//! Bounded SQLite space reclaim. Full VACUUM is never issued: a page count below 1 makes
//! SQLite clear the whole freelist, so a zero request does not run the pragma at all.

use std::io;
use std::path::Path;

use rusqlite::Connection;

/// Free pages may use at most this fraction of the database file.
pub const FREE_BUDGET_PERCENT: u64 = 5;
/// And never more than 64 MiB, whichever is smaller.
pub const FREE_BUDGET_CAP_BYTES: u64 = 64 << 20;
/// Commit-path reclaim never asks for more pages than this.
pub const COMMIT_RECLAIM_MAX_PAGES: u32 = 256;
/// Idle reclaim frees at most this many pages per call.
pub const RECLAIM_BATCH_SIZE: u32 = 4;

/// What one look at a database's free pages found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeSpace {
    pub page_size: u64,
    pub page_count: u64,
    pub freelist_pages: u64,
    /// PRAGMA auto_vacuum is INCREMENTAL (2). Other modes cannot shrink without a full vacuum.
    pub incremental: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleStep {
    /// The freelist is inside the budget, or this call could not free a page.
    Done,
    /// More pages sit above the budget.
    More,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupMethod {
    /// APFS clone (clonefile, the same copy as cp -c).
    Clone,
    /// Ordinary byte copy. Used off macOS and when clonefile refuses the volume.
    Copy,
}

/// Pages the free list may keep: min(5% of the file, 64 MiB) in pages.
pub fn budget_pages(space: &FreeSpace) -> u64 {
    if space.page_size == 0 {
        return 0;
    }
    let db_bytes = space.page_count.saturating_mul(space.page_size);
    let uncapped = db_bytes.saturating_mul(FREE_BUDGET_PERCENT) / 100;
    let budget_bytes = uncapped.min(FREE_BUDGET_CAP_BYTES);
    budget_bytes / space.page_size
}

/// Freelist pages above budget_pages. Zero when auto-vacuum is not incremental.
pub fn excess_pages(space: &FreeSpace) -> u64 {
    if !space.incremental {
        return 0;
    }
    space.freelist_pages.saturating_sub(budget_pages(space))
}

pub fn commit_pages(space: &FreeSpace) -> u32 {
    excess_pages(space).min(u64::from(COMMIT_RECLAIM_MAX_PAGES)) as u32
}

pub fn idle_pages(space: &FreeSpace) -> u32 {
    excess_pages(space).min(u64::from(RECLAIM_BATCH_SIZE)) as u32
}

pub fn read_free_space(conn: &Connection) -> rusqlite::Result<FreeSpace> {
    let page_size: i64 = conn.pragma_query_value(None, "page_size", |row| row.get(0))?;
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |row| row.get(0))?;
    let freelist_pages: i64 = conn.pragma_query_value(None, "freelist_count", |row| row.get(0))?;
    let auto_vacuum: i64 = conn.pragma_query_value(None, "auto_vacuum", |row| row.get(0))?;
    Ok(FreeSpace {
        page_size: u64::try_from(page_size).unwrap_or(0),
        page_count: u64::try_from(page_count).unwrap_or(0),
        freelist_pages: u64::try_from(freelist_pages).unwrap_or(0),
        incremental: auto_vacuum == 2,
    })
}

/// Frees up to max_pages freelist pages, stepping every result row. Zero does not run the pragma.
pub fn incremental_vacuum(conn: &Connection, max_pages: u32) -> rusqlite::Result<u32> {
    if max_pages == 0 {
        return Ok(0);
    }
    let sql = format!("PRAGMA incremental_vacuum({max_pages})");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut freed = 0u32;
    while rows.next()?.is_some() {
        freed = freed.saturating_add(1);
    }
    Ok(freed)
}

/// One commit-path reclaim: at most COMMIT_RECLAIM_MAX_PAGES pages above the budget.
pub fn reclaim_after_commit(conn: &Connection) -> rusqlite::Result<u32> {
    let space = read_free_space(conn)?;
    incremental_vacuum(conn, commit_pages(&space))
}

/// One idle micro-batch of at most RECLAIM_BATCH_SIZE pages.
pub fn reclaim_idle_batch(conn: &Connection) -> rusqlite::Result<IdleStep> {
    let space = read_free_space(conn)?;
    let pages = idle_pages(&space);
    if pages == 0 {
        return Ok(IdleStep::Done);
    }
    let freed = incremental_vacuum(conn, pages)?;
    let after = read_free_space(conn)?;
    if freed == 0 || excess_pages(&after) == 0 {
        Ok(IdleStep::Done)
    } else {
        Ok(IdleStep::More)
    }
}

/// Copies src onto dst. On macOS this tries an APFS clone first.
pub fn clone_or_copy(src: &Path, dst: &Path) -> io::Result<BackupMethod> {
    #[cfg(target_os = "macos")]
    {
        if clone_file(src, dst).is_ok() {
            return Ok(BackupMethod::Clone);
        }
    }
    std::fs::copy(src, dst)?;
    Ok(BackupMethod::Copy)
}

#[cfg(target_os = "macos")]
fn clone_file(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(src.as_os_str().as_bytes())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    let to = std::ffi::CString::new(dst.as_os_str().as_bytes())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    // CLONE_NOFOLLOW: do not follow a symlink at the destination.
    let rc = unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0x0001) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space(page_count: u64, freelist: u64) -> FreeSpace {
        FreeSpace {
            page_size: 4096,
            page_count,
            freelist_pages: freelist,
            incremental: true,
        }
    }

    #[test]
    fn budget_is_five_percent_and_caps_at_64_mib() {
        assert_eq!(budget_pages(&space(1000, 0)), 50);
        let huge = space(10_000_000, 0);
        assert_eq!(budget_pages(&huge), FREE_BUDGET_CAP_BYTES / 4096);
    }

    #[test]
    fn non_incremental_databases_have_no_excess() {
        let mut row = space(1000, 900);
        row.incremental = false;
        assert_eq!(excess_pages(&row), 0);
        assert_eq!(commit_pages(&row), 0);
    }

    fn freelist_db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("t.sqlite")).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             CREATE TABLE t (b BLOB);",
        )
        .unwrap();
        let blob = vec![7u8; 3500];
        let tx = conn.transaction().unwrap();
        for _ in 0..2500 {
            tx.execute("INSERT INTO t (b) VALUES (?1)", [&blob])
                .unwrap();
        }
        tx.commit().unwrap();
        conn.execute("DELETE FROM t", []).unwrap();
        (dir, conn)
    }

    #[test]
    fn commit_reclaim_frees_at_most_256_pages_and_idle_frees_4() {
        let (_dir, conn) = freelist_db();
        let before = read_free_space(&conn).unwrap();
        assert!(
            excess_pages(&before) > u64::from(COMMIT_RECLAIM_MAX_PAGES),
            "fixture freelist excess {}, want more than 256",
            excess_pages(&before)
        );
        let freed = reclaim_after_commit(&conn).unwrap();
        assert_eq!(freed, COMMIT_RECLAIM_MAX_PAGES);
        let mid = read_free_space(&conn).unwrap();
        assert_eq!(
            before.freelist_pages - mid.freelist_pages,
            u64::from(COMMIT_RECLAIM_MAX_PAGES)
        );
        let idle = reclaim_idle_batch(&conn).unwrap();
        assert_eq!(idle, IdleStep::More);
        let after = read_free_space(&conn).unwrap();
        assert_eq!(
            mid.freelist_pages - after.freelist_pages,
            u64::from(RECLAIM_BATCH_SIZE)
        );
    }

    #[test]
    fn zero_page_request_does_not_clear_the_freelist() {
        let (_dir, conn) = freelist_db();
        let before = read_free_space(&conn).unwrap().freelist_pages;
        assert_eq!(incremental_vacuum(&conn, 0).unwrap(), 0);
        assert_eq!(read_free_space(&conn).unwrap().freelist_pages, before);
    }

    #[test]
    fn within_budget_reclaims_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("small.sqlite")).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             CREATE TABLE t (n INTEGER);
             INSERT INTO t VALUES (1);",
        )
        .unwrap();
        assert_eq!(reclaim_after_commit(&conn).unwrap(), 0);
        assert_eq!(reclaim_idle_batch(&conn).unwrap(), IdleStep::Done);
    }

    #[test]
    fn none_auto_vacuum_does_not_reclaim_or_report_more_work() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("none.sqlite")).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = NONE;
             CREATE TABLE t (b BLOB);",
        )
        .unwrap();
        let blob = vec![9u8; 3500];
        for _ in 0..400 {
            conn.execute("INSERT INTO t (b) VALUES (?1)", [&blob])
                .unwrap();
        }
        conn.execute("DELETE FROM t", []).unwrap();
        let before = read_free_space(&conn).unwrap();
        assert!(!before.incremental);
        assert!(
            before.freelist_pages > 10,
            "freelist {}",
            before.freelist_pages
        );
        assert_eq!(excess_pages(&before), 0);
        assert_eq!(reclaim_idle_batch(&conn).unwrap(), IdleStep::Done);
        assert_eq!(
            read_free_space(&conn).unwrap().freelist_pages,
            before.freelist_pages
        );
    }

    #[test]
    fn clone_or_copy_on_this_host_matches_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.bin");
        let dst = dir.path().join("dst.bin");
        std::fs::write(&src, b"sqlite-bytes").unwrap();
        let method = clone_or_copy(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"sqlite-bytes");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(method, BackupMethod::Copy);
        #[cfg(target_os = "macos")]
        {
            let _ = method;
        }
    }
}
