//! Hub traffic uses a dedicated Pen RPC upgrade. The client supplies only a scope digest
//! until the peer independently checks its own binding and advertises fleet.hub/1.
//! No generic command, caller-supplied device identity or cached authorization is used.

use super::*;
use goat2_fleet::admission::DrainState;
use goat2_host_peer::peer::MESH_CAP_FLEET_HUB;
use goat2_host_peer::rpc::{FLEET_HUB_MAX_BYTES, valid_hub_request};

const DENIED: &str = "Fleet Hub authorization unavailable";
const TIMEOUT: Duration = Duration::from_secs(30);

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)?
        .as_str()
        .filter(|s| !s.is_empty() && *s == s.trim())
}

fn digest(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    h.update(b"goat2/fleet-hub/1\0");
    for part in parts {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part.as_bytes());
    }
    format!("{:x}", h.finalize())
}

/// Compare live daemon facts, including the local sign-in on a bound mesh. An
/// unavailable daemon, an incomplete response or a stale watch is never accountless.
fn pen_scope(
    ls: &Value,
    status: &Value,
    mesh: &str,
    here: &str,
    there: &str,
    noise: &str,
) -> Option<String> {
    if here == there
        || text(ls, "self")? != here
        || text(ls, "meshId")? != mesh
        || text(status, "meshId")? != mesh
        || status.get("deleting")?.as_bool()?
        || ls.get("saveError").is_some()
    {
        return None;
    }
    for member in ls.get("revoked")?.as_array()? {
        let node = text(member, "nodeId")?;
        if node == here || node == there {
            return None;
        }
    }
    let mut keys = HashMap::new();
    let mut noises = HashSet::new();
    for m in ls.get("members")?.as_array()? {
        let key = text(m, "noisePub")?;
        if !noises.insert(key) || keys.insert(text(m, "nodeId")?, key).is_some() {
            return None;
        }
    }
    if *keys.get(there)? != noise {
        return None;
    }
    let (a, b) = if here < there {
        (here, there)
    } else {
        (there, here)
    };
    let bound = status.get("bound")?.as_bool()?;
    let signed_in = status.get("signedIn")?.as_bool()?;
    let account = match ls.get("account") {
        None if !bound && !signed_in && status.get("accountId").is_none() => {
            digest(&["unbound", mesh])
        }
        Some(binding) if bound && signed_in => {
            let sub = text(binding, "sub")?;
            let owner = match binding.get("accountId") {
                Some(_) => text(binding, "accountId")?,
                None => sub,
            };
            let login = text(binding, "loginUrl")?;
            let key = binding.get("loginKey")?;
            if text(status, "accountId")? != owner
                || text(status, "sub")? != sub
                || text(status, "loginUrl")? != login
            {
                return None;
            }
            digest(&[
                "bound",
                mesh,
                owner,
                sub,
                login,
                text(key, "kid")?,
                text(key, "pub")?,
            ])
        }
        _ => return None,
    };
    Some(digest(&["pen", &account, a, keys.get(a)?, b, keys.get(b)?]))
}

#[derive(Clone, PartialEq, Eq)]
struct Route {
    mesh: String,
    local: String,
    node: String,
    device: String,
    noise: String,
}

impl Route {
    fn current(host: &dyn WsHost, access: &Arc<PeerAccess>, node: &str) -> Option<Self> {
        if !host.fleet_hub_enabled() || !Arc::ptr_eq(&host.memory()?.peer_access()?, access) {
            return None;
        }
        Self::bound(
            &host.pen_links()?,
            access,
            node,
            host.this_machine()?.node_id,
        )
    }

    fn bound(
        links: &Arc<PenLinks>,
        access: &PeerAccess,
        node: &str,
        local: String,
    ) -> Option<Self> {
        let mesh = access.fleet_hub_mesh(node)?;
        let device = links.bound_device_for_node(node)?;
        if links.local_pen_node_id() != access.self_id()
            || [&local, &device]
                .iter()
                .any(|s| s.trim().is_empty() || s.as_str() == "local" || s.trim() != s.as_str())
            || local == device
            || !links.is_authorized_bound_peer(node)
            || links.resolve_bound_device(&device).as_deref() != Some(node)
            || links.machine_enabled(&device) != Some(true)
            || links.machine_drain_state(&device) != DrainState::Active
            || links
                .alerts()
                .iter()
                .any(|a| a.holder.as_ref().is_some_and(|h| h.node_id == device))
        {
            return None;
        }
        let resolved = links.resolve_peer(node)?;
        if resolved.target.node_id != node
            || resolved.expect_device.as_ref() != Some(&device)
            || resolved.target.noise_pub.is_empty()
        {
            return None;
        }
        Some(Self {
            mesh,
            local,
            node: node.to_owned(),
            device,
            noise: resolved.target.noise_pub,
        })
    }

    fn matches_delivery(
        &self,
        access: &PeerAccess,
        delivery: &goat2_mesh::pen::ServiceIdentity,
    ) -> bool {
        delivery.self_id == access.self_id()
            && delivery.mesh == self.mesh
            && delivery.stream == goat2_host_peer::pen::SERVICE
            && delivery
                .caller()
                .is_some_and(|caller| caller.node_id == self.node && caller.noise_pub == self.noise)
    }

    async fn scope(&self, host: &dyn WsHost, access: &PeerAccess) -> Option<(String, u64)> {
        let dir = host.storage_measure_dir()?;
        let (ls, status) = tokio::try_join!(
            crate::identity::pen_ls(&dir),
            crate::identity::pen_request_within(
                &dir,
                json!({"op":"account.status"}),
                Duration::from_secs(3)
            ),
        )
        .ok()?;
        let here = access.self_id();
        let pen = pen_scope(&ls, &status, &self.mesh, here, &self.node, &self.noise)?;
        let (a, b) = if here < self.node.as_str() {
            (&self.local, &self.device)
        } else {
            (&self.device, &self.local)
        };
        Some((
            digest(&["devices", &pen, a, b]),
            status.get("acctGen")?.as_u64()?,
        ))
    }
}

/// One RPC socket's verified route. Only the WS upgrade constructs an inbound grant.
#[derive(Clone)]
pub struct FleetHubGrant {
    route: Route,
    access: Arc<PeerAccess>,
    changes: watch::Receiver<std::collections::BTreeSet<String>>,
    bindings: watch::Receiver<u64>,
    scope: String,
    epoch: u64,
}

tokio::task_local! {
    static INBOUND: FleetHubGrant;
}

impl FleetHubGrant {
    async fn open(host: &dyn WsHost, access: &Arc<PeerAccess>, node: &str) -> Option<Self> {
        let changes = access.subscribe_members();
        let bindings = host.pen_links()?.watch_bindings();
        let route = Route::current(host, access, node)?;
        let (scope, epoch) = route.scope(host, access).await?;
        let grant = Self {
            route,
            access: access.clone(),
            changes,
            bindings,
            scope,
            epoch,
        };
        grant.current(host).then_some(grant)
    }

    pub async fn negotiate(
        host: &dyn WsHost,
        access: &Arc<PeerAccess>,
        peer: &Peer,
        delivery: &goat2_mesh::pen::ServiceIdentity,
        scope: &str,
    ) -> Option<Self> {
        let grant = Self::open(host, access, &peer.node_id).await?;
        (grant.scope == scope && grant.route.matches_delivery(access, delivery)).then_some(grant)
    }

    pub fn current(&self, host: &dyn WsHost) -> bool {
        matches!(self.changes.has_changed(), Ok(false))
            && matches!(self.bindings.has_changed(), Ok(false))
            && Route::current(host, &self.access, &self.route.node).as_ref() == Some(&self.route)
    }

    /// Verify a paired client's Hub destination against both live Pen and the saved binding.
    pub async fn for_device(host: &dyn WsHost, device: &str) -> Option<Self> {
        let access = host.memory()?.peer_access()?;
        let node = host.pen_links()?.resolve_bound_device(device)?;
        let grant = Self::open(host, &access, &node).await?;
        (grant.route.device == device && grant.current(host)).then_some(grant)
    }

    /// Domain-separate the proof for a roster response. Never expose this value to the client.
    pub fn scope_digest(&self) -> &str {
        &self.scope
    }

    pub async fn verified(&self, host: &dyn WsHost) -> bool {
        self.current(host)
            && self
                .route
                .scope(host, &self.access)
                .await
                .is_some_and(|(scope, epoch)| scope == self.scope && epoch == self.epoch)
            && self.current(host)
    }

    /// Drop the operation on revocation even if the other side never responds.
    pub async fn revoked(&self, host: &dyn WsHost) {
        let mut changes = self.changes.clone();
        let mut bindings = self.bindings.clone();
        let lost_scope = async {
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if !self.verified(host).await {
                    return;
                }
            }
        };
        tokio::select! {
            _ = changes.changed() => {},
            _ = bindings.changed() => {},
            _ = lost_scope => {},
        }
    }

    pub async fn dispatch(
        &self,
        host: &dyn WsHost,
        peer: &Peer,
        request: PeerRpcRequest,
    ) -> PeerRpcResponse {
        INBOUND
            .scope(
                self.clone(),
                host.handle_peer_rpc_with_access(peer, request, &self.access),
            )
            .await
    }
}

fn refused(id: String) -> PeerRpcResponse {
    PeerRpcResponse::err(
        id,
        ErrorCode::PermissionDenied,
        "not_allowed",
        DENIED,
        false,
    )
}

pub(super) async fn receive(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    id: String,
    v: u8,
    scope: String,
    request: Value,
) -> PeerRpcResponse {
    let Ok(grant) = INBOUND.try_with(Clone::clone) else {
        return refused(id);
    };
    if v != 1
        || !valid_hub_request(&request)
        || scope != grant.scope
        || peer.node_id != grant.route.node
        || !access.is_some_and(|a| Arc::ptr_eq(a, &grant.access))
        || !grant.verified(host).await
    {
        return refused(id);
    }
    let result = host
        .bot_runtime()
        .fleet_hub_request(host, &grant.route.device, request)
        .await;
    if !grant.verified(host).await {
        return refused(id);
    }
    match result {
        Ok(value) if bounded(&value) => {
            PeerRpcResponse::ok(id, json!({"v":1,"scope":scope,"reply":value}))
        }
        _ => PeerRpcResponse::err(
            id,
            ErrorCode::FailedPrecondition,
            "hub_refused",
            "Fleet Hub request declined",
            false,
        ),
    }
}

fn bounded(value: &Value) -> bool {
    serde_json::to_vec(value).is_ok_and(|b| b.len() <= FLEET_HUB_MAX_BYTES)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    v: u8,
    scope: String,
    reply: Value,
}

async fn hub_handshake(
    service: &RemoteDispatchService,
    node: &str,
    device: &str,
    scope: &str,
) -> Result<PeerRpcClient, &'static str> {
    let client = peer_handshake::open_scoped_peer_rpc(service, node, Some(scope))
        .await
        .map_err(|_| "Fleet Hub handshake unavailable")?;
    if client.peer_device_id != device
        || client.peer_node_id != node
        || !client.supports(MESH_CAP_FLEET_HUB)
    {
        return Err(DENIED);
    }
    Ok(client)
}

/// A fresh authenticated RPC, including the first contact with an unjoined desktop.
pub async fn fleet_hub_rpc(host: &Host, device_id: &str, request: Value) -> Result<Value, String> {
    fleet_hub_rpc_with_features(host, device_id, request)
        .await
        .map(|(reply, _)| reply)
}

/// Local information from the authenticated hello on this exact RPC. Kept
/// outside the wire reply so strict older Hub readers can still be probed.
#[derive(Clone, Copy)]
pub struct FleetHubFeatures {
    pub boards: bool,
}

impl FleetHubFeatures {
    fn from_client(client: &PeerRpcClient) -> Self {
        Self {
            boards: client.supports(goat2_host_peer::peer::MESH_CAP_BOARD),
        }
    }
}

pub async fn fleet_hub_rpc_with_features(
    host: &Host,
    device_id: &str,
    request: Value,
) -> Result<(Value, FleetHubFeatures), String> {
    if !valid_hub_request(&request) {
        return Err("Invalid Fleet Hub request".into());
    }
    let operation = async {
        let access = host.inner.secrets.memory().peer_access().ok_or(DENIED)?;
        let node = host
            .inner
            .mesh
            .pen_links()
            .and_then(|l| l.resolve_bound_device(device_id))
            .ok_or(DENIED)?;
        let grant = FleetHubGrant::open(host, &access, &node)
            .await
            .ok_or(DENIED)?;
        if grant.route.device != device_id {
            return Err(DENIED);
        }
        let send = async {
            let client = hub_handshake(
                host.inner.mesh.remote_dispatch(),
                &node,
                device_id,
                &grant.scope,
            )
            .await?;
            if !grant.verified(host).await {
                return Err(DENIED);
            }
            let features = FleetHubFeatures::from_client(&client);
            let body = PeerRpcBody::FleetHub {
                v: 1,
                scope: grant.scope.clone(),
                request,
            };
            let (response, sender, _) = send_peer_rpc(client, body)
                .await
                .map_err(|_| "Fleet Hub reply unavailable")?;
            if sender != node
                || !response.ok
                || response.error.is_some()
                || !grant.verified(host).await
            {
                return Err(DENIED);
            }
            let reply: Reply =
                serde_json::from_value(response.value.ok_or(DENIED)?).map_err(|_| DENIED)?;
            if reply.v != 1 || reply.scope != grant.scope || !bounded(&reply.reply) {
                return Err(DENIED);
            }
            Ok((reply.reply, features))
        };
        tokio::select! {
            biased;
            _ = grant.revoked(host) => Err(DENIED),
            result = send => result,
        }
    };
    tokio::time::timeout(TIMEOUT, operation)
        .await
        .unwrap_or(Err("Fleet Hub request timed out"))
        .map_err(str::to_owned)
}

#[cfg(test)]
#[path = "fleet_hub_tests.rs"]
mod tests;
