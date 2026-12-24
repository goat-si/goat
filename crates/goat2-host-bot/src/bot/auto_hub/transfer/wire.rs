use super::*;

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
