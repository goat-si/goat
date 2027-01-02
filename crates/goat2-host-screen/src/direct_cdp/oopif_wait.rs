//! Admitted cross-origin child frames for `ops_wait`, policy-checked via `FrameMap::admit`.

use super::super::scripts::PageWaitFrameRule;
use super::super::tab::TabHandle;
use super::{
    FrameMap, MAX_FRAME_DEPTH, MAX_FRAMES, MIN_EDGE, TREE_BUDGET, inherits_parent,
    is_fenced_frame_url,
};
use serde_json::{Value, json};
use tokio::time::Instant;

/// Admitted cross-origin child frame with its tab-viewport placement for in-page waits.
pub(crate) struct AdmittedWaitFrame {
    pub(crate) frame_id: String,
    pub(crate) handle: TabHandle,
    pub(crate) origin: String,
    pub(crate) url: String,
    pub(crate) admitted_subframes: Vec<PageWaitFrameRule>,
    pub(crate) offset_x: f64,
    pub(crate) offset_y: f64,
    pub(crate) scale: f64,
    pub(crate) clip: Option<[f64; 4]>,
}

/// Admitted cross-origin child frames policy-checked via `FrameMap::admit` for `ops_wait`.
pub(crate) async fn admitted_wait_frames(handle: &TabHandle) -> Vec<AdmittedWaitFrame> {
    let until = handle.deadline.min(Instant::now() + TREE_BUDGET);
    let Ok(Some(map)) = tokio::time::timeout_at(until, FrameMap::read(handle)).await else {
        return Vec::new();
    };
    if map.sessions.is_empty() {
        return Vec::new();
    }
    let metrics = handle.cdp("Page.getLayoutMetrics", json!({})).await.ok();
    let vp = |a, b| {
        metrics
            .as_ref()
            .and_then(|m| m.pointer(a).or_else(|| m.pointer(b)))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
    };
    let (vw, vh) = (
        vp(
            "/cssLayoutViewport/clientWidth",
            "/layoutViewport/clientWidth",
        ),
        vp(
            "/cssLayoutViewport/clientHeight",
            "/layoutViewport/clientHeight",
        ),
    );
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    let mut out = Vec::new();
    for frame_id in map.sessions.keys() {
        if out.len() >= MAX_FRAMES {
            break;
        }
        let (Some(scope), Some(node)) =
            (map.admit(frame_id, &blocked_hosts), map.nodes.get(frame_id))
        else {
            continue;
        };
        let Ok(parsed) = url::Url::parse(&node.url) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            continue;
        }
        let Some(bid) = handle
            .cdp("DOM.getFrameOwner", json!({"frameId": frame_id}))
            .await
            .ok()
            .and_then(|v| v["backendNodeId"].as_u64())
        else {
            continue;
        };
        let Ok(model) = handle
            .cdp("DOM.getBoxModel", json!({"backendNodeId": bid}))
            .await
        else {
            continue;
        };
        let Some(q) = model["model"]["content"]
            .as_array()
            .filter(|q| q.len() >= 8)
        else {
            continue;
        };
        let xs: Vec<f64> = [0, 2, 4, 6].iter().filter_map(|&i| q[i].as_f64()).collect();
        let ys: Vec<f64> = [1, 3, 5, 7].iter().filter_map(|&i| q[i].as_f64()).collect();
        if xs.len() != 4 || ys.len() != 4 {
            continue;
        }
        let (l, r) = (
            xs.iter().copied().fold(f64::INFINITY, f64::min),
            xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        let (t, b) = (
            ys.iter().copied().fold(f64::INFINITY, f64::min),
            ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        if r - l < MIN_EDGE || b - t < MIN_EDGE {
            continue;
        }
        let scale = model["model"]["width"]
            .as_f64()
            .filter(|&w| w > 0.0)
            .map_or(1.0, |w| (r - l) / w);
        let clip = match (vw, vh) {
            (Some(w), Some(h)) => Some([l.max(0.0), t.max(0.0), r.min(w), b.min(h)]),
            _ => Some([l, t, r, b]),
        };
        let origin = parsed.origin().ascii_serialization();
        let admitted_subframes = map
            .nodes
            .iter()
            .filter_map(|(cid, cn)| {
                if cid == frame_id
                    || cn.session_root.as_deref() != Some(frame_id.as_str())
                    || map.sessions.contains_key(cid)
                {
                    return None;
                }
                let mut cur = Some(cid.as_str());
                for _ in 0..MAX_FRAME_DEPTH {
                    let id = cur?;
                    if id == frame_id {
                        return Some(PageWaitFrameRule {
                            origin: Some(origin.clone()),
                            src: Some(cn.url.clone()),
                        });
                    }
                    let n = map.nodes.get(id)?;
                    if !inherits_parent(&n.url) && is_fenced_frame_url(&n.url, &blocked_hosts) {
                        return None;
                    }
                    cur = n.parent.as_deref();
                }
                None
            })
            .collect();
        out.push(AdmittedWaitFrame {
            frame_id: frame_id.clone(),
            handle: handle.scoped(scope),
            origin,
            url: node.url.clone(),
            admitted_subframes,
            offset_x: l,
            offset_y: t,
            scale,
            clip,
        });
    }
    out
}
