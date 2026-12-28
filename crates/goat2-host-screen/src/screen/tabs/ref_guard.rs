//! Element handles stay local to the host. Only the frame and node ids cross the relay.
use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};

type TabBindings = Mutex<super::super::child::Bindings>;

/// A cell can stop during dispatch or while its reply is being written.
/// All steps of a batch address one real tab and share a single reply.
pub(in crate::screen) struct PendingMutation<'a> {
    tabs: &'a TabBindings,
    dispatching: Option<String>,
    awaiting_delivery: Option<String>,
    verified: Option<String>,
}

impl<'a> PendingMutation<'a> {
    pub(super) fn new(tabs: &'a TabBindings) -> Self {
        Self {
            tabs,
            dispatching: None,
            awaiting_delivery: None,
            verified: None,
        }
    }

    pub(super) fn arm(&mut self, tab: &ScreenTabRef) {
        self.dispatching = Some(tab.tab_id.as_str().to_owned());
    }

    pub(super) fn answered(&mut self, method: TabMethod, frame: &Value, body: &Value) {
        // No receipt can resolve a possibly committed effect. Only a fresh
        // observation in a later reply or closing the tab can do that.
        if body["error"]["safety"]["possibleCommit"] == true {
            return;
        }
        let dispatched = self.dispatching.take();
        if body.get("result").is_none() {
            return;
        }
        if dispatched.is_some() {
            self.awaiting_delivery = dispatched;
        }
        if matches!(method, TabMethod::Observe | TabMethod::Close)
            && let Some(id) = frame["targetRef"]["id"].as_str()
        {
            self.verified = self
                .tabs
                .lock()
                .unwrap()
                .tabs
                .get(id)
                .map(|tab| tab.tab.tab_id.as_str().to_owned());
        }
    }

    pub(in crate::screen) fn delivered(mut self) {
        self.awaiting_delivery = None;
        if let Some(id) = self.verified.take() {
            self.tabs.lock().unwrap().unverified_actions.remove(&id);
        }
    }
}

impl Drop for PendingMutation<'_> {
    fn drop(&mut self) {
        if let Some(id) = self
            .dispatching
            .take()
            .or_else(|| self.awaiting_delivery.take())
        {
            self.tabs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .unverified_actions
                .insert(id);
        }
    }
}

type Node = (Option<String>, u64);

#[derive(Clone)]
pub(super) struct RefGuard {
    request: Arc<ScreenTabRequest>,
    signature: u64,
    // A delta reuses the previous handle for each unchanged row, updating its observation id.
    issued: HashMap<Node, u64>,
}

fn key(item: &Value) -> Option<Node> {
    let node = parse_element_ref(item)?;
    Some((
        node.frame_id.map(|s| s.as_str().to_owned()),
        node.backend_node_id,
    ))
}

// Ignore delivery counters and request metadata. Use the same filters and limits on both reads.
fn signature(page: &Value) -> u64 {
    let mut state = DefaultHasher::new();
    for key in [
        "surfaceGeneration",
        "domGeneration",
        "frameGenerations",
        "url",
        "frames",
        "dialog",
    ] {
        page.get(key).hash(&mut state);
    }
    // A credential fill first clicks the observed field. Focus alone does
    // not change its identity, and can add an otherwise absent states array.
    for element in page["elements"].as_array().into_iter().flatten() {
        if let Some(fields) = element.as_object() {
            for (name, value) in fields {
                if name != "states" {
                    (name, value).hash(&mut state);
                }
            }
        }
        for flag in element["states"].as_array().into_iter().flatten() {
            if flag != "focused" {
                flag.hash(&mut state);
            }
        }
    }
    state.finish()
}

impl RefGuard {
    pub(super) fn issued(
        request: ScreenTabRequest,
        page: &Value,
        delivered: &Value,
        snapshot: &StoredTabObservation,
        previous: Option<&Self>,
    ) -> Self {
        let mut issued = HashMap::new();
        if delivered["deltaOnly"] == true
            && let Some(old) = previous
        {
            for row in &snapshot.rows {
                if row.shown
                    && let Some(generation) = old.issued.get(&row.key)
                {
                    issued.insert(row.key.clone(), *generation);
                }
            }
        }
        for entry in delivered["elements"].as_array().into_iter().flatten() {
            if let Some(node) = key(&entry["ref"]) {
                issued.insert(node, snapshot.generation);
            }
        }
        Self {
            request: Arc::new(request),
            signature: signature(page),
            issued,
        }
    }
}

fn stale() -> Value {
    refused(
        "stale_ref",
        "The page or element has changed since observation. No action was sent.",
        "Call tab.observe() and choose a fresh element ref.",
    )
}

fn refs(args: &Value) -> impl Iterator<Item = &Value> {
    ["ref", "clickedRef", "sourceRef", "destinationRef"]
        .into_iter()
        .filter_map(|k| args.get(k))
        .chain(
            [args, &args["condition"]]
                .into_iter()
                .filter_map(|v| v.get("target"))
                .filter_map(|target| target.get("elementRef").or_else(|| target.get("ref"))),
        )
        .chain(args["condition"].get("ref"))
}

pub(super) async fn verify(
    tabs: &TabBindings,
    id: &str,
    method: TabMethod,
    args: &Value,
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    deadline: Instant,
) -> Result<(), Value> {
    let (request, expected) = {
        let table = tabs.lock().unwrap();
        let stored = table.tabs.get(id).ok_or_else(stale)?;
        if method.effecting()
            && !matches!(method, TabMethod::Close | TabMethod::Unroute)
            && table
                .unverified_actions
                .contains(stored.tab.tab_id.as_str())
        {
            return Err(refused(
                "observation_required",
                "The previous action may have taken effect. No further action was sent.",
                "Call tab.observe() and check the current page before deciding whether to retry.",
            ));
        }
        if refs(args).next().is_none() {
            return Ok(());
        }
        let snapshot = stored.last_observation.as_ref().ok_or_else(stale)?;
        let guard = snapshot.guard.as_ref().ok_or_else(stale)?;
        for item in refs(args) {
            let node = key(item).ok_or_else(stale)?;
            if item.get("targetId").is_some_and(|t| t != id)
                || item["observationId"] != snapshot.observation_id
                || guard.issued.get(&node).copied()
                    != Some(item["generation"].as_u64().ok_or_else(stale)?)
            {
                return Err(stale());
            }
        }
        (guard.request.clone(), guard.signature)
    };
    let live = send_and_unwrap(port, thread, (*request).clone(), deadline, false)
        .await
        .map_err(|(error, _)| error)?;
    let mut table = tabs.lock().unwrap();
    let snapshot = table
        .tabs
        .get_mut(id)
        .and_then(|t| t.last_observation.as_mut())
        .ok_or_else(stale)?;
    if !snapshot
        .guard
        .as_ref()
        .is_some_and(|g| Arc::ptr_eq(&request, &g.request))
    {
        return Err(stale());
    }
    if signature(&live.value) != expected {
        snapshot.guard = None;
        // An invalidated delta must be followed by a full set of fresh handles.
        snapshot.truncated = true;
        return Err(stale());
    }
    Ok(())
}
