//! Images and videos of a turn over a fake Aside CLI.
#![cfg(unix)]

mod support;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use goat2_aside_acp::config::AsideAcpConfig;
use goat2_engine_api::tool_media::image_block;
use serde_json::{Value, json};
use support::TestClient;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfirst";
const GIF: &[u8] = b"GIF89asecond";

/// Keeps the prompt it got and a copy of every attached file, then runs <dir>/work.sh.
const FAKE_CLI: &str = r#"#!/bin/sh
dir=$(dirname "$0")
[ "$1" = usage ] && { echo '{}'; exit 0; }
for prompt; do :; done
printf '%s' "$prompt" > "$dir/prompt"
printf '%s\n' "$prompt" | sed -n 's/^\[Attached image .* is saved at: \(.*\)\]$/\1/p' > "$dir/paths"
while read -r path; do
  cp "$path" "$dir/copy"
  ls -l "$path" | cut -c1-10 > "$dir/mode"
done < "$dir/paths"
[ "$1" = exec ] && echo "created new session: ses_media-1" >&2
[ "$1" = session ] && echo "continuing existing session: ses_media-1" >&2
[ -f "$dir/work.sh" ] && . "$dir/work.sh"
printf ok
"#;

struct Run {
    client: TestClient,
    session: String,
    dir: tempfile::TempDir,
}

impl Run {
    async fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("fake-aside");
        std::fs::write(&bin, FAKE_CLI).expect("script");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let mut client = TestClient::start(AsideAcpConfig {
            aside_bin: bin,
            api_token: None,
            api_url: "https://api.aside.com".to_owned(),
            account: Some("u3".to_owned()),
            profile: None,
            host: None,
            caller_agent: "other".to_owned(),
            state_dir: dir.path().join("state"),
            models_config_path: dir.path().join("missing.toml"),
            aside_home: Some(dir.path().join("home")),
        });
        let (created, _) = client.call("session/new", json!({ "cwd": "" })).await;
        let session = created["result"]["sessionId"]
            .as_str()
            .expect("session")
            .to_owned();
        Self {
            client,
            session,
            dir,
        }
    }

    fn artifacts(&self) -> PathBuf {
        let path = self
            .dir
            .path()
            .join("home/u/3/sessions/ses_media-1/artifacts");
        std::fs::create_dir_all(&path).expect("artifacts");
        path.canonicalize().expect("artifacts")
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).expect("recorded")
    }

    async fn prompt(&mut self, blocks: Value) -> Vec<Value> {
        let params = json!({ "sessionId": self.session, "prompt": blocks });
        let (reply, notes) = self.client.call("session/prompt", params).await;
        assert_eq!(reply["result"]["stopReason"], "end_turn", "{reply}");
        notes
            .into_iter()
            .map(|note| note["params"]["update"].clone())
            .collect()
    }
}

/// The content of the one finished tool call among the updates, if there is one.
fn shown(updates: &[Value]) -> Vec<Value> {
    let of = |kind: &str| -> Vec<&Value> {
        updates
            .iter()
            .filter(|u| u["sessionUpdate"] == kind)
            .collect()
    };
    let (calls, results) = (of("tool_call"), of("tool_call_update"));
    assert_eq!(calls.len(), results.len());
    assert!(calls.len() <= 1, "{calls:?}");
    let Some(result) = results.first() else {
        return Vec::new();
    };
    assert_eq!(result["toolCallId"], calls[0]["toolCallId"]);
    assert_eq!(result["status"], "completed");
    result["content"].as_array().expect("content").clone()
}

fn write(folder: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(folder.join(name), bytes).expect("write");
}

#[tokio::test]
async fn notes_of_saved_attachments_reach_the_cli_as_they_are() {
    let mut run = Run::start().await;
    let saved = run.dir.path().join("photo.png");
    std::fs::write(&saved, PNG).expect("photo");
    let image = format!(
        "[Attached image \"photo.png\" is saved at: {}]",
        saved.display()
    );
    let video = "[Attached file \"clip.mp4\" is saved at: /data/clip.mp4]";

    let words = format!("Compare\n\n{image}\n\n{video}");
    run.prompt(json!([{ "type": "text", "text": words }, image_block("image/png", PNG)]))
        .await;
    assert_eq!(run.read("prompt"), words);

    // Without words of the person, Aside is asked to look at the files.
    for note in [image.as_str(), video] {
        run.prompt(json!([{ "type": "text", "text": note }])).await;
        let prompt = run.read("prompt");
        let ask = prompt.strip_prefix(note).expect("the note comes first");
        assert!(ask.contains("attached"), "{prompt}");
    }
    run.client.shutdown().await;
}

#[tokio::test]
async fn an_image_without_a_saved_file_is_lent_to_the_cli_for_the_turn() {
    let mut run = Run::start().await;
    run.prompt(json!([image_block("image/png", PNG)])).await;
    let path = run.read("paths").trim().to_owned();
    assert!(path.ends_with(".png"), "{path}");
    assert_eq!(
        std::fs::read(run.dir.path().join("copy")).expect("copy"),
        PNG
    );
    assert_eq!(run.read("mode").trim(), "-rw-------");
    let folder = Path::new(&path).parent().expect("folder");
    assert!(!folder.exists(), "removed with the turn");

    // A saved file of the same size is not that image.
    let other = run.dir.path().join("other.png");
    std::fs::write(&other, b"\x89PNG\r\n\x1a\nother").expect("other");
    let note = format!(
        "[Attached image \"other.png\" is saved at: {}]",
        other.display()
    );
    let words = json!({ "type": "text", "text": note });
    run.prompt(json!([words, image_block("image/png", PNG)]))
        .await;
    assert_eq!(run.read("paths").lines().count(), 2);
    let copy = std::fs::read(run.dir.path().join("copy")).expect("copy");
    assert_eq!(copy, PNG);
    run.client.shutdown().await;
}

#[tokio::test]
async fn a_new_artifact_is_found_among_thousands_of_old_ones() {
    let mut run = Run::start().await;
    let artifacts = run.artifacts();
    run.prompt(json!([{ "type": "text", "text": "start" }]))
        .await;
    for number in 0..12_000 {
        write(&artifacts, &format!("{number}.png"), PNG);
    }
    let script = format!(
        "for n in 1 2 3 4 5 6 7 8; do printf 'GIF89asecond' > '{}'/new$n.gif; done",
        artifacts.display()
    );
    std::fs::write(run.dir.path().join("work.sh"), script).expect("work");
    let updates = run
        .prompt(json!([{ "type": "text", "text": "draw" }]))
        .await;
    let new = json!({ "type": "content", "content": image_block("image/gif", GIF) });
    assert_eq!(shown(&updates), vec![new; 8]);
    run.client.shutdown().await;
}

#[tokio::test]
async fn new_and_changed_artifacts_of_the_session_are_shown() {
    let mut run = Run::start().await;
    let artifacts = run.artifacts();
    let work_file = run.dir.path().join("work.sh");
    let work = |script: &str| {
        let script = format!("cd '{}'\n{script}", artifacts.display());
        std::fs::write(&work_file, script).expect("work");
    };
    work("printf '\\211PNG\\r\\n\\032\\nfirst' > a.png");
    let updates = run
        .prompt(json!([{ "type": "text", "text": "draw" }]))
        .await;
    let first = json!({ "type": "content", "content": image_block("image/png", PNG) });
    assert_eq!(shown(&updates), [first]);

    work("true");
    let updates = run
        .prompt(json!([{ "type": "text", "text": "rest" }]))
        .await;
    assert_eq!(shown(&updates), Vec::<Value>::new(), "nothing new");

    work("printf 'GIF89asecond' > a.png; printf film > clip.mp4; printf x > notes.txt");
    let updates = run
        .prompt(json!([{ "type": "text", "text": "again" }]))
        .await;
    let content = shown(&updates);
    assert_eq!(content.len(), 2, "{content:?}");
    let line = content[0]["content"]["text"].as_str().expect("path line");
    assert!(line.contains(&*artifacts.join("clip.mp4").to_string_lossy()));
    assert_eq!(content[1]["content"], image_block("image/gif", GIF));
    run.client.shutdown().await;
}

#[tokio::test]
async fn links_and_files_that_are_no_images_are_not_shown() {
    let mut run = Run::start().await;
    let artifacts = run.artifacts();
    let outside = run.dir.path().join("outside");
    std::fs::create_dir(&outside).expect("outside");
    write(&outside, "secret.png", PNG);
    let work = |folder: &Path, script: &str| {
        let script = format!("cd '{}'\n{script}", folder.display());
        std::fs::write(outside.with_file_name("work.sh"), script).expect("work");
    };
    let png = "printf '\\211PNG\\r\\n\\032\\nfirst'";
    let secret = outside.join("secret.png");
    work(
        &artifacts,
        &format!(
            "ln -s '{0}' link.png; ln -s '{0}' film.mp4; ln '{0}' hard.png
             printf password > text.png; mkdir folder.png; {png} > good.png",
            secret.display()
        ),
    );
    let updates = run.prompt(json!([{ "type": "text", "text": "go" }])).await;
    let good = json!({ "type": "content", "content": image_block("image/png", PNG) });
    assert_eq!(shown(&updates), [good]);

    // The folder itself is a link out of the session.
    std::fs::rename(&artifacts, artifacts.with_file_name("old")).expect("rename");
    symlink(&outside, &artifacts).expect("link");
    work(&outside, &format!("{png} > new.png"));
    let updates = run.prompt(json!([{ "type": "text", "text": "go" }])).await;
    assert!(outside.join("new.png").exists());
    assert_eq!(shown(&updates), Vec::<Value>::new());
    run.client.shutdown().await;
}
