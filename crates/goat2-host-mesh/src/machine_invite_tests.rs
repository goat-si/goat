use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

use super::*;

async fn fake_pen(
    data_dir: &Path,
    replies: Vec<&'static str>,
) -> tokio::task::JoinHandle<Vec<String>> {
    let node = goat2_host_peer::pen::pen_node(data_dir);
    std::fs::create_dir_all(&node.dir).unwrap();
    let record = match node.channel {
        goat2_mesh::pen::PenChannel::Release => "release",
        goat2_mesh::pen::PenChannel::Dev => "dev",
    };
    std::fs::write(node.dir.join("channel"), record).unwrap();
    let listener = tokio::net::UnixListener::bind(node.socket_path()).unwrap();
    tokio::spawn(async move {
        let mut seen = Vec::new();
        for reply in replies {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = tokio::io::split(stream);
            let mut request = String::new();
            BufReader::new(read).read_line(&mut request).await.unwrap();
            seen.push(request);
            write.write_all(reply.as_bytes()).await.unwrap();
        }
        seen
    })
}

async fn finish(pen: tokio::task::JoinHandle<Vec<String>>) -> Vec<String> {
    tokio::time::timeout(Duration::from_secs(10), pen)
        .await
        .expect("request reached the fake Pen")
        .unwrap()
}

#[tokio::test]
async fn create_invite_returns_token_relay_expiry_and_os_commands() {
    let dir = tempfile::Builder::new()
        .prefix("p10mi")
        .tempdir_in("/tmp")
        .unwrap();
    let pen = fake_pen(
        dir.path(),
        vec![
            "{\"token\":\"goat2pen1_abcDEF123456\",\"relay\":\"https://relay.example\",\"expiresAt\":1893456000000,\"command\":\"curl -fsSL https://dl.example/install.sh | sh\",\"windowsCommand\":\"irm https://dl.example/install.ps1 | iex\"}\n",
        ],
    )
    .await;
    let invite = create_invite(dir.path()).await.unwrap();
    let seen = finish(pen).await;
    assert!(seen[0].contains("\"op\":\"invite\""));
    assert_eq!(invite.token, "goat2pen1_abcDEF123456");
    assert_eq!(invite.relay, "https://relay.example");
    assert_eq!(invite.expires_at, "2030-01-01T00:00:00Z");
    assert_eq!(
        invite.command.as_deref(),
        Some("curl -fsSL https://dl.example/install.sh | sh")
    );
    assert_eq!(
        invite.windows_command.as_deref(),
        Some("irm https://dl.example/install.ps1 | iex")
    );
}

#[tokio::test]
async fn create_invite_refusal_redacts_embedded_pen_tokens() {
    let dir = tempfile::Builder::new()
        .prefix("p10mi")
        .tempdir_in("/tmp")
        .unwrap();
    let pen = fake_pen(
        dir.path(),
        vec!["{\"error\":\"bad token goat2pen1_SecretTokenValue1234 and goat2devpen1_DevSecret99\"}\n"],
    )
    .await;
    let err = create_invite(dir.path()).await.unwrap_err();
    finish(pen).await;
    assert!(!err.message().contains("SecretTokenValue1234"));
    assert!(!err.message().contains("DevSecret99"));
    assert!(err.message().contains("[REDACTED]"));
}

#[tokio::test]
async fn join_invite_sends_join_op_and_returns_member_count() {
    let dir = tempfile::Builder::new()
        .prefix("p10mi")
        .tempdir_in("/tmp")
        .unwrap();
    let pen = fake_pen(
        dir.path(),
        vec![
            "{\"ok\":true}\n",
            "{\"self\":\"n2\",\"members\":[{\"nodeId\":\"n1\",\"name\":\"home\"},{\"nodeId\":\"n2\",\"name\":\"laptop\"}]}\n",
        ],
    )
    .await;
    let res = join_invite(dir.path(), "  goat2pen1_validToken123  ", Some("laptop"))
        .await
        .unwrap();
    let seen = finish(pen).await;
    assert!(seen[0].contains("\"op\":\"join\""));
    assert!(seen[0].contains("\"token\":\"goat2pen1_validToken123\""));
    assert!(seen[0].contains("\"name\":\"laptop\""));
    assert_eq!(res.machines, Some(2));
}

#[tokio::test]
async fn join_invite_surfaces_multi_member_refusal_without_echoing_token() {
    let dir = tempfile::Builder::new()
        .prefix("p10mi")
        .tempdir_in("/tmp")
        .unwrap();
    let pen = fake_pen(
        dir.path(),
        vec![
            "{\"error\":\"this node is already in a mesh with 3 members; goat2-pen leave first (goat2pen1_LEAKME)\"}\n",
        ],
    )
    .await;
    let err = join_invite(dir.path(), "goat2pen1_LEAKME", None)
        .await
        .unwrap_err();
    finish(pen).await;
    assert!(err.message().contains("already in a mesh with 3 members"));
    assert!(!err.message().contains("LEAKME"));
}
