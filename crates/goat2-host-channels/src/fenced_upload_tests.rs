//! Uploads of an agent behind the Vault fence. The canary stands for a secret.

use std::os::unix::fs::symlink;
use std::path::PathBuf;

use goat2_host_kit::fenced_files::{FenceRule, FencedCaller, FolderList};

use super::{HeldFile, take};
use crate::channel_tools::read_upload;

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

#[tokio::test]
async fn a_hidden_file_is_not_uploaded_to_discord_or_telegram() {
    let home = Home::new();
    let caller = FencedCaller::hiding(home.folders());
    let hidden = home.put(".goat2-release/notes.txt", CANARY);
    let link = home.path.join("ws/link.txt");
    symlink(&hidden, &link).unwrap();
    let missing = home.path.join(".goat2-release/other.txt");
    for path in [&hidden, &link] {
        let upload = read_upload(path.to_str().unwrap(), None).await;
        assert_eq!(upload.ok().unwrap().bytes, CANARY.as_bytes());
    }
    for path in [&hidden, &link, &missing] {
        let refused = read_upload(path.to_str().unwrap(), Some(&caller)).await;
        assert_eq!(
            refused.err().unwrap(),
            FenceRule::DataFolder.text(),
            "{path:?}"
        );
    }
    let own = home.put("ws/notes.txt", "notes");
    let own = own.to_str().unwrap();
    let fenced = read_upload(own, Some(&caller)).await.ok().unwrap();
    let open = read_upload(own, None).await.ok().unwrap();
    assert_eq!(fenced.bytes, open.bytes);
    assert_eq!(
        (fenced.filename, fenced.content_type),
        (open.filename, open.content_type)
    );
    let env = home.put("ws/.env", "x");
    symlink(&env, home.path.join("ws/plain.txt")).unwrap();
    let plain = home.path.join("ws/plain.txt");
    let refused = read_upload(plain.to_str().unwrap(), Some(&caller)).await;
    assert_eq!(refused.err().unwrap(), "Protected file.");
}

#[test]
fn an_open_file_is_taken_once_and_never_stays_behind() {
    let home = Home::new();
    let open = || std::fs::File::open(home.put("ws/a", "a")).unwrap();
    let held = HeldFile::new(open());
    let id = held.id.clone();
    assert!(take(&id).is_some() && take(&id).is_none());
    drop(held);
    let held = HeldFile::new(open());
    let id = held.id.clone();
    drop(held);
    assert!(take(&id).is_none());
}

/// Slack's sender gets the open file, so that what lies at the path by then does not matter.
#[tokio::test]
async fn a_hidden_file_is_not_uploaded_to_slack() {
    use crate::slack::tools::{SlackToolCall, SlackToolIo, run};
    use crate::slack_transport::SlackTransportError;
    use goat2_contracts::SlackToolOptIns;
    use serde_json::{Value, json};
    use std::io::Read as _;
    use std::time::Duration;

    /// Exchanges the file for a link to the hidden one, as an agent could, and then reads as the sender does.
    struct Sender(PathBuf, PathBuf);

    #[async_trait::async_trait]
    impl SlackToolIo for Sender {
        async fn request(
            &self,
            _: &str,
            params: Value,
            _: Duration,
        ) -> Result<Value, SlackTransportError> {
            let Self(path, hidden) = self;
            std::fs::rename(path, path.with_extension("kept")).unwrap();
            symlink(hidden, path).unwrap();
            let mut sent = String::new();
            let mut file = match params[super::HELD_FILE].as_str() {
                Some(id) => take(id).unwrap(),
                None => std::fs::File::open(params["path"].as_str().unwrap()).unwrap(),
            };
            file.read_to_string(&mut sent).unwrap();
            std::fs::remove_file(path).unwrap();
            std::fs::rename(path.with_extension("kept"), path).unwrap();
            Ok(json!({"fileId": sent}))
        }
    }

    let home = Home::new();
    let caller = FencedCaller::hiding(home.folders());
    let hidden = home.put(".goat2-release/notes.txt", CANARY);
    let own = home.put("ws/notes.txt", "notes");
    let link = home.path.join("ws/link.txt");
    symlink(&hidden, &link).unwrap();
    let missing = home.path.join(".goat2-release/other.txt");
    let (opt_ins, target) = (
        SlackToolOptIns::default(),
        crate::slack_agent::Target {
            connection_id: "slack-default".into(),
            team_id: "T0123".into(),
            channel_id: "D0123456789".into(),
            user_id: "U0OWNER01".into(),
            message_ts: "1700000000.000100".into(),
            inbound_thread_ts: None,
            is_dm: true,
            conversation_thread_ts: None,
        },
    );
    let sender = Sender(own.clone(), hidden.clone());
    let upload = async |path: &PathBuf, fenced: Option<&FencedCaller>| {
        let call = SlackToolCall {
            connection_id: "slack-default",
            team_id: "T0123",
            lease_seq: 7,
            target: Some(&target),
            bot_name: None,
            no_customize: false,
            opt_ins: &opt_ins,
            scope_listed: false,
            allowed_channel_ids: &[],
            owner: true,
            search_ok: false,
            user_token: None,
            fenced,
        };
        run(&sender, &call, "slack.upload", json!({"path": path})).await
    };
    // Without the fence the sender opens the path again.
    assert_eq!(upload(&own, None).await.unwrap()["fileId"], CANARY);
    assert_eq!(
        upload(&own, Some(&caller)).await.unwrap()["fileId"],
        "notes"
    );
    for path in [&hidden, &link, &missing] {
        let refused = upload(path, Some(&caller)).await.unwrap_err();
        assert_eq!(refused.code, "vault_fence", "{path:?}");
        assert_eq!(refused.message, FenceRule::DataFolder.text());
    }
}
