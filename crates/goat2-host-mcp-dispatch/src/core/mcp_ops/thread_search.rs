//! thread.search: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).
//! Argument checks, scopes and the reply page are host free (`goat2_host_mcp::thread_search`, W4-1).

use goat2_host_mcp::thread_search::{SearchCaller, plan_search, search_page, title_fallback};

use super::*;

impl McpSurface {
    /// The [McpHost::thread_search] effect.
    pub(super) async fn mcp_thread_search(
        &self,
        caller: &Caller,
        args: ThreadSearchArgs,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot search conversation history.",
            );
        }
        // A search of another machine runs on that machine's index (Host::search_peer_threads)
        // after the same argument checks as a local one.
        let remote =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(remote) => remote,
                Err(e) => return e,
            };
        let caller_card = self.store().card(&caller.thread_id);
        let who = SearchCaller {
            thread_id: caller.thread_id.clone(),
            project_id: caller_card.as_ref().and_then(|c| c.project_id.clone()),
            is_bot: caller.kind == ThreadKind::Bot
                || caller_card
                    .as_ref()
                    .is_some_and(|c| c.kind == ThreadKind::Bot),
        };
        let store = &self.store();
        let plan = match plan_search(&args, &who, remote.as_deref(), &|| store.cards()) {
            Ok(plan) => plan,
            Err(e) => return e,
        };
        let searched = match &remote {
            Some(peer) => {
                match super::peer_search::search_peer_threads(self, peer, plan.request.clone())
                    .await
                {
                    Ok(res) => Some(Ok(res)),
                    Err(e) => return e,
                }
            }
            None => self.search_threads(plan.request.clone()).await,
        };
        let results = match searched {
            Some(Ok(results)) => results,
            Some(Err(e)) => return internal(e),
            None => title_fallback(&plan, store.cards()),
        };
        search_page(&plan, &results, &|m| match store.card(&m.thread_id) {
            Some(card) => {
                let busy = self.runtime_of(&card.id).is_some_and(|rt| rt.busy);
                let fenced = self.with_fence(card);
                match plan.detail {
                    ListDetail::Summary => thread_summary_json(&fenced, busy),
                    ListDetail::Full => thread_full_json(&fenced, busy),
                }
            }
            None => json!({
                "threadId": m.thread_id,
                "title": m.title,
                "status": m.status,
                "updatedAt": m.updated_at,
            }),
        })
    }
}
