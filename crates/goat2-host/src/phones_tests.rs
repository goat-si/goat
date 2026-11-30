use super::*;
use goat2_mesh::pen::{ServiceKey, register_on};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

const KEY_A: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
const KEY_B: &str = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";
const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

fn phone(id: &str, key: &str) -> StoredPhone {
    StoredPhone {
        id: id.into(),
        noise_pub: key.into(),
        name: "Pixel".into(),
        platform: "android".into(),
        paired_at: "2026-11-30T09:00:00Z".into(),
        last_seen_at: None,
    }
}

fn seed(dir: &Path, phones: &[StoredPhone]) {
    std::fs::create_dir_all(dir.join("mesh")).unwrap();
    std::fs::write(
        dir.join("mesh/phones.json"),
        serde_json::to_vec(&serde_json::json!({ "phones": phones })).unwrap(),
    )
    .unwrap();
}

/// A Pen node stand-in: registers, then answers every service.clients with its gen and records the lines.
async fn node() -> (
    Arc<Registration>,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
) {
    let (a, b) = tokio::io::duplex(1 << 16);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut r = BufReader::new(b);
        let mut line = String::new();
        r.read_line(&mut line).await.unwrap();
        r.get_mut()
            .write_all(b"{\"t\":\"registered\",\"id\":\"r1\",\"name\":\"goat2\",\"port\":1}\n")
            .await
            .unwrap();
        loop {
            let mut op = String::new();
            if r.read_line(&mut op).await.unwrap_or(0) == 0 {
                return;
            }
            let v: serde_json::Value = serde_json::from_str(&op).unwrap();
            let answer = serde_json::json!({"t": "clients", "gen": v["gen"]});
            let _ = tx.send(v);
            r.get_mut()
                .write_all(format!("{answer}\n").as_bytes())
                .await
                .unwrap();
        }
    });
    let reg = register_on(a, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    (Arc::new(reg), rx)
}

fn ids(line: &serde_json::Value) -> Vec<String> {
    line["clients"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect()
}

/// The list survives a restart; a file that does not parse is moved aside and the store starts empty.
#[test]
fn the_list_is_kept_on_disk_and_an_unparsable_file_is_moved_aside() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(B, KEY_B), phone(A, KEY_A)]);
    let phones = Phones::load(dir.path());
    let rows = phones.rows();
    assert_eq!(
        rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        [A, B],
        "sorted by id"
    );
    std::fs::write(dir.path().join("mesh/phones.json"), b"{not json").unwrap();
    let phones = Phones::load(dir.path());
    assert!(phones.rows().is_empty());
    let aside = std::fs::read_dir(dir.path().join("mesh"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("phones.json.unreadable-")
        })
        .count();
    assert_eq!(aside, 1);
    assert!(
        matches!(phones.store, Store::File { .. }),
        "a moved-aside file leaves the store writable"
    );
}

/// A new registration gets the whole list at once; removing sends the smaller list with a larger gen (kept on disk,
/// never below the time) and updates the feed; ids not listed are ignored.
#[tokio::test]
async fn attach_sends_the_list_and_remove_revokes_at_the_node_first() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A), phone(B, KEY_B)]);
    let phones = Phones::load(dir.path());
    let mut feed = phones.subscribe();
    let (reg, mut lines) = node().await;
    let before = now_ms();
    phones.attach(reg).await;
    let first = lines.recv().await.unwrap();
    assert_eq!(first["op"], "service.clients");
    assert_eq!(ids(&first), [A, B]);
    assert_eq!(first["clients"][0]["noisePub"], KEY_A);
    let gen1 = first["gen"].as_u64().unwrap();
    assert!(gen1 >= before, "never below the time in ms");
    phones
        .remove(&[A.into(), "cccccccccccccccccccccccccc".into()])
        .await
        .unwrap();
    let second = lines.recv().await.unwrap();
    assert_eq!(ids(&second), [B]);
    assert!(second["gen"].as_u64().unwrap() > gen1);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("mesh/phones.gen")).unwrap(),
        second["gen"].to_string()
    );
    feed.changed().await.unwrap();
    assert_eq!(
        feed.borrow()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        [B]
    );
    // saved: a restart reads the smaller list
    assert_eq!(Phones::load(dir.path()).rows().len(), 1);
    // nothing listed: nothing to send
    phones
        .remove(&["cccccccccccccccccccccccccc".into()])
        .await
        .unwrap();
    assert!(lines.try_recv().is_err());
}

/// Lane E: removing fails toward revoking. With a list that cannot be saved, the phone still leaves memory and the
/// node's list, and the failure is reported after.
#[tokio::test]
async fn a_removal_that_cannot_be_saved_still_revokes() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path(), &[phone(A, KEY_A)]);
    let phones = Phones::load(dir.path());
    let (reg, mut lines) = node().await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    // the folder becomes a file: the save fails
    std::fs::remove_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(dir.path().join("mesh"), b"x").unwrap();
    assert_eq!(phones.remove(&[A.into()]).await, Err(RemoveError::NotSaved));
    assert!(
        ids(&lines.recv().await.unwrap()).is_empty(),
        "revoked at the node anyway"
    );
    assert!(phones.rows().is_empty());
}
