//! `pull_request.list` with `scope: "search"`: a bounded cross-repository forge search for the
//! calling agent thread (lane L5, docs/design/forge-cross-repo-search.md). Outside MCP clients are
//! refused before this runs (`check_outside_client_policy`): search reaches everything the host's
//! forge credential can see, not only GOAT's own links.
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::*;
use crate::forge::ForgeError;
use crate::forge::host::PullRequestSearchInput;

const DEFAULT_LIMIT: u8 = 20;
const MAX_CURSOR_CHARS: usize = 16 * 1024;

fn relation(value: Option<&str>) -> Option<goat2_contracts::PullRequestSearchRelation> {
    use goat2_contracts::PullRequestSearchRelation as R;
    Some(match value.unwrap_or("involved") {
        "involved" => R::Involved,
        "authored" => R::Authored,
        "review-requested" => R::ReviewRequested,
        "assigned" => R::Assigned,
        "all" => R::All,
        _ => return None,
    })
}

fn state(states: Option<&Vec<String>>) -> Option<goat2_contracts::PullRequestListState> {
    use goat2_contracts::PullRequestListState as S;
    let states = states.map(Vec::as_slice).unwrap_or_default();
    match states {
        [] => Some(S::Open),
        [one] => match one.trim().to_ascii_lowercase().as_str() {
            "open" => Some(S::Open),
            "closed" => Some(S::Closed),
            "merged" => Some(S::Merged),
            "all" => Some(S::All),
            _ => None,
        },
        // GitHub search takes one state. Every state together is "all"; any other union is refused
        // rather than widened.
        many => {
            let named: std::collections::BTreeSet<String> =
                many.iter().map(|s| s.trim().to_ascii_lowercase()).collect();
            let every: std::collections::BTreeSet<String> =
                ["closed", "merged", "open"].map(String::from).into();
            (named == every).then_some(S::All)
        }
    }
}

/// The frame bounds of `pull_request_search` (goat2-contracts `closed_pr_search`), so an agent gets
/// `invalid_params` instead of a forge error for a malformed request.
fn frame_for(args: &PullRequestListArgs, cwd: &str) -> Result<Value, String> {
    let relation = relation(args.relation.as_deref())
        .ok_or("relation must be involved, authored, review-requested, assigned or all")?;
    let state = state(args.states.as_ref())
        .ok_or("search takes one state, or open, closed and merged together for all")?;
    let mut frame = json!({"type":"pull_request_search","reqId":"mcp","clientRequestId":"mcp","cwd":cwd,
        "relation":relation,"state":state,"limit":args.limit.unwrap_or(DEFAULT_LIMIT)});
    if let Some(host) = &args.host {
        frame["host"] = json!(host);
    }
    if let Some(repositories) = &args.repositories {
        frame["repositories"] = json!(repositories);
    }
    if let Some(organizations) = &args.organizations {
        frame["organizations"] = json!(organizations);
    }
    if let Some(query) = args
        .query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        frame["query"] = json!(query);
    }
    if let Some(cursor) = &args.cursor {
        let decoded = (cursor.len() <= MAX_CURSOR_CHARS)
            .then(|| URL_SAFE_NO_PAD.decode(cursor.trim()).ok())
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .ok_or("Invalid cursor.")?;
        frame["cursor"] = decoded;
    }
    Ok(frame)
}

fn search_error(error: ForgeError) -> SurfaceResult {
    match error {
        ForgeError::BadRequest => invalid_params(
            "Invalid pull request search (a cursor from another search, account or host is refused).",
        ),
        ForgeError::PayloadTooLarge => invalid_params(
            "Too many pull requests share one update time to page past them; narrow the search.",
        ),
        ForgeError::Unauthenticated => SurfaceResult::err(
            ErrorCode::Unauthenticated,
            "authentication_required",
            "Forge authentication required. Sign in with `gh auth login` on this host (or set GH_TOKEN), then retry.",
            false,
        ),
        ForgeError::Forbidden => SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "forbidden",
            "The forge refused this search for the signed-in account.",
            false,
        ),
        other => forge_error_to_surface(other.into()),
    }
}

pub(super) async fn handle(
    host: &Host,
    caller: &Caller,
    args: PullRequestListArgs,
) -> SurfaceResult {
    if args.thread_id.is_some() {
        return invalid_params("threadId does not apply to scope \"search\".");
    }
    let Some(cwd) = host
        .store()
        .card(&caller.thread_id)
        .and_then(|card| card.effective_cwd)
        .filter(|cwd| Path::new(cwd).is_absolute())
    else {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "precondition_failed",
            "Pull request search runs from the calling thread's workspace, and this thread has none.",
            false,
        );
    };
    let frame = match frame_for(&args, &cwd) {
        Ok(frame) => frame,
        Err(message) => return invalid_params(message),
    };
    let Ok(goat2_contracts::ClientFrame::PullRequestSearch {
        host: forge_host,
        relation,
        state,
        repositories,
        organizations,
        query,
        limit,
        cursor,
        ..
    }) = serde_json::from_value::<goat2_contracts::ClientFrame>(frame)
    else {
        return invalid_params(
            "Invalid search: at most 25 owner/name repositories, 10 organizations, 200 characters of text and limit 1-50; relation all needs a repository or organization.",
        );
    };
    let page = match host
        .forge()
        .pull_request_search(PullRequestSearchInput {
            cwd: PathBuf::from(&cwd),
            host: forge_host,
            relation,
            state,
            repositories,
            organizations,
            query,
            limit,
            cursor,
            refresh: false,
        })
        .await
    {
        Ok(page) => page,
        Err(error) => return search_error(error),
    };
    let next_cursor = match &page.next_cursor {
        Some(cursor) => match serde_json::to_vec(cursor) {
            Ok(bytes) => json!(URL_SAFE_NO_PAD.encode(bytes)),
            Err(_) => return forge_error_to_surface(ForgeError::Transport.into()),
        },
        None => Value::Null,
    };
    let items: Vec<Value> = page
        .items
        .iter()
        .map(|summary| {
            json!({
                "url": &summary.url,
                "host": &summary.host,
                "repository": &summary.repository,
                "number": summary.number,
                "state": &summary.state,
                "title": &summary.title,
                "pullRequest": summary,
            })
        })
        .collect();
    SurfaceResult::ok(json!({
        "scope": "search",
        "query": page.query,
        "pullRequests": items,
        "items": items,
        "truncated": page.truncated,
        "unresolved": page.unresolved.unwrap_or_default(),
        "nextCursor": next_cursor,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> PullRequestListArgs {
        serde_json::from_value(value).unwrap()
    }

    fn decode(frame: Value) -> Option<goat2_contracts::ClientFrame> {
        serde_json::from_value(frame).ok()
    }

    #[test]
    fn search_arguments_map_to_a_bounded_frame() {
        let frame = frame_for(
            &args(json!({"scope":"search","relation":"assigned","states":["merged"],"query":"  login  ","organizations":["acme"],"limit":5})),
            "/work",
        )
        .unwrap();
        assert_eq!(frame["relation"], "assigned");
        assert_eq!(frame["state"], "merged");
        assert_eq!(frame["query"], "login");
        assert_eq!(frame["limit"], 5);
        assert!(decode(frame).is_some());
        let defaults = frame_for(&args(json!({"scope":"search"})), "/work").unwrap();
        assert_eq!(
            (
                defaults["relation"].as_str(),
                defaults["state"].as_str(),
                defaults["limit"].as_u64()
            ),
            (Some("involved"), Some("open"), Some(20))
        );
        assert_eq!(
            frame_for(&args(json!({"states":["all"]})), "/w").unwrap()["state"],
            "all"
        );
        assert!(frame_for(&args(json!({"states":["open","merged"]})), "/w").is_err());
        assert_eq!(
            frame_for(&args(json!({"states":["merged","open","closed"]})), "/w").unwrap()["state"],
            "all"
        );
    }

    #[test]
    fn unbounded_or_malformed_searches_are_refused_before_the_forge() {
        assert!(frame_for(&args(json!({"relation":"everyone"})), "/w").is_err());
        assert!(frame_for(&args(json!({"states":["draft"]})), "/w").is_err());
        assert!(frame_for(&args(json!({"cursor":"not base64 json!"})), "/w").is_err());
        for bad in [
            json!({"relation":"all"}),
            json!({"repositories":["acme/web repo:evil/x"]}),
            json!({"organizations":["acme org:evil"]}),
            json!({"repositories":[]}),
            json!({"limit":51}),
        ] {
            let frame = frame_for(&args(bad.clone()), "/w").unwrap();
            assert!(decode(frame).is_none(), "{bad}");
        }
    }

    #[test]
    fn the_cursor_round_trips_through_its_opaque_string() {
        let cursor = goat2_contracts::PullRequestSearchCursor {
            updated_before: "2026-12-07T09:00:00Z".into(),
            seen_at: vec![goat2_contracts::PullRequestSearchSeen {
                repository: "acme/web".into(),
                number: std::num::NonZeroU32::new(7).unwrap(),
            }],
            scope_hash: "a".repeat(64),
        };
        let opaque = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor).unwrap());
        let frame = frame_for(&args(json!({"cursor": opaque})), "/w").unwrap();
        let Some(goat2_contracts::ClientFrame::PullRequestSearch {
            cursor: Some(back), ..
        }) = decode(frame)
        else {
            panic!("cursor did not decode");
        };
        assert_eq!(back, cursor);
    }

    #[test]
    fn forge_failures_keep_their_meaning_for_agents() {
        let reason = |result: SurfaceResult| match result {
            SurfaceResult::Error { error } => error.reason,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            reason(search_error(ForgeError::Unauthenticated)),
            "authentication_required"
        );
        assert_eq!(reason(search_error(ForgeError::Forbidden)), "forbidden");
        assert_eq!(
            reason(search_error(ForgeError::BadRequest)),
            "invalid_params"
        );
        assert_eq!(
            reason(search_error(ForgeError::PayloadTooLarge)),
            "invalid_params"
        );
    }
}
