//! The canary stands for a secret. Every test looks at the same folder without the fence as well, where it shows up.

use std::os::unix::fs::symlink;
use std::path::PathBuf;

use goat2_contracts::ProjectText;
use goat2_contracts::project_search::{ProjectSearchContentsInput, ProjectSearchEntriesInput};
use goat2_engine_api::vault_fence::FolderList;
use goat2_host_kit::fenced_files::{FencedFiles, FencedFolder};

use super::super::FilesService;

const CANARY: &str = "canary-secret";

/// A made-up home with a work folder, GOAT's data folder and one of another release channel.
struct Home {
    _temp: tempfile::TempDir,
    path: PathBuf,
}

impl Home {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("home");
        for folder in ["ws", ".goat2/keys", ".goat2-release"] {
            std::fs::create_dir_all(path.join(folder)).unwrap();
        }
        std::fs::write(path.join(".zshrc"), "start").unwrap();
        Self { _temp: temp, path }
    }

    fn put(&self, relative: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn folders(&self) -> FolderList {
        FolderList {
            private: [".goat2", ".goat2-release"]
                .map(|name| self.path.join(name))
                .into(),
            read_only: vec![self.path.join(".zshrc")],
            ..FolderList::default()
        }
    }

    fn work(&self, relative: &str) -> FencedFolder {
        let files = FencedFiles::new(self.folders()).unwrap();
        files.work_folder(&self.path.join(relative)).unwrap()
    }
}

/// The home itself is the work folder, with the canary in both data folders and links that lead to them.
fn open_home() -> Home {
    let home = Home::new();
    home.put("ws/src/note.txt", "note");
    home.put("ws/.gitignore", "skipped.txt");
    home.put("ws/skipped.txt", "note");
    home.put(".goat2/keys/vault.json", CANARY);
    home.put(".goat2-release/vault.json", CANARY);
    symlink("src/note.txt", home.path.join("ws/link")).unwrap();
    symlink(home.path.join(".goat2-release"), home.path.join("ws/data")).unwrap();
    symlink(
        home.path.join(".goat2-release/vault.json"),
        home.path.join("ws/vault"),
    )
    .unwrap();
    home
}

fn paths(listing: goat2_contracts::WorkspaceListing) -> Vec<String> {
    listing
        .entries
        .into_iter()
        .map(|entry| entry.path)
        .collect()
}

fn names(home: &Home, query: &str) -> ProjectSearchEntriesInput {
    ProjectSearchEntriesInput {
        cwd: ProjectText::parse(home.path.to_str().unwrap()).unwrap(),
        query: query.into(),
        limit: 50,
        kind: None,
        image_only: None,
    }
}

#[test]
fn a_listing_leaves_out_what_is_hidden() {
    let home = open_home();
    let service = FilesService::shared();
    let cwd = home.path.to_str().unwrap();
    let work = home.work("");
    assert_eq!(
        paths(service.list(cwd, "").unwrap()),
        [".goat2", ".goat2-release", ".zshrc", "ws"]
    );
    assert_eq!(
        paths(service.list_fenced(&work, "").unwrap()),
        [".zshrc", "ws"]
    );
    let all = [
        "ws/.gitignore",
        "ws/data",
        "ws/link",
        "ws/skipped.txt",
        "ws/src",
        "ws/vault",
    ];
    assert_eq!(paths(service.list(cwd, "ws").unwrap()), all);
    let shown = ["ws/.gitignore", "ws/link", "ws/skipped.txt", "ws/src"];
    assert_eq!(paths(service.list_fenced(&work, "ws").unwrap()), shown);
    for hidden in [".goat2", ".goat2/keys", ".goat2-release", "ws/data"] {
        assert!(service.list(cwd, hidden).is_ok(), "{hidden}");
        assert!(service.list_fenced(&work, hidden).is_err(), "{hidden}");
    }
}

/// Where nothing is hidden, the fence changes nothing about a listing.
#[test]
fn a_listing_of_a_plain_folder_is_the_same_for_everybody() {
    let home = Home::new();
    home.put("ws/a/b.txt", "b");
    home.put("ws/.env", "x");
    symlink("a", home.path.join("ws/to-a")).unwrap();
    symlink("..", home.path.join("ws/a/up")).unwrap();
    symlink("gone", home.path.join("ws/broken")).unwrap();
    symlink("/etc", home.path.join("ws/outside")).unwrap();
    std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(home.path.join("ws"))
        .status()
        .unwrap();
    home.put("ws/.gitignore", "*.log");
    home.put("ws/build.log", "log");
    let service = FilesService::shared();
    let work = home.work("ws");
    for folder in ["", "a", "./a", "to-a"] {
        assert_eq!(
            service.list_fenced(&work, folder).unwrap(),
            service.list(work.path().to_str().unwrap(), folder).unwrap(),
            "{folder}"
        );
    }
}

#[test]
fn a_search_finds_nothing_hidden_by_name_or_by_content() {
    let home = open_home();
    home.put("ws/src/own.txt", format!("{CANARY} of my own"));
    let service = FilesService::shared();
    let work = home.work("");
    let found = |fenced: bool| {
        let input = names(&home, "vault");
        let found = match fenced {
            true => service.search_entries_fenced(&input, &work),
            false => service.search_entries(&input),
        };
        let found = found.unwrap().entries.into_iter();
        let mut found: Vec<String> = found.map(|entry| entry.path.as_str().into()).collect();
        found.sort();
        found
    };
    assert!(found(false).contains(&".goat2/keys/vault.json".to_owned()));
    assert_eq!(found(true), Vec::<String>::new());

    let input = ProjectSearchContentsInput {
        cwd: names(&home, "").cwd,
        query: CANARY.into(),
        limit: 50,
        case_sensitive: true,
        whole_word: false,
        use_regex: false,
    };
    let files = |found: goat2_contracts::project_search::ProjectSearchContentsResult| {
        let found = found.matches.into_iter();
        found
            .map(|item| item.path.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    let everything = files(service.search_contents(&input).unwrap());
    assert!(
        everything.contains(&".goat2-release/vault.json".to_owned()),
        "{everything:?}"
    );
    let fenced = files(service.search_contents_fenced(&input, &work).unwrap());
    assert_eq!(fenced, ["ws/src/own.txt"]);
}
