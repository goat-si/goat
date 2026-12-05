//! Add a machine over SSH on this host: the fleet side of [goat2_host_service::ssh::connect] (a Pen join code from
//! this machine's Pen node, the install on the remote, this fleet's Pen members) and the host's one connector.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{MachineRef, SshHostPrepareResult};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

use crate::core::Host;
use crate::ssh::connect::{FleetJoin, SshConnector};
use crate::ssh::host_key::ProcessSshRunner;
use crate::ssh::host_prepare::{SshHostPrepareRequest, prepare_host};

/// A join code lives this long (the install runs inside it).
const INVITE_TTL: Duration = Duration::from_secs(10 * 60);
const PEN_ANSWER_CAP: u64 = 64 * 1024;
/// The most characters of Pen's own refusal shown to the person.
const PEN_REASON_CAP: usize = 300;

/// Pen's refusal as one short line a person can act on (GOAT 1 #3761: the reason, not a guess). Pen's control
/// errors are its own sentences ("no relay configured; invite tokens require at least one relay", "account deletion
/// is in progress"); control characters and line breaks become spaces, and a long one is cut short.
fn pen_refusal(error: &serde_json::Value) -> String {
    const REFUSED: &str = "this machine's Pen refused to make an invite";
    let Some(text) = error.as_str() else {
        return REFUSED.to_owned();
    };
    // As GOAT 1 does with Pen's refusals (connect.rs map_pen_error -> scrub_text): no secret a future Pen error might
    // name reaches the dialog or an agent.
    let text = goat2_secret_redaction::redact_text(text);
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        return REFUSED.to_owned();
    }
    let reason = if cleaned.chars().count() > PEN_REASON_CAP {
        let mut cut: String = cleaned.chars().take(PEN_REASON_CAP).collect();
        cut.push('…');
        cut
    } else {
        cleaned
    };
    format!("{REFUSED}: {reason}")
}

/// This host's connector: the system ssh, the home the system ssh reads (Windows: the profile folder, never
/// `HOME`), scratch under the data folder. Without that home the connector lists nothing and every ssh it would
/// start is refused with the reason ([goat2_host_service::ssh::pin::secure_all_in]); its home is then a folder under
/// the data folder, so nothing is written elsewhere.
pub fn default_connector(data_dir: &Path) -> Arc<SshConnector> {
    let home = goat2_host_service::config::ssh_home_dir()
        .unwrap_or_else(|_| data_dir.join("ssh-home-unavailable"));
    Arc::new(SshConnector::new(
        Arc::new(ProcessSshRunner::default()),
        home,
        data_dir.join("ssh-scratch"),
    ))
}

/// Asks this machine's Pen node for a single-use join code (control op `invite`). The code never leaves this
/// process except into the install command on the host being added.
async fn pen_invite(data_dir: &Path) -> Result<String, String> {
    let node = goat2_host_peer::pen::pen_node(data_dir);
    let stream = tokio::time::timeout(Duration::from_secs(5), goat2_mesh::pen::connect(&node))
        .await
        .map_err(|_| "this machine's Pen did not answer".to_owned())?
        .map_err(|_| "this machine's Pen is not running".to_owned())?;
    let (read, mut write) = tokio::io::split(stream);
    let mut line = serde_json::to_vec(
        &serde_json::json!({"op": "invite", "ttlMs": INVITE_TTL.as_millis() as u64}),
    )
    .map_err(|e| e.to_string())?;
    line.push(b'\n');
    let answer = tokio::time::timeout(Duration::from_secs(10), async {
        write.write_all(&line).await.map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        BufReader::new(read)
            .take(PEN_ANSWER_CAP)
            .read_until(b'\n', &mut buf)
            .await
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(buf)
    })
    .await
    .map_err(|_| "this machine's Pen did not answer".to_owned())??;
    let value: serde_json::Value = serde_json::from_slice(&answer)
        .map_err(|_| "this machine's Pen gave an answer GOAT cannot read".to_owned())?;
    if let Some(error) = value.get("error") {
        return Err(pen_refusal(error));
    }
    value
        .get("token")
        .or_else(|| value.get("code"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 512 && s.bytes().all(|b| (33..=126).contains(&b)))
        .map(str::to_owned)
        .ok_or_else(|| "this machine's Pen gave an invite without a code".into())
}

/// The fleet side of a connect on a live host.
pub struct HostFleetJoin<'a> {
    pub host: &'a Host,
}

#[async_trait]
impl FleetJoin for HostFleetJoin<'_> {
    async fn invite(&self) -> Result<String, String> {
        pen_invite(&self.host.inner.opts.data_dir).await
    }

    async fn prepare(
        &self,
        alias: &str,
        options: Vec<String>,
        join_code: Option<String>,
    ) -> SshHostPrepareResult {
        let request = SshHostPrepareRequest {
            host: alias.to_owned(),
            // This build's channel (Nightly host feed or the stable releases), as `goat2 update` resolves it.
            base_url: goat2_host_service::update::release_source::release_base_here(None),
            join_code,
            ..SshHostPrepareRequest::default()
        };
        // The pin and the flattened jump route go on every ssh and scp of the install (the system transport);
        // a test transport takes none.
        let base = self.host.ssh_transport();
        let transport = base.with_options(options).unwrap_or(base);
        prepare_host(transport.as_ref(), &request).await
    }

    fn members(&self) -> Vec<(String, MachineRef)> {
        let links = self
            .host
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(links) = links else {
            return Vec::new();
        };
        links
            .bound_members()
            .into_iter()
            .filter_map(|(pen_node, device, name)| {
                goat2_fleet::machine_ref(&device, &name).map(|m| (pen_node, m))
            })
            .collect()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A Pen node folder under data_dir whose control socket answers one request line with the given reply line.
    async fn fake_pen(data_dir: &Path, reply: &'static str) -> tokio::task::JoinHandle<()> {
        let node = goat2_host_peer::pen::pen_node(data_dir);
        std::fs::create_dir_all(&node.dir).unwrap();
        // The channel file the Go node writes (state.go channelName).
        let record = match node.channel {
            goat2_mesh::pen::PenChannel::Release => "release",
            goat2_mesh::pen::PenChannel::Dev => "dev",
        };
        std::fs::write(node.dir.join("channel"), record).unwrap();
        let listener = tokio::net::UnixListener::bind(node.socket_path()).unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = tokio::io::split(stream);
            let mut request = Vec::new();
            BufReader::new(read)
                .read_until(b'\n', &mut request)
                .await
                .unwrap();
            write.write_all(reply.as_bytes()).await.unwrap();
        })
    }

    /// The fake answered within 10 s; a pen_invite that never reached it fails here instead of hanging at accept.
    async fn finish(pen: tokio::task::JoinHandle<()>) {
        tokio::time::timeout(Duration::from_secs(10), pen)
            .await
            .expect("pen_invite reached the fake Pen")
            .unwrap();
    }

    // #3761 (GOAT 1): Add a machine showed a guess instead of the reason Pen gave, so a person could not tell what
    // to fix (here: give this machine's Pen a relay).
    #[tokio::test]
    async fn a_refused_invite_shows_the_reason_pen_gave() {
        let dir = tempfile::tempdir().unwrap();
        let pen = fake_pen(
            dir.path(),
            "{\"error\":\"no relay configured; invite tokens require at least one relay\"}\n",
        )
        .await;
        let err = pen_invite(dir.path()).await.unwrap_err();
        finish(pen).await;
        assert_eq!(
            err,
            "this machine's Pen refused to make an invite: no relay configured; invite tokens require at least one relay"
        );
    }

    #[tokio::test]
    async fn a_refusal_without_readable_text_still_says_pen_refused() {
        let dir = tempfile::tempdir().unwrap();
        let pen = fake_pen(dir.path(), "{\"error\":\"line one\\nline two\\u0007\"}\n").await;
        let err = pen_invite(dir.path()).await.unwrap_err();
        finish(pen).await;
        assert_eq!(
            err,
            "this machine's Pen refused to make an invite: line one line two"
        );

        let dir = tempfile::tempdir().unwrap();
        let pen = fake_pen(dir.path(), "{\"error\":{\"code\":7}}\n").await;
        let err = pen_invite(dir.path()).await.unwrap_err();
        finish(pen).await;
        assert_eq!(err, "this machine's Pen refused to make an invite");
    }

    #[tokio::test]
    async fn a_long_refusal_is_cut_short() {
        let dir = tempfile::tempdir().unwrap();
        let reply: &'static str =
            Box::leak(format!("{{\"error\":\"{}\"}}\n", "x".repeat(5000)).into_boxed_str());
        let pen = fake_pen(dir.path(), reply).await;
        let err = pen_invite(dir.path()).await.unwrap_err();
        finish(pen).await;
        let reason = err
            .strip_prefix("this machine's Pen refused to make an invite: ")
            .unwrap();
        assert!(
            reason.chars().count() <= PEN_REASON_CAP + 1,
            "{}",
            reason.len()
        );
        assert!(reason.ends_with('…'));
    }
}
