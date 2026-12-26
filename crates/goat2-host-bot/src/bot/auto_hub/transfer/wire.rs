use super::*;
use base64::Engine as _;
use std::io::Read as _;

/// Exact base64 ceiling for a single `CHUNK` (64 KiB -> 87,384 bytes).
pub(super) const MAX_BLOCK_B64_BYTES: usize = CHUNK.div_ceil(3) * 4;
/// Zstd decoder window cap (2^18 = 256 KiB) preventing 128 MiB frame-window memory DoS.
const ZSTD_BLOCK_WINDOW_LOG_MAX: u32 = 18;

pub(super) fn encode_block(
    operation: String,
    index: usize,
    digest: String,
    bytes: &[u8],
    transfer_zstd: bool,
) -> Request {
    if !transfer_zstd {
        return Request::Block {
            operation,
            index,
            digest,
            data: Some(bytes.to_vec()),
        };
    }
    let (encoding, data_b64) = match zstd::bulk::compress(bytes, 3) {
        Ok(compressed) if compressed.len() < bytes.len() => (
            BlockEncoding::Zstd,
            base64::engine::general_purpose::STANDARD.encode(&compressed),
        ),
        _ => (
            BlockEncoding::Raw,
            base64::engine::general_purpose::STANDARD.encode(bytes),
        ),
    };
    Request::BlockEncoded {
        operation,
        index,
        digest,
        encoding,
        data_b64,
    }
}

pub(super) fn decode_block(encoding: BlockEncoding, data_b64: &str) -> Outcome<Vec<u8>> {
    require(
        data_b64.len() <= MAX_BLOCK_B64_BYTES,
        "oversized Hub block payload",
    )?;
    let wire = base64::engine::general_purpose::STANDARD
        .decode(data_b64)
        .map_err(|_| "invalid Hub block base64")?;
    require(wire.len() <= CHUNK, "oversized Hub block payload")?;
    match encoding {
        BlockEncoding::Raw => Ok(wire),
        BlockEncoding::Zstd => {
            let mut decoder = zstd::stream::read::Decoder::new(wire.as_slice())
                .map_err(|_| "invalid Hub block zstd header")?;
            decoder
                .window_log_max(ZSTD_BLOCK_WINDOW_LOG_MAX)
                .map_err(|_| "invalid Hub block zstd window")?;
            let mut out = Vec::new();
            decoder
                .take(CHUNK as u64 + 1)
                .read_to_end(&mut out)
                .map_err(|_| "invalid Hub block zstd payload")?;
            require(out.len() <= CHUNK, "oversized Hub block payload")?;
            Ok(out)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Scope {
    pub(super) v: u8,
    pub(super) cluster: String,
    pub(super) term: u64,
    pub(super) generation: u64,
    pub(super) roster_revision: u64,
    pub(super) revision: u64,
    pub(super) from: String,
    pub(super) to: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Message {
    pub(super) scope: Scope,
    pub(super) request: Request,
}

pub(super) fn encode(data: &impl Serialize) -> Outcome<Vec<u8>> {
    serde_json::to_vec(data).map_err(|_| "invalid Hub metadata".into())
}

pub(super) fn capacity(host: &Host, len: usize) -> Outcome<()> {
    require(
        (1..=archive::MAX_BYTES).contains(&len),
        "invalid Hub archive size",
    )?;
    let (free, _) = goat2_fleet::probe::read_disk(&host.options().data_dir)
        .ok_or("unknown Hub disk capacity")?;
    require(
        free >= len as u64 * 5 + 16 * 1024 * 1024,
        "insufficient Hub storage",
    )
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub(super) cluster: String,
    pub(super) owner: String,
    pub(super) rank: rank::Rank,
    pub(super) revision: u64,
    pub(super) dirty: HubDirty,
    pub(super) bytes: usize,
    pub(super) body_hash: String,
}

impl Manifest {
    pub(super) fn check(&self, v: &View) -> Outcome<()> {
        require(
            self.cluster == v.node.lineage().id
                && self.owner == v.hub.owner
                && self.revision == v.hub.revision
                && v.hub.dirty.as_ref() == Some(&self.dirty)
                && self.dirty.generation == v.hub.generation
                && self.dirty.roster_revision == v.hub.roster_revision
                && self.body_hash.len() == 64
                && (1..=archive::MAX_BYTES).contains(&self.bytes),
            SUPERSEDED,
        )
    }

    pub(super) fn digest(&self) -> Outcome<String> {
        Ok(hash(&encode(&("goat2-hub-copy-v1", self))?))
    }

    pub(super) fn receipt(&self, replica: &str) -> Outcome<HubReceipt> {
        require(
            self.dirty.replicas.contains(replica),
            "unexpected Hub replica",
        )?;
        Ok(HubReceipt {
            generation: self.dirty.generation,
            revision: self.revision,
            roster_revision: self.dirty.roster_revision,
            operation: self.dirty.operation.clone(),
            fence: self.dirty.fence,
            digest: self.digest()?,
            replica: replica.into(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum BlockEncoding {
    Zstd,
    Raw,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub(super) enum Request {
    Probe {},
    Verify {},
    Reserve {},
    Offer {
        manifest: Manifest,
    },
    Block {
        operation: String,
        index: usize,
        digest: String,
        data: Option<Vec<u8>>,
    },
    /// Base64 (+ optional zstd) encoded block, sent only to peers advertising `hub/transfer_zstd/1`.
    BlockEncoded {
        operation: String,
        index: usize,
        digest: String,
        encoding: BlockEncoding,
        data_b64: String,
    },
    /// Proactive settings and history of the main bot, for a peer that advertises them.
    Proactive {
        operation: String,
        state: String,
    },
    Acknowledge {
        digest: String,
    },
    Complete {
        digest: String,
    },
    Stage {
        operation: String,
    },
    Activate {
        operation: String,
        digest: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResponseFrame {
    scope: Scope,
    reply: Reply,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub(super) enum Reply {
    Ok {},
    Incumbent {},
    Reserved {
        dirty: HubDirty,
        index: u64,
    },
    Next {
        index: usize,
    },
    Need {},
    Receipt {
        receipt: HubReceipt,
    },
    Staged {
        operation: String,
        digest: String,
        roster: Roster,
        main: String,
    },
}

pub(super) fn expect_ok(reply: Reply) -> Outcome<()> {
    require(matches!(reply, Reply::Ok {}), "missing Hub acknowledgment")
}

pub(super) fn decode(scope: &Scope, value: Value) -> Outcome<Request> {
    let message: Message =
        serde_json::from_value(value).map_err(|_| "invalid Hub transfer request")?;
    require(&message.scope == scope, "stale Hub request")?;
    Ok(message.request)
}

impl Scope {
    /// True when this scope (a request's) names a later point of the same record, between the
    /// same two machines, than `mine`: every counter moved forward or stayed, and one moved.
    fn ahead_of(&self, mine: &Scope) -> bool {
        self != mine
            && self.v == mine.v
            && self.cluster == mine.cluster
            && self.from == mine.from
            && self.to == mine.to
            && self.term >= mine.term
            && self.generation >= mine.generation
            && self.roster_revision >= mine.roster_revision
            && self.revision >= mine.revision
    }
}

/// The sender can be ahead of this machine: the owner commits a Hub entry and asks a learner at
/// once, and the learner applies the entry only when the commit reaches it, at the latest with the
/// next heartbeat (#6215: a timer claim right after a bot write found its receiver one revision
/// behind, left it out as unreachable and reserved an unprotected revision). Wait for this
/// machine to apply that far, bounded well inside the sender's reply budget
/// (`election_timeout_max`), then judge the request as before: its scope must still match
/// exactly. A request that is not ahead is judged at once.
async fn catch_up(host: &Host, mut v: View, peer: &str, request: &Value) -> Outcome<View> {
    let Some(theirs) = request
        .get("scope")
        .and_then(|scope| Scope::deserialize(scope).ok())
    else {
        return Ok(v);
    };
    if !theirs.ahead_of(&v.scope(peer, &v.me)) {
        return Ok(v);
    }
    let config = v.node.raft().config();
    let bound = std::time::Duration::from_millis(
        (2 * config.heartbeat_interval).min(config.election_timeout_max / 2),
    );
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        // Note what is applied before reading, so an entry applied after the read still wakes us.
        let seen = v
            .node
            .raft()
            .wait(Some(std::time::Duration::ZERO))
            .metrics(|_| true, "Hub applied entries")
            .await
            .map_err(|_| "Hub stopped")?
            .last_applied;
        v = View::read(host).await?;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if !theirs.ahead_of(&v.scope(peer, &v.me)) || remaining.is_zero() {
            return Ok(v);
        }
        if v.node
            .raft()
            .wait(Some(remaining))
            .metrics(|m| m.last_applied != seen, "Hub catch-up")
            .await
            .is_err()
        {
            return View::read(host).await;
        }
    }
}

pub(super) async fn call(host: &Host, v: &View, to: &str, request: Request) -> Outcome<Reply> {
    call_with_features(host, v, to, request)
        .await
        .map(|(reply, _)| reply)
}

pub(super) async fn call_with_features(
    host: &Host,
    v: &View,
    to: &str,
    request: Request,
) -> Outcome<(Reply, super::super::FleetHubFeatures)> {
    require(
        v.members.contains(to) && to != v.me,
        "unbound Hub recipient",
    )?;
    let scope = v.scope(&v.me, to);
    let value = serde_json::to_value(Message {
        scope: scope.clone(),
        request,
    })
    .map_err(|_| "invalid Hub request")?;
    let (response, features) = super::super::transfer_rpc(host, to, value).await?;
    let frame: ResponseFrame = serde_json::from_value(response).map_err(|_| "invalid Hub reply")?;
    let current = host.control_plane().node().ok_or("Hub stopped")?;
    require(
        frame.scope == scope
            && Arc::ptr_eq(&current, &v.node)
            && current.metrics_view().term == v.term,
        "stale Hub reply",
    )?;
    Ok((frame.reply, features))
}

/// Reusable scoped Hub transfer RPC session over a single Pen stream.
pub(super) struct Session {
    to: String,
    inner: super::super::TransferSession,
}

impl Session {
    pub(super) async fn open(host: &Host, v: &View, to: &str) -> Outcome<Self> {
        require(
            v.members.contains(to) && to != v.me,
            "unbound Hub recipient",
        )?;
        let inner = super::super::TransferSession::open(host, to).await?;
        Ok(Self {
            to: to.to_owned(),
            inner,
        })
    }

    pub(super) fn features(&self) -> super::super::FleetHubFeatures {
        self.inner.features()
    }

    pub(super) async fn call(&mut self, host: &Host, v: &View, request: Request) -> Outcome<Reply> {
        require(
            v.members.contains(&self.to) && self.to != v.me,
            "unbound Hub recipient",
        )?;
        let scope = v.scope(&v.me, &self.to);
        let value = serde_json::to_value(Message {
            scope: scope.clone(),
            request,
        })
        .map_err(|_| "invalid Hub request")?;
        let response = self.inner.call(host, value).await?;
        let frame: ResponseFrame =
            serde_json::from_value(response).map_err(|_| "invalid Hub reply")?;
        let current = host.control_plane().node().ok_or("Hub stopped")?;
        require(
            frame.scope == scope
                && Arc::ptr_eq(&current, &v.node)
                && current.metrics_view().term == v.term,
            "stale Hub reply",
        )?;
        Ok(frame.reply)
    }

    pub(super) async fn close(self) {
        self.inner.close().await;
    }
}

pub(in crate::bot::auto_hub) async fn receive(
    host: &Host,
    peer: &str,
    request: Value,
) -> Outcome<Value> {
    let v = View::read(host).await?;
    require(
        peer != v.me && v.members.contains(peer),
        "unbound Hub sender",
    )?;
    let v = catch_up(host, v, peer, &request).await?;
    require(
        peer != v.me && v.members.contains(peer),
        "unbound Hub sender",
    )?;
    let scope = v.scope(peer, &v.me);
    let reply = match decode(&scope, request)? {
        Request::Probe {} => {
            if v.me == v.hub.owner {
                active_roster(host, &v.hub)?;
                let gates = gates(host)?;
                require(
                    peer == v.leader
                        && gates.writes.try_write().is_ok()
                        && gates.claim.try_lock().is_ok(),
                    "Hub owner still draining",
                )?;
            }
            Reply::Ok {}
        }
        Request::Verify {} => {
            require(peer == v.leader, "Hub leader required")?;
            verify_copy(host, &v).await?;
            Reply::Ok {}
        }
        Request::Reserve {} => {
            require(peer == v.hub.owner && v.hub.ready(), "invalid Hub writer")?;
            let gates = gates(host)?;
            let _admission = gates.admission.lock().await;
            let index = reserve(host, &v, None)
                .await?
                .ok_or("missing independent Hub replica")?;
            let dirty = v
                .node
                .read(|s| s.hub.as_ref()?.dirty.clone())
                .await
                .ok_or("Hub write reservation missing")?;
            Reply::Reserved { dirty, index }
        }
        Request::Complete { digest } => {
            require(peer == v.hub.owner, "invalid Hub writer")?;
            complete(host, &v, &digest, None).await?
        }
        Request::Acknowledge { digest } => {
            require(peer == v.leader, "Hub leader required")?;
            Reply::Receipt {
                receipt: acknowledge(host, &v, &digest).await?,
            }
        }
        Request::Stage { operation } => {
            require(peer == v.leader, "Hub leader required")?;
            stage(host, &v, &operation).await?
        }
        Request::Activate { operation, digest } => {
            require(peer == v.leader, "Hub leader required")?;
            activate(host, &v, &operation, &digest).await?;
            Reply::Ok {}
        }
        request => incoming(host, peer, &scope, request).await?,
    };
    serde_json::to_value(ResponseFrame { scope, reply })
        .map_err(|_| "invalid Hub transfer reply".into())
}
