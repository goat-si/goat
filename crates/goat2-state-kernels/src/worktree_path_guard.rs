//! Which path text may name something inside a repository, and which absolute path is a managed worktree.
//!
//! Only the text is judged. The caller resolves symlinks before [managed_location], and opens a relative path below the
//! repository root. [check_relative] gives the same answer on every OS, so a spelling that only Windows reads as `..` or
//! `.git` is refused everywhere. [managed_location] judges a path that is already real, so it refuses only `..` itself.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRefusal {
    /// Names nothing below the root.
    Empty,
    Nul,
    Backslash,
    HomeRelative,
    Absolute,
    DrivePrefix,
    /// Has a `..` part.
    Traversal,
    /// A part that is only dots and spaces before any `:`. Windows drops those characters.
    DotsOnly,
    GitDirectory,
    NotAbsolute,
    FilesystemRoot,
    OutsideRoot,
    /// Below the root, but not exactly `<repository>/<name>`.
    WrongDepth,
}

/// What one part between slashes means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    /// Empty or `.`: stays in the same folder.
    Skip,
    Parent,
    DotsOnly,
    Drive,
    /// `.git` in any spelling a file system may accept: case, trailing dots and spaces, a stream, the short name.
    Git,
    Name,
}

pub fn classify_segment(segment: &[u8]) -> Segment {
    match segment {
        b"" | b"." => return Segment::Skip,
        b".." => return Segment::Parent,
        [letter, b':', ..] if letter.is_ascii_alphabetic() => return Segment::Drive,
        _ => {}
    }
    let mut stem = segment.split(|b| *b == b':').next().unwrap_or_default();
    while let [rest @ .., b'.' | b' '] = stem {
        stem = rest;
    }
    if stem.is_empty() {
        Segment::DotsOnly
    } else if stem.eq_ignore_ascii_case(b".git") || stem.eq_ignore_ascii_case(b"git~1") {
        Segment::Git
    } else {
        Segment::Name
    }
}

/// Text that [check_relative] accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelativePath<'a>(&'a str);

impl<'a> RelativePath<'a> {
    /// The folder and file names from the root down.
    pub fn segments(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        self.0.split('/').filter(|s| !matches!(*s, "" | "."))
    }
}

/// Trims `raw` and accepts it when it names something below the root it is joined to.
pub fn check_relative(raw: &str) -> Result<RelativePath<'_>, PathRefusal> {
    let trimmed = raw.trim();
    check_relative_bytes(trimmed.as_bytes())?;
    Ok(RelativePath(trimmed))
}

/// [check_relative] without the trim. Answers how many names the path has.
pub fn check_relative_bytes(raw: &[u8]) -> Result<usize, PathRefusal> {
    if raw.contains(&0) {
        return Err(PathRefusal::Nul);
    }
    if raw.contains(&b'\\') {
        return Err(PathRefusal::Backslash);
    }
    match raw {
        [b'~', ..] => return Err(PathRefusal::HomeRelative),
        [b'/', ..] => return Err(PathRefusal::Absolute),
        _ => {}
    }
    let mut names = 0usize;
    for segment in raw.split(|b| *b == b'/') {
        match classify_segment(segment) {
            Segment::Skip => {}
            Segment::Name => names = names.saturating_add(1),
            Segment::Parent => return Err(PathRefusal::Traversal),
            Segment::DotsOnly => return Err(PathRefusal::DotsOnly),
            Segment::Drive => return Err(PathRefusal::DrivePrefix),
            Segment::Git => return Err(PathRefusal::GitDirectory),
        }
    }
    if names == 0 {
        Err(PathRefusal::Empty)
    } else {
        Ok(names)
    }
}

/// The two names of a managed worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManagedLocation<'a> {
    pub repository: &'a [u8],
    pub name: &'a [u8],
}

/// Accepts `candidate` when it is exactly `<root>/<repository>/<name>`. Both are absolute, `/`-separated and already real.
pub fn managed_location<'a>(
    root: &[u8],
    candidate: &'a [u8],
) -> Result<ManagedLocation<'a>, PathRefusal> {
    if root.contains(&0) || candidate.contains(&0) {
        return Err(PathRefusal::Nul);
    }
    if !root.starts_with(b"/") || !candidate.starts_with(b"/") {
        return Err(PathRefusal::NotAbsolute);
    }
    let (repository, name) = two_names_below(Names(root), Names(candidate), &b".."[..])?;
    Ok(ManagedLocation { repository, name })
}

/// The two names of `candidate` after all names of `root`. Whole names are compared: `/worktrees-old` is not below
/// `/worktrees`.
fn two_names_below<R: PartialEq, N: PartialEq<R>>(
    mut root: impl Iterator<Item = R> + Clone,
    mut candidate: impl Iterator<Item = N> + Clone,
    parent: R,
) -> Result<(N, N), PathRefusal> {
    if root.clone().any(|n| n == parent) || candidate.clone().any(|n| n == parent) {
        return Err(PathRefusal::Traversal);
    }
    let mut want = root.next();
    if want.is_none() {
        return Err(PathRefusal::FilesystemRoot);
    }
    while let Some(name) = want {
        if candidate.next().is_none_or(|n| n != name) {
            return Err(PathRefusal::OutsideRoot);
        }
        want = root.next();
    }
    match (candidate.next(), candidate.next(), candidate.next()) {
        (Some(repository), Some(name), None) => Ok((repository, name)),
        _ => Err(PathRefusal::WrongDepth),
    }
}

/// The names in a path, without empty parts and `.`.
#[derive(Clone)]
struct Names<'a>(&'a [u8]);

impl<'a> Iterator for Names<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        while !self.0.is_empty() {
            let end = self
                .0
                .iter()
                .position(|b| *b == b'/')
                .unwrap_or(self.0.len());
            let (part, rest) = self.0.split_at_checked(end)?;
            self.0 = rest.get(1..).unwrap_or_default();
            if !matches!(part, b"" | b".") {
                return Some(part);
            }
        }
        None
    }
}

#[cfg(kani)]
#[path = "proofs/worktree_path_guard.rs"]
mod proofs;
