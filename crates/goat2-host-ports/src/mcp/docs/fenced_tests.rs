//! The docs of a caller behind the Vault fence. The canary stands for a secret.

use std::os::unix::fs::symlink;
use std::path::PathBuf;

use goat2_engine_api::vault_fence::FolderList;
use goat2_host_kit::fenced_files::FencedCaller;
use serde_json::{Value, json};

use super::{read_doc_for, search_docs_for};
use crate::api::SurfaceResult;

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
}

fn read(home: &Home, folder: &str, path: Option<&str>, fenced: bool) -> Value {
    let caller = FencedCaller::hiding(home.folders());
    let args = serde_json::from_value(json!({"path": path, "maxLines": 500})).unwrap();
    let root = home.path.join(folder);
    answer(read_doc_for(
        args,
        Some(&root),
        None,
        fenced.then_some(&caller),
    ))
}

fn search(home: &Home, folder: &str, fenced: bool) -> Value {
    let caller = FencedCaller::hiding(home.folders());
    let args = json!({"query": CANARY, "scope": "workspace"});
    let args = serde_json::from_value(args).unwrap();
    let root = home.path.join(folder);
    answer(search_docs_for(
        args,
        Some(&root),
        None,
        fenced.then_some(&caller),
    ))
}

fn answer(result: SurfaceResult) -> Value {
    serde_json::to_value(result).unwrap()
}

#[test]
fn docs_that_lead_to_a_hidden_folder_are_refused() {
    let home = Home::new();
    home.put(".goat2-release/docs/page.md", format!("# Page\n{CANARY}"));
    home.put("ws/.keep", "");
    symlink(home.path.join(".goat2-release"), home.path.join("ws/data")).unwrap();
    // The data folder as the work folder, by name and by link.
    for folder in [".goat2-release", "ws/data"] {
        for (open, fenced) in [
            (
                read(&home, folder, Some("docs/page.md"), false),
                read(&home, folder, Some("docs/page.md"), true),
            ),
            (search(&home, folder, false), search(&home, folder, true)),
        ] {
            assert!(open.to_string().contains(CANARY), "{open}");
            assert_eq!(fenced["error"]["reason"], "vault_fence", "{fenced}");
            assert!(!fenced.to_string().contains(CANARY));
        }
        let list = read(&home, folder, None, true);
        assert_eq!(list["error"]["reason"], "vault_fence", "{list}");
    }
}

#[test]
fn a_hidden_folder_below_the_docs_is_left_out() {
    let home = Home::new();
    home.put("ws/docs/own.md", format!("# Own\n{CANARY}"));
    home.put("ws/docs/channel/page.md", format!("# Page\n{CANARY}"));
    let mut folders = home.folders();
    folders.private.push(home.path.join("ws/docs/channel"));
    let caller = FencedCaller::hiding(folders);
    let root = home.path.join("ws");
    let args = || serde_json::from_value(json!({"query": CANARY, "scope": "workspace"})).unwrap();
    let open = answer(search_docs_for(args(), Some(&root), None, None));
    assert!(open.to_string().contains("docs/channel/page.md"), "{open}");
    let fenced = answer(search_docs_for(args(), Some(&root), None, Some(&caller)));
    assert!(fenced.to_string().contains("docs/own.md"), "{fenced}");
    assert!(!fenced.to_string().contains("channel"), "{fenced}");
    for page in ["docs/channel/page.md", "docs/channel/none.md"] {
        let args = serde_json::from_value(json!({"path": page})).unwrap();
        let refused = answer(read_doc_for(args, Some(&root), None, Some(&caller)));
        assert_eq!(refused["error"]["reason"], "vault_fence", "{refused}");
    }
}

#[test]
fn ordinary_docs_are_the_same_for_everybody() {
    let home = Home::new();
    home.put("ws/docs/a/page.md", format!("# Page\n{CANARY}"));
    home.put("ws/docs/b.md", "# B\ntext");
    home.put("ws/docs/.hidden.md", CANARY);
    symlink("b.md", home.path.join("ws/docs/link.md")).unwrap();
    symlink("ws/docs", home.path.join("docs")).unwrap();
    for folder in ["ws", ""] {
        assert_eq!(search(&home, folder, true), search(&home, folder, false));
        for page in [
            None,
            Some("docs/a/page.md"),
            Some("docs/b.md"),
            Some("docs/link.md"),
            Some("docs/none.md"),
        ] {
            assert_eq!(
                read(&home, folder, page, true),
                read(&home, folder, page, false),
                "{page:?}"
            );
        }
    }
}
