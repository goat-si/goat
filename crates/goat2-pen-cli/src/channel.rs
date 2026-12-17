//! Compiled-in release and Dev names and state paths.
use std::{
    env, io,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Debug)]
pub enum Channel {
    Release,
    Dev,
}
impl Channel {
    pub fn text_name(self) -> &'static str {
        match self {
            Self::Release => "goat2-pen",
            Self::Dev => "goat2-dev-pen",
        }
    }
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Release => "GOAT2_PEN_",
            Self::Dev => "GOAT2_DEV_PEN_",
        }
    }
    /// What this channel's `channel` record holds (pen/internal/state/names.go channelName).
    pub fn record(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Dev => "dev",
        }
    }

    fn product(self) -> &'static str {
        match self {
            Self::Release => ".goat2",
            Self::Dev => ".goat2-dev",
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Release => Self::Dev,
            Self::Dev => Self::Release,
        }
    }

    /// Go's channel rules of `state.OpenDir` (pen/internal/state/state.go:42-74,129-140) for a verb that writes nothing:
    /// the other channel's default folder is refused, so is a folder whose `channel` record names the other node, and a
    /// folder that holds a node (`identity.json`) but no record unless it is this channel's own default folder.
    pub fn check_home(self, home: &Path) -> Result<(), String> {
        let user = user_home();
        let default_of = |c: Channel| user.as_ref().map(|h| h.join(c.product()).join("pen"));
        if default_of(self.other()).is_some_and(|other| same_path(home, &other)) {
            return Err(format!(
                "{} is the other Pen 2 channel's default folder; this {} never uses it",
                home.display(),
                self.text_name()
            ));
        }
        match std::fs::read_to_string(home.join("channel")) {
            Ok(text) if text.trim() == self.record() => Ok(()),
            Ok(text) => Err(format!(
                "{} belongs to the {} Pen 2 node; this {} is the {} one",
                home.display(),
                text.trim(),
                self.text_name(),
                self.record()
            )),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let own_default = default_of(self).is_some_and(|d| same_path(home, &d));
                if home.join("identity.json").exists() && !own_default {
                    return Err(format!(
                        "{} holds a Pen 2 node but no channel record; if it is this {}'s node, run: echo {} > {}",
                        home.display(),
                        self.text_name(),
                        self.record(),
                        home.join("channel").display()
                    ));
                }
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn home(self) -> io::Result<PathBuf> {
        let key = format!("{}HOME", self.prefix());
        if let Some(value) = env::var_os(key).filter(|v| !v.is_empty()) {
            let p = PathBuf::from(value);
            let absolute = if p.is_absolute() {
                p
            } else {
                env::current_dir()?.join(p)
            };
            return Ok(clean(&absolute));
        }
        let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = env::var_os(key)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| io::Error::other(format!("{key} is not set")))?;
        Ok(clean(
            &PathBuf::from(home)
                .join(match self {
                    Self::Release => ".goat2",
                    Self::Dev => ".goat2-dev",
                })
                .join("pen"),
        ))
    }
}

/// The user's home folder as Go's os.UserHomeDir finds it (HOME, or USERPROFILE on Windows).
fn user_home() -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Go's samePath: both folders with symlinks resolved through the longest part that exists, compared without case on
/// macOS and Windows.
fn same_path(a: &Path, b: &Path) -> bool {
    let (a, b) = (resolved(a), resolved(b));
    if cfg!(any(target_os = "macos", windows)) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

fn resolved(path: &Path) -> PathBuf {
    let path = clean(path);
    let mut rest = Vec::new();
    let mut head = path.as_path();
    loop {
        if let Ok(real) = head.canonicalize() {
            return rest.iter().rev().fold(real, |p, part| p.join(part));
        }
        match (head.parent(), head.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                head = parent;
            }
            _ => return path,
        }
    }
}

// filepath.Clean is lexical: it does not follow symlinks.
fn clean(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            _ => result.push(part.as_os_str()),
        }
    }
    result
}
#[cfg(test)]
mod tests {
    #[test]
    fn cleans_absolute_home_without_following_links() {
        assert_eq!(
            super::clean(std::path::Path::new("/one/../two/./pen")),
            std::path::Path::new("/two/pen")
        );
    }
}
