use super::*;
use std::collections::BTreeMap;

/// A launch that names every variable the catalog path reads, empty unless given, so the host's own environment never
/// decides a case (an empty launch value hides the inherited one).
fn spec(binary: Option<PathBuf>, pairs: &[(&str, &str)]) -> LaunchSpec {
    let mut env: BTreeMap<String, String> = [
        "XDG_CACHE_HOME",
        "HOME",
        "USERPROFILE",
        "OPENCODE_MODELS_PATH",
        "OPENCODE_MODELS_URL",
        "OPENCODE_DISABLE_MODELS_FETCH",
    ]
    .into_iter()
    .map(|key| (key.to_owned(), String::new()))
    .collect();
    for (key, value) in pairs {
        env.insert((*key).to_owned(), (*value).to_owned());
    }
    LaunchSpec {
        binary,
        args: vec![],
        env,
    }
}

#[test]
fn the_catalog_lives_in_opencodes_cache_folder_unless_the_launch_chose_its_own() {
    assert_eq!(
        catalog_file(Some(&spec(
            None,
            &[("XDG_CACHE_HOME", "/x/cache"), ("HOME", "/home/a")]
        ))),
        Some(
            PathBuf::from("/x/cache")
                .join("opencode")
                .join("models.json")
        )
    );
    assert_eq!(
        catalog_file(Some(&spec(None, &[("HOME", "/home/a")]))),
        Some(
            PathBuf::from("/home/a")
                .join(".cache")
                .join("opencode")
                .join("models.json")
        )
    );
    assert_eq!(
        catalog_file(Some(&spec(None, &[("USERPROFILE", "C:/Users/a")]))),
        Some(
            PathBuf::from("C:/Users/a")
                .join(".cache")
                .join("opencode")
                .join("models.json")
        )
    );
    for key in [
        "OPENCODE_MODELS_PATH",
        "OPENCODE_MODELS_URL",
        "OPENCODE_DISABLE_MODELS_FETCH",
    ] {
        assert_eq!(
            catalog_file(Some(&spec(
                None,
                &[("XDG_CACHE_HOME", "/x/cache"), (key, "1")]
            ))),
            None,
            "{key}"
        );
    }
    assert_eq!(catalog_file(Some(&spec(None, &[]))), None, "no home");
}

#[test]
fn a_missing_or_day_old_catalog_needs_a_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("models.json");
    let now = SystemTime::now();
    assert!(needs_refresh(&file, now));
    std::fs::write(&file, "{}").unwrap();
    assert!(!needs_refresh(&file, now));
    let old = now - Duration::from_secs(2 * 24 * 60 * 60);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert!(needs_refresh(&file, now));
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Records each call in `$PWD/calls.txt`; `models --refresh` writes the catalog as OpenCode does, or (OFFLINE set)
    /// exits without one, as OpenCode does when models.dev does not answer.
    const FAKE: &str = r#"#!/bin/sh
echo "$*" >> "$PWD/calls.txt"
if [ "$1" = models ]; then
  if [ -n "$OFFLINE" ]; then exit 0; fi
  mkdir -p "$XDG_CACHE_HOME/opencode" && printf '{}' > "$XDG_CACHE_HOME/opencode/models.json"
fi
"#;

    /// The fake exits at once; the bound only caps a run that goes wrong (these tests never test it).
    const NO_DEADLINE: Duration = Duration::from_secs(60);

    fn fake(dir: &Path) -> PathBuf {
        let path = dir.join("opencode");
        std::fs::write(&path, FAKE).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn calls(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("calls.txt"))
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn refreshes_a_missing_catalog_and_leaves_a_fresh_one_alone() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let launch = spec(
            Some(fake(dir.path())),
            &[("XDG_CACHE_HOME", &cache.display().to_string())],
        );
        refresh_if_stale(Some(&launch), dir.path(), NO_DEADLINE).await;
        assert_eq!(calls(dir.path()), ["models --refresh"]);
        assert!(cache.join("opencode/models.json").is_file());
        refresh_if_stale(Some(&launch), dir.path(), NO_DEADLINE).await;
        assert_eq!(
            calls(dir.path()),
            ["models --refresh"],
            "a fresh catalog is not fetched again"
        );
    }

    #[tokio::test]
    async fn a_launch_with_its_own_catalog_or_no_fetching_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache").display().to_string();
        for key in [
            "OPENCODE_MODELS_PATH",
            "OPENCODE_MODELS_URL",
            "OPENCODE_DISABLE_MODELS_FETCH",
        ] {
            let launch = spec(
                Some(fake(dir.path())),
                &[("XDG_CACHE_HOME", &cache), (key, "1")],
            );
            refresh_if_stale(Some(&launch), dir.path(), NO_DEADLINE).await;
        }
        assert!(calls(dir.path()).is_empty());
    }

    /// models.dev unreachable: `models --refresh` ends without a catalog, and the next probes do not wait on it again.
    #[tokio::test]
    async fn a_refresh_that_leaves_no_catalog_is_not_retried_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache").display().to_string();
        let launch = spec(
            Some(fake(dir.path())),
            &[("XDG_CACHE_HOME", &cache), ("OFFLINE", "1")],
        );
        refresh_if_stale(Some(&launch), dir.path(), NO_DEADLINE).await;
        refresh_if_stale(Some(&launch), dir.path(), NO_DEADLINE).await;
        assert_eq!(calls(dir.path()), ["models --refresh"]);
    }
}
