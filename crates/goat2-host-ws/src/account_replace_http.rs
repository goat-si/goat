//! Local-UI routes for replacing a computer in one step (#7089): save the request, follow it and
//! withdraw it. The Hub coordinator carries it out (goat2-host-bot, auto_hub/replacement.rs).
//!
//! Local only, by design: the request makes *this* computer the target, so only the person sitting at
//! it may start or stop it. Phones and peers have no route here.
use super::manage::{reject_if_deleting, remote_self_lockout_response};
use super::*;
use goat2_contracts::FleetSnapshot;
use goat2_host_mesh::device_replacement::{self as intent, DeviceReplacementIntent, Phase};

const UNREADABLE: &str = "The saved device replacement can't be read. Start it again.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ArmBody {
    prefer_make_hub: bool,
    #[serde(default)]
    replacing_node_id: Option<String>,
    #[serde(default)]
    expected_previous_hub_node_id: Option<String>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReplaceStatus {
    active: bool,
    phase: Option<Phase>,
    target_node_id: Option<String>,
    current_hub_node_id: Option<String>,
    replacing_node_id: Option<String>,
    /// The computer in "replacingNodeId", and no other one, is no longer needed by the Hub.
    can_retire_previous: bool,
    error: Option<String>,
}

fn hub_of(fleet: &FleetSnapshot) -> Option<&str> {
    fleet
        .control_plane
        .as_ref()
        .filter(|cp| !cp.superseded)?
        .home_node_id
        .as_deref()
}

/// The saved result alone never clears a computer for removal. The live record must show that the
/// Hub is elsewhere, that the old computer had joined it (its bots are not only on its own disk) and
/// that the record outlives its vote.
fn can_retire(request: &DeviceReplacementIntent, fleet: Option<&FleetSnapshot>) -> bool {
    let (Some(old), Some(fleet)) = (&request.replacing_node_id, fleet) else {
        return false;
    };
    let (Some(hub), Some(cp)) = (hub_of(fleet), &fleet.control_plane) else {
        return false;
    };
    request.phase == Phase::Completed
        && hub != old
        && cp
            .voter_node_ids
            .iter()
            .chain(&cp.learner_node_ids)
            .any(|id| id == old)
        && cp.voter_node_ids.iter().any(|id| id != old)
}

fn describe(
    saved: std::io::Result<Option<DeviceReplacementIntent>>,
    fleet: Option<&FleetSnapshot>,
    now_ms: u64,
) -> ReplaceStatus {
    let current_hub_node_id = fleet.and_then(hub_of).map(str::to_owned);
    let request = match saved {
        Ok(Some(request)) => request,
        Ok(None) => {
            return ReplaceStatus {
                current_hub_node_id,
                ..Default::default()
            };
        }
        Err(error) => {
            tracing::warn!(%error, "device replacement request unreadable");
            return ReplaceStatus {
                current_hub_node_id,
                error: Some(UNREADABLE.into()),
                ..Default::default()
            };
        }
    };
    // The coordinator records the end of a request that ran out, unless the Hub is off here.
    let ran_out =
        !request.phase.is_terminal() && !request.phase.is_moving() && request.is_expired(now_ms);
    ReplaceStatus {
        active: request.is_active(now_ms),
        can_retire_previous: can_retire(&request, fleet),
        phase: Some(if ran_out {
            Phase::Failed
        } else {
            request.phase
        }),
        target_node_id: Some(request.target_node_id),
        current_hub_node_id,
        replacing_node_id: request.replacing_node_id,
        error: if ran_out {
            Some(intent::EXPIRED.into())
        } else {
            request.last_error
        },
    }
}

fn status(state: &AccountHttpState, dir: &Path) -> ReplaceStatus {
    let fleet = state
        .host
        .as_ref()
        .and_then(|host| host.fleet())
        .and_then(Result::ok);
    describe(intent::load(dir), fleet.as_ref(), intent::now_ms())
}

fn refusal(status: StatusCode, error: &str, message: &str) -> Response {
    json_response(status, json!({ "error": error, "message": message }))
}

fn not_ready() -> Response {
    refusal(
        StatusCode::SERVICE_UNAVAILABLE,
        "not_ready",
        "This computer is still starting. Try again in a moment.",
    )
}

fn not_saved(error: std::io::Error) -> Response {
    tracing::warn!(%error, "device replacement request not saved");
    refusal(
        StatusCode::INTERNAL_SERVER_ERROR,
        "not_saved",
        "The device replacement couldn't be saved. Check the free disk space and try again.",
    )
}

async fn arm(state: &AccountHttpState, headers: &HeaderMap, body: Body) -> Response {
    let bytes = match read_bounded_body(headers, body, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(resp) => return *resp,
    };
    if let Some(resp) = remote_self_lockout_response() {
        return resp;
    }
    let Ok(asked) = serde_json::from_slice::<ArmBody>(&bytes) else {
        return refusal(
            StatusCode::BAD_REQUEST,
            "invalid_json",
            "request body must be valid JSON",
        );
    };
    let _guard = state.mutation_lock.lock().await;
    if let Some(resp) = reject_if_deleting(state).await {
        return resp;
    }
    let me = state.host.as_ref().and_then(|host| host.this_machine());
    let (Some(dir), Some(me)) = (&state.data_dir, me) else {
        return not_ready();
    };
    let request = intent::Request {
        target_node_id: me.node_id,
        prefer_make_hub: asked.prefer_make_hub,
        replacing_node_id: asked.replacing_node_id,
        expected_previous_hub_node_id: asked.expected_previous_hub_node_id,
    };
    match intent::arm(dir, request, intent::now_ms()) {
        Ok(_) => json_response(StatusCode::OK, status(state, dir)),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
            refusal(StatusCode::BAD_REQUEST, "invalid_node_id", &e.to_string())
        }
        Err(e) => not_saved(e),
    }
}

async fn cancel(state: &AccountHttpState, headers: &HeaderMap, body: Body) -> Response {
    if let Err(resp) = read_bounded_body(headers, body, MAX_BODY_BYTES).await {
        return *resp;
    }
    if let Some(resp) = remote_self_lockout_response() {
        return resp;
    }
    // Not behind the account lock, so a person can stop this during a slow sign-in.
    let Some(dir) = &state.data_dir else {
        return not_ready();
    };
    match intent::cancel(dir) {
        Ok(_) => json_response(StatusCode::OK, status(state, dir)),
        Err(e) => not_saved(e),
    }
}

fn unauthorized() -> Response {
    refusal(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "missing or invalid bearer token",
    )
}

pub(super) async fn post_arm(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut resp = if auth_ok(&headers, &state.ui_token) {
        arm(&state, &headers, body).await
    } else {
        unauthorized()
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

pub(super) async fn get_replace_status(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
) -> Response {
    let mut resp = match &state.data_dir {
        _ if !auth_ok(&headers, &state.ui_token) => unauthorized(),
        Some(dir) => json_response(StatusCode::OK, status(&state, dir)),
        None => not_ready(),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

pub(super) async fn post_cancel(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut resp = if auth_ok(&headers, &state.ui_token) {
        cancel(&state, &headers, body).await
    } else {
        unauthorized()
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

#[cfg(test)]
#[path = "account_replace_http_tests.rs"]
mod tests;
