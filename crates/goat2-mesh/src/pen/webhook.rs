//! What the public webhook transport (#6402) needs from the node: the attached connection of op webhook.attach, whose
//! messages goat2-pen-proto defines, and the members' keys. Only a Rust daemon serves the op; a Go daemon answers with an
//! error.

use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

use super::control::{ControlError, ControlStream, connect};
use super::home::PenNode;
use super::snapshot::SNAPSHOT_LINE_CAP;

/// The public keys of one member, base64url, as the node lists it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberKeys {
    pub node_id: String,
    pub sign_pub: String,
    pub noise_pub: String,
}

/// Sends one op and reads its answer line. Bytes after the line stay in the reader.
async fn ask(
    node: &PenNode,
    op: &str,
    cap: usize,
) -> Result<(BufReader<ControlStream>, Vec<u8>), ControlError> {
    let mut stream = BufReader::new(connect(node).await?);
    let request = format!("{}\n", serde_json::json!({ "op": op }));
    stream.write_all(request.as_bytes()).await?;
    let mut line = Vec::new();
    (&mut stream)
        .take(cap as u64)
        .read_until(b'\n', &mut line)
        .await?;
    if line.last() != Some(&b'\n') {
        return Err(ControlError::Unexpected("no answer line"));
    }
    let answer: serde_json::Value = serde_json::from_slice(&line)
        .map_err(|_| ControlError::Unexpected("an answer that is not JSON"))?;
    match answer.get("error").and_then(|e| e.as_str()) {
        Some(e) => Err(ControlError::Refused(e.to_owned())),
        None => Ok((stream, line)),
    }
}

/// Attaches this host to the node's webhook deliveries until the stream is dropped.
pub async fn attach_webhooks(node: &PenNode) -> Result<BufReader<ControlStream>, ControlError> {
    Ok(ask(node, "webhook.attach", 1 << 10).await?.0)
}

/// The keys of every current member, from one fresh snapshot.
pub async fn member_keys(node: &PenNode) -> Result<Vec<MemberKeys>, ControlError> {
    #[derive(serde::Deserialize)]
    struct Members {
        members: Vec<MemberKeys>,
    }
    let (_, line) = ask(node, "watch.snapshot", SNAPSHOT_LINE_CAP).await?;
    serde_json::from_slice::<Members>(&line)
        .map(|m| m.members)
        .map_err(|_| ControlError::Unexpected("a snapshot without member keys"))
}
