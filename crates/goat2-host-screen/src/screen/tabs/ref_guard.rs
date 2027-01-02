//! Element handles stay local to the host. Only the frame and node ids cross the relay.
use super::*;
use crate::direct_cdp::{oopif::OOPIF_ID_OFFSET, pierce::CLOSED_SHADOW_ID_OFFSET};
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

/// How far an element may drift, in CSS pixels: the digits of a clock differ in width.
const MAX_DRIFT: f64 = 4.0;
/// How far a clock may be from the time that passed, in seconds.
const MAX_CLOCK_ERROR: f64 = 2.0;

#[derive(Clone)]
pub(super) struct RefGuard {
    request: Arc<ScreenTabRequest>,
    seen: Arc<SeenPage>,
    read_at: Instant,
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

/// A time of day or a duration, as a clock shows it, and what stands before and after it.
static CLOCK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(^|[^0-9:])([0-9]{1,2}):([0-5][0-9]):([0-5][0-9])($|[^0-9:])")
        .expect("a valid pattern")
});

/// What an observation says, with the times in its words set apart.
struct SeenPage {
    /// All but the times and the places.
    said: u64,
    /// Whether the read has a count of the changes of the document. Desktop sends none.
    is_counted: bool,
    rows: Vec<Row>,
}

struct Row {
    node: Option<Node>,
    parent: Option<Node>,
    /// The page script cannot watch a closed shadow root, so nothing there is known to be a clock.
    is_watched: bool,
    /// The times in its words, in seconds.
    times: Vec<i64>,
    /// No other row says the same words with another time, as the entries of a log do.
    is_clock: bool,
    /// Left, top, width and height.
    bounds: [f64; 4],
}

impl SeenPage {
    /// Ignores delivery counters and request metadata. Use the same filters and limits on both reads.
    fn read(page: &Value) -> Self {
        let mut said = DefaultHasher::new();
        // The page script counts every change of the document but the ticks of a clock. That covers what no row says.
        for key in [
            "surfaceGeneration",
            "domGeneration",
            "frameGenerations",
            "url",
            "frames",
            "dialog",
        ] {
            page.get(key).hash(&mut said);
        }
        // The first times seen with the same words, and whether all others are the same.
        let mut times_of: HashMap<String, (Vec<i64>, bool)> = HashMap::new();
        let mut rows = Vec::new();
        for element in page["elements"].as_array().into_iter().flatten() {
            let mut calm = String::new();
            let mut times = Vec::new();
            for (name, value) in element.as_object().into_iter().flatten() {
                match (name.as_str(), value.as_str()) {
                    ("name" | "text", Some(words)) => {
                        times.extend(times_in(words));
                        calm.push_str(&CLOCK.replace_all(words, "${1}0:00:00${5}"));
                        calm.push('\n');
                        name.hash(&mut said);
                    }
                    ("bounds" | "states", _) => {}
                    _ => (name, value).hash(&mut said),
                }
            }
            calm.hash(&mut said);
            // A credential fill first clicks the observed field. Focus alone does
            // not change its identity, and can add an otherwise absent states array.
            for flag in element["states"].as_array().into_iter().flatten() {
                if flag != "focused" {
                    flag.hash(&mut said);
                }
            }
            let (first, are_equal) = times_of
                .entry(calm.clone())
                .or_insert_with(|| (times.clone(), true));
            *are_equal &= *first == times;
            let bounds = ["x", "y", "width", "height"]
                .map(|side| element["bounds"][side].as_f64().unwrap_or_default());
            let row = Row {
                node: node(element, "backendNodeId"),
                parent: node(element, "parentBackendNodeId"),
                is_watched: element["backendNodeId"]
                    .as_u64()
                    .is_some_and(|id| !(CLOSED_SHADOW_ID_OFFSET..OOPIF_ID_OFFSET).contains(&id)),
                times,
                is_clock: false,
                bounds,
            };
            rows.push((calm, row));
        }
        let rows = rows.into_iter().map(|(calm, row)| Row {
            is_clock: times_of[&calm].1,
            ..row
        });
        Self {
            rows: rows.collect(),
            said: said.finish(),
            is_counted: !page["domGeneration"].is_null(),
        }
    }

    /// Whether nothing but one clock changed some seconds later, and that clock is no part of a
    /// target, optionally tolerating a uniform viewport scroll translation `(dx, dy)` across all
    /// rows when a human performed a scroll-only gesture without mutating the page.
    fn holds_with_scroll(
        &self,
        live: &Self,
        passed: f64,
        targets: &[Node],
        allow_uniform_scroll: bool,
    ) -> bool {
        // Without a count nothing tells a clock from another item, so the rows must be the same.
        let max_drift = if self.is_counted { MAX_DRIFT } else { 0.0 };
        let is_near = |was: f64, is: f64| (was - is).abs() <= max_drift;
        let (dx, dy) = if allow_uniform_scroll
            && !self.rows.is_empty()
            && self.rows.len() == live.rows.len()
        {
            (
                live.rows[0].bounds[0] - self.rows[0].bounds[0],
                live.rows[0].bounds[1] - self.rows[0].bounds[1],
            )
        } else {
            (0.0, 0.0)
        };
        let mut in_targets: std::collections::HashSet<&Node> = targets.iter().collect();
        let mut tick = None;
        self.said == live.said
            && self.rows.len() == live.rows.len()
            && self.rows.iter().zip(&live.rows).all(|(was, is)| {
                // Rows come after the row they are in.
                if was
                    .parent
                    .as_ref()
                    .is_some_and(|row| in_targets.contains(row))
                {
                    in_targets.extend(&was.node);
                }
                let left = is_near(was.bounds[0] + dx, is.bounds[0]);
                let top = is_near(was.bounds[1] + dy, is.bounds[1]);
                let width = is_near(was.bounds[2], is.bounds[2]);
                let height = is_near(was.bounds[3], is.bounds[3]);
                if was.times == is.times {
                    return left && top && width && height;
                }
                let is_target = was
                    .node
                    .as_ref()
                    .is_some_and(|node| in_targets.contains(node));
                let mut times = was.times.iter().zip(&is.times);
                // The digits of a clock differ in width, so its box may change sideways.
                self.is_counted
                    && top
                    && height
                    && was.is_watched
                    && was.is_clock
                    && is.is_clock
                    && !is_target
                    && was.times.len() == is.times.len()
                    && times.all(|(was, is)| {
                        was == is
                            || *tick.get_or_insert((*was, *is)) == (*was, *is)
                                && has_ticked(*was, *is, passed)
                    })
            })
    }
}

fn node(element: &Value, id: &str) -> Option<Node> {
    let frame = element["frameId"].as_str().map(str::to_owned);
    Some((frame, element[id].as_u64()?))
}

fn times_in(words: &str) -> impl Iterator<Item = i64> {
    CLOCK.captures_iter(words).map(|time| {
        let part = |at: usize| time[at].parse::<i64>().unwrap_or_default();
        part(2) * 3_600 + part(3) * 60 + part(4)
    })
}

/// Whether a clock went on by the time that passed, or a countdown went back by it.
fn has_ticked(was: i64, is: i64, passed: f64) -> bool {
    ((is - was).abs() as f64 - passed).abs() <= MAX_CLOCK_ERROR
}

impl RefGuard {
    pub(super) fn issued(
        mut request: ScreenTabRequest,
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
        if let ScreenTabRequest::Observe { internal, .. } = &mut request {
            *internal = Some(true);
        }
        Self {
            request: Arc::new(request),
            seen: Arc::new(SeenPage::read(page)),
            read_at: Instant::now(),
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

/// Turn-less co-browsing precheck executed before dispatching any call targeting a resolved tab:
/// - While `inUse == true`: read-only/wait calls block up to 25s (signaling `agentWaiting: true`);
///   mutating calls fail immediately with `browser_control_paused`.
/// - After human mutations (`deeds > known`): first non-read action fails once with
///   `browser_page_used` requiring fresh observation.
/// - After scroll-only (`deeds == known && scroll_gen > known_scroll_gen`): raw `(x, y)`
///   coordinate clicks fail with `stale_reference` while valid DOM refs remain allowed.
pub(super) async fn cobrowsing_precheck(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    tab: &ScreenTabRef,
    method: TabMethod,
    args: &Value,
    deadline: Instant,
) -> Result<Option<u64>, Value> {
    use crate::screen::cobrowsing::{
        AgentCallClass, AgentGateDecision, CODE_CONTROL_PAUSED, CODE_PAGE_USED,
    };
    let Some(hub) = port.cobrowsing() else {
        return Ok(None);
    };
    let tab_id = tab.tab_id.as_str();
    if method == TabMethod::Claim {
        let snap = hub.raw_snapshot(thread, tab_id);
        if snap.local_desktop_owned
            && !snap.checkout_locked
            && !snap.explicit_signin_handover
            && !snap.user_dialog_open
            && !snap.user_file_picker_open
        {
            return Ok(Some(snap.turn));
        }
    }
    let is_read_wait = method.is_cobrowsing_read_wait(args);
    let class = if is_read_wait {
        AgentCallClass::ReadWait
    } else {
        AgentCallClass::Mutating
    };
    let uses_raw_coords = has_raw_point_target(args);

    let control_paused = || {
        let mut body = refused(
            CODE_CONTROL_PAUSED,
            "The person is currently using this browser tab; nothing was sent.",
            refusal_step(CODE_CONTROL_PAUSED),
        );
        if let Some(err) = body.get_mut("error").and_then(Value::as_object_mut) {
            err.insert("nothingSent".into(), Value::Bool(true));
            err.insert("retryable".into(), Value::Bool(true));
        }
        body
    };

    loop {
        let (decision, turn) = hub.check_agent_call(thread, tab_id, class, uses_raw_coords);
        match decision {
            AgentGateDecision::Allow => {
                return Ok(Some(turn));
            }
            AgentGateDecision::WaitForReturn { .. } => {
                if !hub.wait_for_return(thread, tab_id, deadline).await {
                    return Err(control_paused());
                }
            }
            AgentGateDecision::ControlPaused => {
                return Err(control_paused());
            }
            AgentGateDecision::PageUsed => {
                let mut body = refused(
                    CODE_PAGE_USED,
                    "The person interacted with this page since your last observation; nothing was sent.",
                    refusal_step(CODE_PAGE_USED),
                );
                if let Some(err) = body.get_mut("error").and_then(Value::as_object_mut) {
                    err.insert("nothingSent".into(), Value::Bool(true));
                }
                return Err(body);
            }
            AgentGateDecision::StaleCoordinates => {
                return Err(refused(
                    "stale_reference",
                    "The page was scrolled by the person since your last observation or screenshot; raw (x, y) coordinates are no longer valid. Nothing was sent.",
                    "Call tab.observe() or tab.screenshot() to get fresh coordinates, or target an element by DOM ref.",
                ));
            }
        }
    }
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
    let (tab_id, request, seen, targets) = {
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
        let mut targets = Vec::new();
        for item in refs(args) {
            let node = key(item).ok_or_else(stale)?;
            if item.get("targetId").is_some_and(|t| t != id)
                || item["observationId"] != snapshot.observation_id
                || guard.issued.get(&node).copied()
                    != Some(item["generation"].as_u64().ok_or_else(stale)?)
            {
                return Err(stale());
            }
            targets.push(node);
        }
        let seen = (guard.seen.clone(), guard.read_at);
        (
            stored.tab.tab_id.as_str().to_owned(),
            guard.request.clone(),
            seen,
            targets,
        )
    };
    let live = send_and_unwrap(port, thread, (*request).clone(), deadline, false)
        .await
        .map_err(|(error, _)| error)?;
    let (seen, read_at) = seen;
    let allow_uniform_scroll = port
        .cobrowsing()
        .is_some_and(|hub| hub.is_scroll_only_since_observe(thread, &tab_id));
    let is_same = seen.holds_with_scroll(
        &SeenPage::read(&live.value),
        read_at.elapsed().as_secs_f64(),
        &targets,
        allow_uniform_scroll,
    );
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
    if !is_same {
        snapshot.guard = None;
        // An invalidated delta must be followed by a full set of fresh handles.
        snapshot.truncated = true;
        return Err(stale());
    }
    Ok(())
}
