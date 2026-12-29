//! What a skill scan may read: the home folder the agent gets, and the workspaces the host trusts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

type Trusts = dyn Fn(&Path) -> bool + Send + Sync;

/// Asks the host whether a folder belongs to a workspace the person trusts. The host owns that policy, so
/// it hands this in. Without it no workspace is trusted.
#[derive(Clone, Default)]
pub struct WorkspaceTrust(Option<Arc<Trusts>>);

impl WorkspaceTrust {
    pub fn new(trusts: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(trusts)))
    }

    /// Whether skills of the workspace at `path` may be listed.
    pub fn trusts(&self, path: &Path) -> bool {
        self.0.as_ref().is_some_and(|trusts| trusts(path))
    }

    /// Whether the host said that `path` lies in a workspace the person does not trust. For the person's
    /// own skills, which can be links into such a workspace.
    pub fn refuses(&self, path: &Path) -> bool {
        self.0.as_ref().is_some_and(|trusts| !trusts(path))
    }

    /// The same trust for a scan of `cwd` by an agent with this home. Where `cwd` is not trusted, everything
    /// below it is refused too, also when the host said nothing.
    pub(crate) fn for_scan(&self, cwd: &Path, home: &Path) -> Self {
        let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let folder: PathBuf = real(cwd);
        if (self.trusts(cwd) && self.trusts(&folder)) || folder == real(home) {
            return self.clone();
        }
        let (host, named) = (self.clone(), cwd.to_owned());
        Self::new(move |path| {
            !host.refuses(path) && !path.starts_with(&named) && !real(path).starts_with(&folder)
        })
    }
}

impl std::fmt::Debug for WorkspaceTrust {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("WorkspaceTrust")
            .field(&self.0.is_some())
            .finish()
    }
}

/// Reads `name` from `launch_env` (last entry wins; case-insensitive on Windows), falling back
/// to the host process environment.
pub(crate) fn launch_env_var(launch_env: &[(String, String)], name: &str) -> Option<String> {
    launch_env_var_with(launch_env, name, cfg!(windows), |key| {
        std::env::var(key).ok()
    })
}

fn launch_env_var_with(
    launch_env: &[(String, String)],
    name: &str,
    windows: bool,
    host: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    launch_env
        .iter()
        .rev()
        .find(|(key, _)| crate::process::same_env_name(key.as_ref(), name, windows))
        .map(|(_, value)| value.clone())
        .or_else(|| host(name))
}

/// The home folder of an agent launched with `launch_env` over the host's own environment.
pub(crate) fn launch_home(launch_env: &BTreeMap<String, String>) -> Option<String> {
    home_from(launch_env, |name| std::env::var(name).ok())
}

/// `HOME`, else `USERPROFILE` (Windows sets only that one). An instance that blanks `HOME` has no home.
fn home_from(
    launch_env: &BTreeMap<String, String>,
    host: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let launched = |name: &str| {
        launch_env
            .iter()
            .find(|(key, _)| crate::process::same_env_name(key.as_ref(), name, cfg!(windows)))
            .map(|(_, value)| value.clone())
    };
    let named = |home: &String| !home.trim().is_empty();
    if let Some(home) = launched("HOME") {
        return Some(home).filter(named);
    }
    host("HOME")
        .filter(named)
        .or_else(|| launched("USERPROFILE").or_else(|| host("USERPROFILE")))
        .filter(named)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_is_the_profile_folder_where_only_that_is_set() {
        let none = BTreeMap::new();
        let env = |name: &str, value: &str| BTreeMap::from([(name.to_owned(), value.to_owned())]);
        let windows = |name: &str| (name == "USERPROFILE").then(|| r"C:\Users\me".to_owned());
        let unix = |name: &str| (name == "HOME").then(|| "/home/me".to_owned());
        assert_eq!(home_from(&none, windows).as_deref(), Some(r"C:\Users\me"));
        assert_eq!(home_from(&none, unix).as_deref(), Some("/home/me"));
        assert_eq!(
            home_from(&env("USERPROFILE", r"D:\two"), windows).as_deref(),
            Some(r"D:\two")
        );
        assert_eq!(
            home_from(&env("HOME", "/other"), windows).as_deref(),
            Some("/other")
        );
        assert_eq!(home_from(&env("HOME", " "), windows), None);
        assert_eq!(home_from(&none, |_| None), None);
    }

    #[test]
    fn launch_env_var_respects_case_rules_last_entry_and_host_fallback() {
        let env = vec![
            ("UserProfile".to_owned(), r"C:\Users\first".to_owned()),
            ("userprofile".to_owned(), r"C:\Users\last".to_owned()),
            ("grok_home".to_owned(), r"C:\Grok".to_owned()),
        ];
        let host = |name: &str| (name == "HOME").then(|| "/host/home".to_owned());

        // Windows: case-insensitive, last entry wins, falls back to host when absent.
        assert_eq!(
            launch_env_var_with(&env, "USERPROFILE", true, host).as_deref(),
            Some(r"C:\Users\last")
        );
        assert_eq!(
            launch_env_var_with(&env, "GROK_HOME", true, host).as_deref(),
            Some(r"C:\Grok")
        );
        assert_eq!(
            launch_env_var_with(&env, "HOME", true, host).as_deref(),
            Some("/host/home")
        );

        // Unix: case-sensitive, so lowercase keys do not match uppercase lookup.
        assert_eq!(launch_env_var_with(&env, "USERPROFILE", false, host), None);
        assert_eq!(launch_env_var_with(&env, "GROK_HOME", false, host), None);
        assert_eq!(
            launch_env_var_with(&env, "grok_home", false, host).as_deref(),
            Some(r"C:\Grok")
        );
    }

    #[test]
    fn no_workspace_is_trusted_until_the_host_says_so() {
        let work = Path::new("/work");
        let unasked = WorkspaceTrust::default();
        assert!(!unasked.trusts(work) && !unasked.refuses(work));
        let asked = WorkspaceTrust::new(|path| path == Path::new("/work"));
        assert!(asked.trusts(work) && !asked.refuses(work));
        assert!(!asked.trusts(Path::new("/other")) && asked.refuses(Path::new("/other")));
    }
}
