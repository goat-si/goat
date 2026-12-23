//! Automatic formation and forward-only replacement of a local solo.
//!
//! The original control directory stays put. An atomic journal selects a
//! separately seeded generation, even if it has never received an append.
use super::*;
use goat2_host_kit::durable_fs::{rename_durable, sync_parent_dir, write_file_atomic};
use sha2::{Digest, Sha256};
use std::path::Path;

const JOURNAL: &str = "control-adoption.json";
const INITIALIZED: &str = "auto-initialized";

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn read<T: serde::de::DeserializeOwned>(path: PathBuf) -> io::Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) fn read_cluster(home: &Path) -> io::Result<Option<ClusterInfo>> {
    read(home.join("control/cluster.json"))
}

pub(super) fn is_auto(info: &ClusterInfo) -> bool {
    info.lineage.is_auto()
}

fn valid_uuid(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|v| !v.is_nil() && v.to_string() == id)
}

pub(super) fn valid_machine(machine: &str) -> bool {
    !machine.is_empty()
        && machine != "local"
        && machine.trim() == machine
        && machine.len() <= goat2_control::MAX_METADATA_STRING_BYTES
        && !machine.chars().any(char::is_control)
}

pub(super) fn identity(cluster_id: String, machine: String, node_id: NodeId) -> ClusterInfo {
    ClusterInfo {
        v: 1,
        lineage: LineageId {
            n: 1,
            id: cluster_id.clone(),
        },
        cluster_id,
        machine,
        node_id,
        superseded_by: None,
    }
}

pub(super) fn validate(info: &ClusterInfo, machine: &str) -> io::Result<()> {
    if info.v != 1
        || info.node_id == 0
        || info.machine != machine
        || !valid_machine(machine)
        || !valid_uuid(&info.cluster_id)
        || info.lineage.n != 1
        || info.lineage.id != info.cluster_id
    {
        return Err(invalid("invalid automatic control identity"));
    }
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Adoption {
    v: u16,
    source: ClusterInfo,
    target: ClusterInfo,
    leader_id: NodeId,
    leader_machine: String,
    leader_pen: String,
    relay: bool,
    joined: bool,
}

pub(super) fn read_adoption(home: &Path) -> io::Result<Option<Adoption>> {
    let journal: Option<Adoption> = read(home.join(JOURNAL))?;
    if let Some(j) = &journal {
        j.check(&j.source.machine)?;
    }
    Ok(journal)
}

impl Adoption {
    fn check(&self, machine: &str) -> io::Result<()> {
        validate(&self.source, machine)?;
        validate(&self.target, machine)?;
        if self.v != 1
            || self.source.superseded_by.is_some()
            || self.target.superseded_by.is_some()
            || self.source.cluster_id == self.target.cluster_id
            || self.leader_id == 0
            || self.leader_id == self.target.node_id
            || !valid_machine(&self.leader_machine)
            || self.leader_machine == machine
            || self.leader_pen.trim().is_empty()
            || self.leader_pen.len() > 256
        {
            return Err(invalid("invalid automatic learner assignment"));
        }
        Ok(())
    }

    fn save(&self, home: &Path) -> io::Result<()> {
        write_file_atomic(&home.join(JOURNAL), &serde_json::to_vec(self)?)
    }

    fn generation(&self, home: &Path) -> PathBuf {
        home.join("auto-raft").join(&self.target.cluster_id)
    }

    pub(super) fn leader(&self) -> ClusterPeerConfig {
        ClusterPeerConfig::new(self.leader_id, &self.leader_machine)
            .with_pen_node_id(&self.leader_pen)
            .with_path(if self.relay {
                VoterPath::Relay
            } else {
                VoterPath::Direct
            })
    }

    // Stage before publishing retirement. A crash here leaves the old solo
    // authoritative. A retry may reuse only the exact unpublished blank seed.
    async fn stage(&self, home: &Path) -> io::Result<()> {
        let dir = ControlDir::open(&self.generation(home))?;
        let log = dir.root().join("raft/log/log.jsonl");
        if dir.cluster()?.is_some_and(|c| c != self.target)
            || dir.root().join("raft/vote").try_exists()?
            || dir.root().join("raft/purged").try_exists()?
            || dir.root().join("raft/committed").try_exists()?
            || (log.try_exists()? && log.metadata()?.len() != 0)
        {
            return Err(invalid("learner staging directory already in use"));
        }
        let state = StateMachineStore::open(&dir)?;
        let mut seed = goat2_control::ControlState::default();
        seed.lineage = self.target.lineage.clone();
        if !state.read(|s| *s == seed || *s == Default::default()).await {
            return Err(invalid("unexpected state in learner staging directory"));
        }
        state.seed_durable(seed).await?;
        // Even a learner waiting for its first append must have a durable
        // empty log. Its later absence is corruption, never an invitation to reset.
        drop(DiskLogStore::open(&dir)?);
        dir.save_cluster(&self.target)
    }

    pub(super) fn recover(&mut self, home: &Path, machine: &str) -> io::Result<PathBuf> {
        self.check(machine)?;
        let selected = self.generation(home);
        let active =
            read_cluster(&selected)?.ok_or_else(|| invalid("selected learner is missing"))?;
        let mut expected = self.target.clone();
        expected.superseded_by = active.superseded_by.clone();
        if active != expected || !selected.join("control/raft/log/log.jsonl").is_file() {
            return Err(invalid("learner identity changed or log is missing"));
        }
        let mut retired = self.source.clone();
        retired.superseded_by = Some(self.target.lineage.clone());
        let original = read_cluster(home)?.ok_or_else(|| invalid("retired solo is missing"))?;
        if !self.joined && original == self.source {
            ControlDir::open(home)?.save_cluster(&retired)?;
        } else if original != retired {
            return Err(invalid("retired solo identity changed"));
        }
        if !self.joined {
            // Nothing can publish a new Pool file until recovery completes.
            let pool = home.join("pool");
            let archive = home.join("control");
            for name in ["join.json", "replica.json"] {
                let from = pool.join(name);
                let to = archive.join(name);
                if from.try_exists()? {
                    if to.try_exists()? {
                        return Err(invalid("ambiguous retired Pool file"));
                    }
                    rename_durable(&from, &to)?;
                }
            }
            sync_parent_dir(&archive)?;
            if pool.try_exists()? {
                sync_parent_dir(&pool)?;
            }
            self.joined = true;
            self.save(home)?;
        }
        Ok(selected)
    }
}

pub(super) async fn seed_solo(dir: &ControlDir, info: &ClusterInfo) -> io::Result<()> {
    if dir.root().join("raft/vote").try_exists()?
        || dir.root().join("raft/log/log.jsonl").try_exists()?
    {
        return Err(invalid("control identity missing for existing Raft files"));
    }
    let mut seed = goat2_control::ControlState::default();
    seed.lineage = info.lineage.clone();
    StateMachineStore::open(dir)?.seed_durable(seed).await
}

pub(super) fn initialized(dir: &ControlDir) -> io::Result<bool> {
    dir.root().join(INITIALIZED).try_exists()
}

pub(super) fn mark_initialized(dir: &ControlDir) -> io::Result<()> {
    write_file_atomic(&dir.root().join(INITIALIZED), b"1")
}

impl ControlPlaneHandle {
    /// The deterministic initial candidate. The leader reserves the final ID.
    pub fn auto_node_id(cluster_id: &str, machine: &str) -> NodeId {
        let mut hash = Sha256::new();
        hash.update(b"goat2/auto-raft/node/v1\0");
        hash.update(cluster_id.as_bytes());
        hash.update((machine.len() as u64).to_be_bytes());
        hash.update(machine.as_bytes());
        let bytes = hash.finalize();
        let mut prefix = [0u8; 8];
        prefix.copy_from_slice(&bytes[..8]);
        u64::from_be_bytes(prefix).max(1)
    }

    pub fn is_auto(&self) -> bool {
        self.runtime
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .cluster
            .as_ref()
            .is_some_and(is_auto)
    }

    /// Caller has authenticated the assignment and quiesced application writers.
    /// Complete a published retirement even if the RPC caller disconnects.
    pub async fn adopt_learner(
        self: &Arc<Self>,
        cluster_id: &str,
        node_id: NodeId,
        leader: ClusterPeerConfig,
    ) -> Result<(), ControlPlaneError> {
        let cp = self.clone();
        let cluster_id = cluster_id.to_owned();
        tokio::spawn(async move { cp.replace_solo(cluster_id, node_id, leader).await })
            .await
            .map_err(|e| ControlPlaneError::Fatal(e.to_string()))?
    }

    async fn replace_solo(
        self: Arc<Self>,
        cluster_id: String,
        node_id: NodeId,
        leader: ClusterPeerConfig,
    ) -> Result<(), ControlPlaneError> {
        let _exclusive = self.lifecycle.write().await;
        let node = self.active_node()?;
        let config = self
            .auto_config
            .as_ref()
            .ok_or(ControlPlaneError::Inactive("manual control plane"))?;
        let home = &config.data_dir;
        let source = self
            .runtime
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .cluster
            .clone()
            .ok_or(ControlPlaneError::Inactive("missing control identity"))?;
        let target = identity(cluster_id, config.machine_id.clone(), node_id);
        if !leader.voter || !config.campaign {
            return Err(
                invalid("automatic adoption requires a voting leader and a desktop").into(),
            );
        }
        if let Some(prior) = read_adoption(home)? {
            if source == target
                && prior.target == target
                && prior.joined
                && prior.leader_id == leader.node_id
                && prior.leader_machine == leader.machine_id
                && prior.leader_pen == leader.pen_node_id
            {
                return Ok(());
            }
            return Err(invalid("already assigned to a control record").into());
        }
        let adoption = Adoption {
            v: 1,
            source,
            target,
            leader_id: leader.node_id,
            leader_machine: leader.machine_id,
            leader_pen: leader.pen_node_id,
            relay: leader.path == VoterPath::Relay,
            joined: false,
        };
        adoption.check(&config.machine_id)?;
        if *self.shutdown_tx.borrow()
            || node
                .read(|s| s.hub.as_ref().is_some_and(|h| h.assignment.is_some()))
                .await
        {
            return Err(invalid("assigned or stopping control record").into());
        }
        self.wait_for_leader(Duration::from_secs(5)).await?;
        let metrics = node.metrics_view();
        if !metrics.leading
            || metrics.voters != [config.machine_id.clone()]
            || !metrics.learners.is_empty()
            || read_cluster(home)?.as_ref() != Some(&adoption.source)
        {
            return Err(invalid("only a leading automatic solo can join").into());
        }
        adoption.stage(home).await?;
        // Disable access before durable retirement. Even an ambiguous fsync
        // failure leaves this handle fenced until startup resolves the journal.
        {
            let mut rt = self.runtime.write().unwrap_or_else(|p| p.into_inner());
            rt.state = ControlPlaneState::Failed;
            rt.error = Some("automatic learner replacement in progress".into());
            rt.node = None;
            rt.abort_watchers();
        }
        self.dialer.invalidate();
        let published = adoption.save(home);
        node.shutdown().await;
        self.peers.clear_endpoints();
        self.update_membership_cache([], []);
        self.observed_voter_paths
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        *self.fleet_home.lock().unwrap_or_else(|p| p.into_inner()) = None;
        let result = match published {
            Ok(()) => Self::start_runtime(config.clone(), None, Some(self.clone()))
                .await
                .map(|_| ()),
            Err(e) => Err(e.into()),
        };
        if let Err(e) = &result {
            self.runtime
                .write()
                .unwrap_or_else(|p| p.into_inner())
                .error = Some(e.to_string());
        }
        self.membership_version
            .send_modify(|v| *v = v.saturating_add(1));
        result
    }
}

impl ControlPlaneHandle {
    /// Only a founding voter may set the initial Home. A joining member
    /// advertises its entry format once its own membership is applied.
    pub(super) fn auto_startup(
        node: Arc<ControlNode>,
        machine: String,
        origin: bool,
    ) -> tokio::task::AbortHandle {
        tokio::spawn(async move {
            let mut delay = Duration::from_millis(100);
            loop {
                let Ok(metrics) = node
                    .raft()
                    .wait(None)
                    .metrics(
                        |m| {
                            m.current_leader.is_some()
                                && m.membership_config
                                    .membership()
                                    .get_node(&node.id())
                                    .is_some_and(|n| n.addr == machine)
                        },
                        "automatic control membership",
                    )
                    .await
                else {
                    return;
                };
                let solo = metrics.state.is_leader()
                    && metrics.membership_config.membership().nodes().count() == 1;
                let needs_home = origin && node.read(|s| s.home.is_none()).await;
                if (!needs_home
                    || (solo
                        && matches!(
                            node.propose(Command::SetHome {
                                machine: machine.clone()
                            })
                            .await,
                            Ok((_, Response::HomeSet))
                        )))
                    && node.record_entry_format().await.is_ok()
                {
                    return;
                }
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(5));
            }
        })
        .abort_handle()
    }
}
