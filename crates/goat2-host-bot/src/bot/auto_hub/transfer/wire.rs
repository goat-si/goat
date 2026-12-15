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
    let scope = v.scope(peer, &v.me);
    let reply = match decode(&scope, request)? {
        Request::Probe {} => {
            if v.me == v.hub.owner {
                active_roster(host, &v.hub)?;
                require(
                    peer == v.leader && gates(host)?.writes.try_write().is_ok(),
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
