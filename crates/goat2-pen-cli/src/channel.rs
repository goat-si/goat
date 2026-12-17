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
