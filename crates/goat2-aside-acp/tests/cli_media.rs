//! Images and videos of a turn over a fake Aside CLI.
#![cfg(unix)]

mod support;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use goat2_aside_acp::config::AsideAcpConfig;
use goat2_engine_api::tool_media::image_block;
use serde_json::{Value, json};
use support::{TestClient, cli_config, write_cli};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfirst";
const GIF: &[u8] = b"GIF89asecond";

/// Keeps the prompt it got and a copy of every attached file, then runs <dir>/work.sh.
const FAKE_CLI: &str = r#"#!/bin/sh
[ "$2" = inspect ] && exit 1
dir=$(dirname "$0")
case "$1" in usage|--version) echo '{}'; exit 0 ;; esac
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
        let bin = write_cli(dir.path(), FAKE_CLI);
        let mut client = TestClient::start(AsideAcpConfig {
            account: Some("u3".to_owned()),
            aside_home: Some(dir.path().join("home")),
            ..cli_config(dir.path(), bin)
        });
        let session = client.new_session().await;
        Self {
            client,
            session,
            dir,
        }
    }

    fn artifacts(&self) -> PathBuf {
        self.folder("artifacts")
    }

    /// A folder of the session, named as Aside names it.
    fn folder(&self, name: &str) -> PathBuf {
        let sessions = self.dir.path().join("home/u/3/sessions");
        let path = sessions.join("2026-12-31_ses_media-1").join(name);
        std::fs::create_dir_all(&path).expect("folder");
        path.canonicalize().expect("folder")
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

    /// The updates of a turn in which the CLI runs this script.
    async fn work(&mut self, script: &str) -> Vec<Value> {
        write(self.dir.path(), "work.sh", script.as_bytes());
        self.prompt(json!([{ "type": "text", "text": "go" }])).await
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
    let updates = run.work(&script).await;
    let new = json!({ "type": "content", "content": image_block("image/gif", GIF) });
    assert_eq!(shown(&updates), vec![new; 8]);
    run.client.shutdown().await;
}

#[tokio::test]
async fn new_and_changed_artifacts_of_the_session_are_shown() {
    let mut run = Run::start().await;
    let artifacts = run.artifacts();
    let work = |script: &str| format!("cd '{}'\n{script}", artifacts.display());
    let updates = run
        .work(&work("printf '\\211PNG\\r\\n\\032\\nfirst' > a.png"))
        .await;
    let first = json!({ "type": "content", "content": image_block("image/png", PNG) });
    assert_eq!(shown(&updates), [first]);

    let updates = run.work(&work("true")).await;
    assert_eq!(shown(&updates), Vec::<Value>::new(), "nothing new");

    let updates = run
        .work(&work(
            "printf 'GIF89asecond' > a.png; printf film > clip.mp4; printf x > notes.txt",
        ))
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
    let png = "printf '\\211PNG\\r\\n\\032\\nfirst'";
    let secret = outside.join("secret.png");
    let script = format!(
        "cd '{}'; ln -s '{1}' link.png; ln -s '{1}' film.mp4; ln '{1}' hard.png
         printf password > text.png; mkdir folder.png; {png} > good.png",
        artifacts.display(),
        secret.display()
    );
    let updates = run.work(&script).await;
    let good = json!({ "type": "content", "content": image_block("image/png", PNG) });
    assert_eq!(shown(&updates), [good]);

    // The folder itself is a link out of the session.
    std::fs::rename(&artifacts, artifacts.with_file_name("old")).expect("rename");
    symlink(&outside, &artifacts).expect("link");
    let script = format!("{png} > '{}/new.png'", outside.display());
    let updates = run.work(&script).await;
    assert!(outside.join("new.png").exists());
    assert_eq!(shown(&updates), Vec::<Value>::new());
    run.client.shutdown().await;
}

#[tokio::test]
async fn only_new_images_the_repl_displayed_in_this_session_are_shown() {
    let mut run = Run::start().await;
    let internal = run.folder(".internal");
    let outside = run.dir.path().join("repl-display-new.png");
    let outside = outside.to_str().expect("path");
    for old in ["old", "secret"] {
        write(&internal, &format!("repl-display-{old}.png"), PNG);
    }
    let png = "printf '\\211PNG\\r\\n\\032\\nfirst' >";
    let no_image = "sleep 0.2; printf password >";
    for (tool, path, make, images) in [
        ("repl", "repl-display-new.png", png, 1),
        ("bash", "repl-display-new.png", png, 0),
        ("repl", "saved-by-the-agent.png", png, 0),
        ("repl", outside, png, 0),
        ("repl", "../.internal/repl-display-new.png", png, 0),
        ("repl", "repl-display-link.png", "ln -s \"$secret\"", 0),
        ("repl", "repl-display-hard.png", "ln \"$secret\"", 0),
        ("repl", "repl-display-text.png", no_image, 0),
        ("repl", "repl-display-old.png", ": ", 0),
    ] {
        let path = internal.join(path).display().to_string();
        let script = format!(
            "secret='{}/repl-display-secret.png'\n{make} '{path}'\ncat >&2 <<'E'\n\n{tool}(code: 'x') [t_1]\n
 > Displayed image saved to: {path} [image/png]\n[image of a cat]\n[image image/png 0 bytes]\nE",
            internal.display()
        );
        let content = shown(&run.work(&script).await);
        assert_eq!(content.len(), 1 + images, "{tool} {path}");
        let text = content[0]["content"]["text"].as_str().expect("text");
        assert_eq!(text.ends_with("0 bytes]"), tool == "bash", "{text}");
        if images == 1 {
            assert_eq!(text, "repl-display-new.png\n[image of a cat]");
            assert_eq!(content[1]["content"], image_block("image/png", PNG));
        }
    }
    run.client.shutdown().await;
}

#[tokio::test]
async fn a_file_read_as_an_image_is_named_as_read_unless_it_changed() {
    let mut run = Run::start().await;
    write(run.dir.path(), "photo.png", PNG);
    let photo = run.dir.path().join("photo.png").display().to_string();
    for (between, result, kind) in [
        (": ", "Read image file [image/png]", json!("read")),
        (": ", "text", Value::Null),
        ("printf x >>", "Read image file [image/png]", Value::Null),
    ] {
        let script = format!(
            "sleep 0.1; printf '\\n%s\\n' \"read_file(path: '{photo}') [t_1]\" >&2
             sleep 0.1; {between} '{photo}'; printf '\\n > {result}\\n' | cat >&2"
        );
        let updates = run.work(&script).await;
        let ended = updates.iter().find(|u| u["status"] == "completed");
        assert_eq!(ended.expect("result")["kind"], kind, "{between} {result}");
    }
    run.client.shutdown().await;
}
