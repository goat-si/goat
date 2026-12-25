//! The canary stands for a secret. Without the fence every one of these files is taken in.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use goat2_engine_api::vault_fence::FolderList;
use goat2_host_kit::fenced_files::{FenceRule, FencedFiles};

use super::{HtmlRenderError, Reach, Source, preview, render, render_for};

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

const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\ncanary-secret";

fn fenced(files: &FencedFiles, source: Source) -> Result<String, HtmlRenderError> {
    let reach = Reach {
        internal: None,
        fenced: Some(files),
    };
    let shown = preview::prepare_for(source.clone(), reach, true);
    let page = render_for(source, reach);
    assert_eq!(shown.map(drop), page.clone().map(drop));
    page
}

#[test]
fn a_page_and_its_images_never_come_from_a_hidden_folder() {
    let home = Home::new();
    let files = FencedFiles::new(home.folders()).unwrap();
    let page = home.put(".goat2-release/page.html", format!("<p>{CANARY}</p>"));
    let image = home.put(".goat2/keys/shot.png", IMAGE);
    let missing = home.path.join(".goat2/keys/other.png");
    let link = home.path.join("ws/page.html");
    symlink(&page, &link).unwrap();
    let picture = home.path.join("ws/shot.png");
    symlink(&image, &picture).unwrap();
    let with = |image: &Path| Source::Html(format!("<img src=\"{}\">", image.display()));
    let path = |path: &Path| Source::Path(path.to_str().unwrap().into());

    for source in [path(&page), path(&link)] {
        assert!(render(source.clone(), None).unwrap().contains(CANARY));
        let refused = fenced(&files, source).unwrap_err();
        assert_eq!(refused, HtmlRenderError::Fence(FenceRule::DataFolder));
    }
    for source in [with(&image), with(&picture)] {
        assert!(
            render(source, None)
                .unwrap()
                .contains("data:image/png;base64,")
        );
    }
    // A missing file in a hidden folder gets the same answer.
    for source in [with(&image), with(&picture), with(&missing)] {
        let refused = fenced(&files, source).unwrap_err();
        assert_eq!(refused, HtmlRenderError::Fence(FenceRule::DataFolder));
        let text = refused.to_string();
        assert!(
            text.contains("Vault fence") && !text.contains("png"),
            "{text}"
        );
    }
}

#[test]
fn a_page_of_the_work_folder_is_the_same_for_everybody() {
    let home = Home::new();
    let files = FencedFiles::new(home.folders()).unwrap();
    let image = home.put("ws/shot.png", IMAGE);
    let page = format!("<p>mine</p><img src=\"{}\">", image.display());
    let page = home.put("ws/page.html", page);
    let source = Source::Path(page.to_str().unwrap().into());
    assert_eq!(fenced(&files, source.clone()), render(source, None));
    let gone = Source::Html(format!("<img src=\"{}/gone.png\">", home.path.display()));
    assert_eq!(
        render_for(
            gone.clone(),
            Reach {
                internal: None,
                fenced: Some(&files)
            }
        ),
        render(gone, None)
    );
}
