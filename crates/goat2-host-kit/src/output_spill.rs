//! Long text for an agent: its head and tail inline, the whole text in a file.
//!
//! Callers redact the complete text first, then cut and save it, so a secret can neither straddle
//! a cut nor reach the file.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The longest text shown whole. A longer one keeps this many bytes of head and tail.
pub const INLINE_TEXT_BYTES: usize = 16 * 1024;
/// Saved outputs older than this are removed by the next save.
const KEEP_FOR: Duration = Duration::from_secs(24 * 60 * 60);
/// Saved outputs kept per folder.
const KEEP_FILES: usize = 64;

/// The folder that keeps the saved outputs of `thread`.
pub fn thread_folder(data_dir: &Path, thread: &str) -> PathBuf {
    let name: String = thread
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(80)
        .collect();
    data_dir.join("tool-output").join(name)
}

/// Where a whole text was saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedOutput {
    pub path: PathBuf,
    pub bytes: usize,
    pub lines: usize,
}

/// A text without its middle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadTail<'a> {
    pub head: &'a str,
    pub tail: &'a str,
    pub omitted_bytes: usize,
    /// Lines with any part left out.
    pub omitted_lines: usize,
}

impl HeadTail<'_> {
    /// Head, one line saying what is missing, tail.
    pub fn joined(&self) -> String {
        let gap = format!(
            "[... {} bytes, {} lines left out ...]",
            self.omitted_bytes, self.omitted_lines
        );
        let before = if self.head.ends_with('\n') || self.head.is_empty() {
            ""
        } else {
            "\n"
        };
        let after = if self.tail.starts_with('\n') {
            ""
        } else {
            "\n"
        };
        format!("{}{before}{gap}{after}{}", self.head, self.tail)
    }
}

fn floor_boundary(text: &str, mut at: usize) -> usize {
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Cuts the middle out of a text over `max` bytes: three quarters of the room is head, the rest
/// tail. A cut falls between lines when a line ends in the last quarter of its part.
pub fn head_tail(text: &str, max: usize) -> Option<HeadTail<'_>> {
    if text.len() <= max {
        return None;
    }
    let head_room = max / 4 * 3;
    let head_end = floor_boundary(text, head_room);
    let head_end = text[..head_end]
        .rfind('\n')
        .map(|at| at + 1)
        .filter(|at| *at >= head_room / 4 * 3)
        .unwrap_or(head_end);
    let tail_room = max - head_room;
    let tail_start = floor_boundary(text, text.len() - tail_room);
    let tail_start = text[tail_start..]
        .find('\n')
        .map(|at| tail_start + at + 1)
        .filter(|at| *at < text.len() && *at <= tail_start + tail_room / 4)
        .unwrap_or(tail_start);
    let omitted = &text[head_end..tail_start];
    Some(HeadTail {
        head: &text[..head_end],
        tail: &text[tail_start..],
        omitted_bytes: omitted.len(),
        omitted_lines: omitted.lines().count(),
    })
}

/// Writes a redacted text to a new file only this user can read, and removes old ones.
pub fn save(folder: &Path, name: &str, text: &str) -> io::Result<SavedOutput> {
    private_folder(folder)?;
    prune(folder);
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    let path = folder.join(format!("{safe}.txt"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path)?;
    if let Err(error) = file.write_all(text.as_bytes()) {
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(SavedOutput {
        path,
        bytes: text.len(),
        lines: text.lines().count(),
    })
}

fn private_folder(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)?;
    // A link in its place would send the text somewhere else.
    if fs::symlink_metadata(folder)?.file_type().is_dir() {
        Ok(())
    } else {
        Err(io::Error::other("the output folder is not a folder"))
    }
}

/// Removes outputs past their time in this folder and its siblings, and the oldest over the count.
fn prune(folder: &Path) {
    let now = SystemTime::now();
    let siblings = folder.parent().and_then(|p| fs::read_dir(p).ok());
    for other in siblings.into_iter().flatten().flatten() {
        if other.path() != folder && other.file_type().is_ok_and(|t| t.is_dir()) {
            remove_old(&other.path(), now, usize::MAX);
            // Fails, and should, while anything is left in it.
            let _ = fs::remove_dir(other.path());
        }
    }
    remove_old(folder, now, KEEP_FILES - 1);
}

fn remove_old(folder: &Path, now: SystemTime, keep: usize) {
    let mut files: Vec<(SystemTime, PathBuf)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "txt"))
        .filter_map(|entry| {
            let meta = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some((meta.modified().ok()?, entry.path()))
        })
        .collect();
    files.sort();
    let over = files.len().saturating_sub(keep);
    for (at, (modified, path)) in files.into_iter().enumerate() {
        if at < over || now.duration_since(modified).is_ok_and(|age| age > KEEP_FOR) {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_and_tail_survive_with_exact_counts() {
        let text: String = (0..2000).map(|n| format!("line {n}\n")).collect();
        let cut = head_tail(&text, 4096).expect("long");
        assert!(cut.head.starts_with("line 0\n") && cut.head.ends_with('\n'));
        assert!(cut.tail.starts_with("line ") && cut.tail.ends_with("line 1999\n"));
        assert!(cut.head.len() + cut.tail.len() <= 4096);
        assert_eq!(
            cut.head.len() + cut.tail.len() + cut.omitted_bytes,
            text.len()
        );
        let kept = cut.head.lines().count() + cut.tail.lines().count();
        assert_eq!(kept + cut.omitted_lines, 2000);
        assert!(cut.joined().contains(&format!(
            "[... {} bytes, {} lines left out ...]",
            cut.omitted_bytes, cut.omitted_lines
        )));
        assert_eq!(head_tail("short", 4096), None);
    }

    #[test]
    fn one_long_line_of_wide_characters_is_cut_between_characters() {
        let text = "가나다라".repeat(3000);
        let cut = head_tail(&text, 1000).expect("long");
        assert_eq!(
            cut.head.len() + cut.tail.len() + cut.omitted_bytes,
            text.len()
        );
        assert!(cut.head.len() <= 750 && cut.tail.len() <= 253);
        assert_eq!(cut.omitted_lines, 1);
    }

    #[test]
    fn saved_outputs_are_private_and_the_oldest_go() {
        let dir = tempfile::tempdir().expect("dir");
        let folder = dir.path().join("outputs").join("thread");
        let saved = save(&folder, "cell/1", "a\nb\n").expect("saved");
        assert_eq!(fs::read_to_string(&saved.path).expect("reads"), "a\nb\n");
        assert_eq!((saved.bytes, saved.lines), (4, 2));
        assert_eq!(saved.path.file_name().expect("name"), "cell_1.txt");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).expect("meta").permissions().mode() & 0o777;
            assert_eq!((mode(&saved.path), mode(&folder)), (0o600, 0o700));
        }
        // A name is never written twice.
        assert!(save(&folder, "cell/1", "other").is_err());
        for n in 0..KEEP_FILES + 5 {
            save(&folder, &format!("more-{n}"), "x").expect("saved");
        }
        assert_eq!(fs::read_dir(&folder).expect("dir").count(), KEEP_FILES);
        let old = fs::File::options()
            .write(true)
            .open(folder.join("more-60.txt"))
            .expect("opens");
        old.set_modified(SystemTime::now() - KEEP_FOR * 2)
            .expect("aged");
        let other = dir.path().join("outputs").join("other");
        save(&other, "one", "x").expect("saved");
        assert!(!folder.join("more-60.txt").exists());
        assert!(folder.join("more-61.txt").exists());
    }
}
