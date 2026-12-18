//! Go's `path/filepath` pieces the host keys and the ssh config need byte for byte: `Match`, `Glob` (matches sorted per
//! folder, an unreadable folder silently empty, a bad pattern no matches), `Clean`, `Dir`, `Join`, and the cause of
//! an OS error as Go prints it (`*fs.PathError` without its operation and path).
//!
//! Owner: lane P2-I (dashboard). Ports `path/filepath` (`match.go`: `Match`, `scanChunk`, `matchChunk`, `getEsc`,
//! `Glob`, `glob`, `cleanGlobPath`, `hasMeta`; `path.go`: `Clean`, `Dir`, `Join`, `Split`) for the GOOS this builds for.

use std::io;
use std::path::{Component, Path, PathBuf};

/// The path separator (`filepath.Separator`).
pub const SEP: char = if cfg!(windows) { '\\' } else { '/' };

fn is_sep(c: char) -> bool {
    c == '/' || (cfg!(windows) && c == '\\')
}

/// `filepath.VolumeName`'s length: `C:` or `\\server\share` on Windows (`..` never pops it), 0 elsewhere.
pub fn volume_len(p: &str) -> usize {
    if !cfg!(windows) {
        return 0;
    }
    let b = p.as_bytes();
    let sep = |c: u8| c == b'/' || c == b'\\';
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return 2;
    }
    if b.len() > 2 && sep(b[0]) && sep(b[1]) && !sep(b[2]) {
        let host_end = (2..b.len()).find(|&i| sep(b[i])).unwrap_or(b.len());
        if host_end + 1 >= b.len() {
            return 0;
        }
        let share_end = (host_end + 1..b.len())
            .find(|&i| sep(b[i]))
            .unwrap_or(b.len());
        if share_end > host_end + 1 {
            return share_end;
        }
    }
    0
}

/// `filepath.Clean`: lexical; a Windows volume (drive or UNC share) is kept whole and `..` never pops it.
pub fn clean(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let vl = volume_len(p);
    let vol: String = p[..vl]
        .chars()
        .map(|c| if is_sep(c) { SEP } else { c })
        .collect();
    let p = &p[vl..];
    if p.is_empty() && vl > 0 {
        return vol;
    }
    let rooted = p.starts_with(is_sep);
    let mut out: Vec<&str> = Vec::new();
    for part in p.split(is_sep) {
        match part {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| *l != "..") {
                    out.pop();
                } else if !rooted {
                    out.push("..");
                }
            }
            p => out.push(p),
        }
    }
    let body = out.join(&SEP.to_string());
    let cleaned = match (rooted, body.is_empty()) {
        (true, _) => format!("{SEP}{body}"),
        (false, true) => ".".into(),
        (false, false) => body,
    };
    format!("{vol}{cleaned}")
}

/// [`clean`] for a path the OS names in bytes that need not be UTF-8: `.` dropped and `..` popped lexically, never
/// past the root or the volume, so a symlink before a `..` is not followed (as Go's `filepath.Join` does). Only a root
/// absorbs a `..`: after a drive without one (`C:..\pins`, relative to that drive's working folder) it stays, as in
/// Go.
pub fn clean_path(p: &Path) -> PathBuf {
    let mut out: Vec<Component<'_>> = Vec::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.last() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir) => {}
                _ => out.push(c),
            },
            c => out.push(c),
        }
    }
    if out.is_empty() {
        return PathBuf::from(".");
    }
    out.iter().collect()
}

/// `filepath.Split`: everything up to and including the last separator, and the rest.
pub fn split(p: &str) -> (&str, &str) {
    let i = p.rfind(is_sep).map_or(0, |i| i + 1);
    (&p[..i], &p[i..])
}

/// `filepath.Dir`.
pub fn dir(p: &str) -> String {
    let (d, _) = split(p);
    clean(d)
}

/// `filepath.Join` of two elements.
pub fn join(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => String::new(),
        (true, false) => clean(b),
        (false, true) => clean(a),
        (false, false) => clean(&format!("{a}{SEP}{b}")),
    }
}

/// `filepath.ErrBadPattern`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadPattern;

fn has_meta(p: &str) -> bool {
    let meta: &[char] = if cfg!(windows) {
        &['*', '?', '[']
    } else {
        &['*', '?', '[', '\\']
    };
    p.contains(meta)
}

fn first_char(s: &str) -> (char, usize) {
    s.chars()
        .next()
        .map_or(('\u{FFFD}', 0), |c| (c, c.len_utf8()))
}

/// `scanChunk`.
fn scan_chunk(mut pattern: &str) -> (bool, &str, &str) {
    let mut star = false;
    while let Some(rest) = pattern.strip_prefix('*') {
        pattern = rest;
        star = true;
    }
    let b = pattern.as_bytes();
    let mut inrange = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if !cfg!(windows) && i + 1 < b.len() => i += 1,
            b'[' => inrange = true,
            b']' => inrange = false,
            b'*' if !inrange => break,
            _ => {}
        }
        i += 1;
    }
    // i may sit inside a multibyte character only after a backslash, which escapes a whole character in Go too.
    while !pattern.is_char_boundary(i) {
        i += 1;
    }
    (star, &pattern[..i], &pattern[i..])
}

/// `getEsc`.
fn get_esc(chunk: &str) -> Result<(char, &str), BadPattern> {
    let mut c = chunk;
    if c.is_empty() || c.starts_with(['-', ']']) {
        return Err(BadPattern);
    }
    if !cfg!(windows) && c.starts_with('\\') {
        c = &c[1..];
        if c.is_empty() {
            return Err(BadPattern);
        }
    }
    let (r, n) = first_char(c);
    let rest = &c[n..];
    if rest.is_empty() {
        return Err(BadPattern);
    }
    Ok((r, rest))
}

/// `matchChunk`: the rest of `s` after `chunk` matched its start.
fn match_chunk<'a>(mut chunk: &str, mut s: &'a str) -> Result<Option<&'a str>, BadPattern> {
    let mut failed = false;
    while !chunk.is_empty() {
        if !failed && s.is_empty() {
            failed = true;
        }
        match chunk.as_bytes()[0] {
            b'[' => {
                let mut r = '\0';
                if !failed {
                    let (c, n) = first_char(s);
                    r = c;
                    s = &s[n..];
                }
                chunk = &chunk[1..];
                let mut negated = false;
                if let Some(rest) = chunk.strip_prefix('^') {
                    negated = true;
                    chunk = rest;
                }
                let mut matched = false;
                let mut nrange = 0;
                loop {
                    if nrange > 0 && chunk.starts_with(']') {
                        chunk = &chunk[1..];
                        break;
                    }
                    let (lo, rest) = get_esc(chunk)?;
                    chunk = rest;
                    let mut hi = lo;
                    if let Some(rest) = chunk.strip_prefix('-') {
                        let (h, rest) = get_esc(rest)?;
                        hi = h;
                        chunk = rest;
                    }
                    if lo <= r && r <= hi {
                        matched = true;
                    }
                    nrange += 1;
                }
                if matched == negated {
                    failed = true;
                }
            }
            b'?' => {
                if !failed {
                    let (c, n) = first_char(s);
                    if c == SEP {
                        failed = true;
                    }
                    s = &s[n..];
                }
                chunk = &chunk[1..];
            }
            b => {
                if b == b'\\' && !cfg!(windows) {
                    chunk = &chunk[1..];
                    if chunk.is_empty() {
                        return Err(BadPattern);
                    }
                }
                let (c, n) = first_char(chunk);
                if !failed {
                    let (sc, sn) = first_char(s);
                    // Go compares one byte at a time; a whole character compares the same bytes.
                    if c != sc {
                        failed = true;
                    }
                    s = &s[sn.min(s.len())..];
                }
                chunk = &chunk[n..];
            }
        }
    }
    Ok(if failed { None } else { Some(s) })
}

/// `filepath.Match`.
pub fn matches(mut pattern: &str, mut name: &str) -> Result<bool, BadPattern> {
    'pattern: while !pattern.is_empty() {
        let (star, chunk, rest) = scan_chunk(pattern);
        pattern = rest;
        if star && chunk.is_empty() {
            return Ok(!name.contains(SEP));
        }
        let res = match_chunk(chunk, name);
        if let Ok(Some(t)) = res
            && (t.is_empty() || !pattern.is_empty())
        {
            name = t;
            continue;
        }
        res?;
        if star {
            for (i, c) in name.char_indices() {
                if c == SEP {
                    break;
                }
                let after = &name[i + c.len_utf8()..];
                match match_chunk(chunk, after)? {
                    Some(t) if pattern.is_empty() && !t.is_empty() => continue,
                    Some(t) => {
                        name = t;
                        continue 'pattern;
                    }
                    None => {}
                }
            }
        }
        while !pattern.is_empty() {
            let (_, chunk, rest) = scan_chunk(pattern);
            pattern = rest;
            match_chunk(chunk, "")?;
        }
        return Ok(false);
    }
    Ok(name.is_empty())
}

/// `cleanGlobPath`.
fn clean_glob_path(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    if p.len() == 1 && p.starts_with(is_sep) {
        return p.into();
    }
    if cfg!(windows) && p.len() == 3 && p.as_bytes()[1] == b':' && p.ends_with(is_sep) {
        return p.into();
    }
    p[..p.len() - 1].into()
}

/// `glob`: the names in `dir` that match `pattern`, sorted.
fn glob_dir(dir: &str, pattern: &str, out: &mut Vec<String>) -> Result<(), BadPattern> {
    let Ok(meta) = std::fs::metadata(dir) else {
        return Ok(());
    };
    if !meta.is_dir() {
        return Ok(());
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    let mut names: Vec<String> = rd
        .map_while(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for n in names {
        if matches(pattern, &n)? {
            out.push(join(dir, &n));
        }
    }
    Ok(())
}

/// `filepath.Glob`: every path matching `pattern`; a bad pattern matches nothing.
pub fn glob(pattern: &str) -> Vec<String> {
    glob_checked(pattern, 0).unwrap_or_default()
}

fn glob_checked(pattern: &str, depth: usize) -> Result<Vec<String>, BadPattern> {
    matches(pattern, "")?;
    if depth > 10_000 {
        return Err(BadPattern);
    }
    if !has_meta(pattern) {
        return Ok(match std::fs::symlink_metadata(pattern) {
            Ok(_) => vec![pattern.to_owned()],
            Err(_) => Vec::new(),
        });
    }
    let (d, file) = split(pattern);
    let d = clean_glob_path(d);
    let mut out = Vec::new();
    if !has_meta(&d) {
        glob_dir(&d, file, &mut out)?;
        return Ok(out);
    }
    if d == pattern {
        return Err(BadPattern);
    }
    for m in glob_checked(&d, depth + 1)? {
        glob_dir(&m, file, &mut out)?;
    }
    Ok(out)
}

/// `pathCause`: an OS error as Go's `syscall.Errno` prints it ("permission denied"), any other error as it is.
pub fn cause(e: &io::Error) -> String {
    let Some(code) = e.raw_os_error() else {
        return e.to_string();
    };
    let text = io::Error::from_raw_os_error(code).to_string();
    let text = text
        .strip_suffix(&format!(" (os error {code})"))
        .unwrap_or(&text)
        .to_owned();
    if cfg!(windows) {
        return text;
    }
    let mut c = text.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => text,
    }
}

/// A Go `*fs.PathError` as it prints: `<op> <path>: <cause>`.
pub fn path_error(op: &str, path: &str, e: &io::Error) -> String {
    format!("{op} {path}: {}", cause(e))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn clean_path_pops_dot_dot_lexically_and_never_past_the_root() {
        assert_eq!(
            clean_path(Path::new("/a/link/../known_hosts")),
            PathBuf::from("/a/known_hosts")
        );
        assert_eq!(clean_path(Path::new("/../x")), PathBuf::from("/x"));
        assert_eq!(clean_path(Path::new("a/../../x")), PathBuf::from("../x"));
        assert_eq!(clean_path(Path::new("./")), PathBuf::from("."));
        for p in ["/etc//ssh/./x/../y", "a/b/..", "/k/cm-"] {
            assert_eq!(clean_path(Path::new(p)).to_str().unwrap(), clean(p), "{p}");
        }
    }

    #[test]
    fn match_follows_go() {
        let ok = |p: &str, n: &str| matches(p, n).unwrap();
        assert!(ok("ssh_host_*_key.pub", "ssh_host_ed25519_key.pub"));
        assert!(!ok("ssh_host_*_key.pub", "ssh_host_ed25519_key"));
        assert!(ok("a?c", "abc"));
        assert!(!ok("a?c", "a/c"));
        assert!(ok("[a-c]x", "bx"));
        assert!(!ok("[^a-c]x", "bx"));
        assert!(ok(r"\*", "*"));
        assert!(!ok("*", "a/b"));
        assert!(ok("a*b*c", "axxbyyc"));
        assert_eq!(matches("[", "a"), Err(BadPattern));
        assert_eq!(matches(r"a\", "a"), Err(BadPattern));
        assert_eq!(matches("[]a]", "a"), Err(BadPattern));
    }

    #[test]
    fn clean_dir_join_follow_go() {
        assert_eq!(clean("/etc//ssh/./x/../y"), "/etc/ssh/y");
        assert_eq!(clean("a/../.."), "..");
        assert_eq!(clean(""), ".");
        assert_eq!(dir("/etc/ssh/ssh_host_*_key.pub"), "/etc/ssh");
        assert_eq!(dir("x"), ".");
        assert_eq!(dir("/x"), "/");
        assert_eq!(join("/k/", "cm-"), "/k/cm-");
        assert_eq!(join(".", "x"), "x");
    }

    #[test]
    fn glob_sorts_and_skips_what_it_cannot_read() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().to_str().unwrap();
        for n in ["b.pub", "a.pub", "c.txt"] {
            std::fs::write(d.path().join(n), "x").unwrap();
        }
        assert_eq!(
            glob(&format!("{p}/*.pub")),
            vec![format!("{p}/a.pub"), format!("{p}/b.pub")]
        );
        assert_eq!(glob(&format!("{p}/a.pub")), vec![format!("{p}/a.pub")]);
        assert!(glob(&format!("{p}/missing/*.pub")).is_empty());
        assert!(glob(&format!("{p}/[")).is_empty());
        std::fs::create_dir(d.path().join("s1")).unwrap();
        std::fs::write(d.path().join("s1/k.pub"), "x").unwrap();
        assert_eq!(
            glob(&format!("{p}/s*/*.pub")),
            vec![format!("{p}/s1/k.pub")]
        );
    }

    #[test]
    fn causes_read_as_go_errnos() {
        assert_eq!(
            cause(&io::Error::from_raw_os_error(libc::EACCES)),
            "permission denied"
        );
        assert_eq!(
            cause(&io::Error::from_raw_os_error(libc::ENOENT)),
            "no such file or directory"
        );
        assert_eq!(
            path_error("open", "/x", &io::Error::from_raw_os_error(libc::EACCES)),
            "open /x: permission denied"
        );
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn dot_dot_never_pops_a_drive_or_a_share() {
        assert_eq!(clean(r"\\srv\share\..\x"), r"\\srv\share\x");
        assert_eq!(clean(r"\\srv\share"), r"\\srv\share");
        assert_eq!(clean(r"C:\..\x"), r"C:\x");
        assert_eq!(clean("C:/a/../b"), r"C:\b");
        assert_eq!(volume_len("é\\x"), 0);
        assert_eq!(
            clean_path(Path::new(r"\\srv\share\..\x")),
            PathBuf::from(r"\\srv\share\x")
        );
        // a drive without a root keeps its ..: Go and the ssh config name C:..\pins too
        assert_eq!(
            clean_path(Path::new(r"C:..\pins\known_hosts")),
            PathBuf::from(r"C:..\pins\known_hosts")
        );
        assert_eq!(clean(r"C:..\pins\known_hosts"), r"C:..\pins\known_hosts");
    }
}
