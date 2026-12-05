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

/// This host's connector: the system ssh, the person's home, scratch under the data folder.
pub fn default_connector(data_dir: &Path) -> Arc<SshConnector> {
    let home =
        goat2_host_service::config::home_dir().unwrap_or_else(|| PathBuf::from("/nonexistent"));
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
    if value.get("error").is_some() {
        return Err("this machine's Pen refused to make an invite (is it in a mesh?)".into());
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
