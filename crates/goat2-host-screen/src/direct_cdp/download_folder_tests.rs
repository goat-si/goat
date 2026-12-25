use super::*;

#[cfg(unix)]
struct Places {
    root: tempfile::TempDir,
    tab: TabFolder,
    from: PathBuf,
    closed: PathBuf,
}

#[cfg(unix)]
impl Places {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (from, closed) = (root.path().join("finished"), root.path().join("closed"));
        std::fs::write(&from, "from the page").unwrap();
        std::fs::create_dir(&closed).unwrap();
        std::fs::write(closed.join("settings.json"), "the person's").unwrap();
        let tab = TabFolder::create().unwrap();
        Self {
            root,
            tab,
            from,
            closed,
        }
    }

    /// What a fenced agent can do with a folder it may write to.
    fn replace_with_a_link(&self, folder: &Path) {
        std::fs::rename(folder, self.root.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(&self.closed, folder).unwrap();
    }

    fn nothing_changed(&self) {
        let names: Vec<_> = std::fs::read_dir(&self.closed)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["settings.json"]);
        let text = std::fs::read_to_string(self.closed.join("settings.json")).unwrap();
        assert_eq!(text, "the person's");
    }
}

/// Agents may write to a tab's folder. A link they put in its place must not lead GOAT into a folder that is closed to them.
#[cfg(unix)]
#[test]
fn a_link_in_the_place_of_the_tabs_folder_is_not_followed() {
    let places = Places::new();
    places.replace_with_a_link(places.tab.path());
    let _ = places.tab.take(&places.from, "d1", "settings.json");
    places.nothing_changed();
    let path = places.tab.path().to_path_buf();
    let Places {
        root, tab, closed, ..
    } = places;
    drop(tab);
    assert!(path.symlink_metadata().is_err(), "the link is gone");
    assert!(closed.join("settings.json").exists(), "its target is not");
    drop(root);
}

#[cfg(unix)]
#[test]
fn a_link_in_the_place_of_a_downloads_folder_is_not_followed() {
    let places = Places::new();
    places.tab.take(&places.from, "d1", "secret.json").unwrap();
    places.replace_with_a_link(&places.tab.path().join("d1"));
    let renamed = places.tab.rename("d1", "settings.json", "download.json");
    assert!(renamed.is_err());
    places.nothing_changed();
}

#[cfg(unix)]
#[test]
fn a_copy_to_another_disk_follows_no_link_either() {
    let places = Places::new();
    let folder = tempfile::tempdir().unwrap();
    let dir = std::fs::File::open(folder.path()).unwrap();
    at::copy(&places.from, &dir, "a.json").unwrap();
    let text = std::fs::read_to_string(folder.path().join("a.json")).unwrap();
    assert_eq!(text, "from the page");
    let link = folder.path().join("b.json");
    std::os::unix::fs::symlink(places.closed.join("settings.json"), link).unwrap();
    assert!(at::copy(&places.from, &dir, "b.json").is_err());
    for name in ["", ".", "..", "../a", "a/b"] {
        assert!(at::copy(&places.from, &dir, name).is_err(), "{name:?}");
    }
    places.nothing_changed();
}
