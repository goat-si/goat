//! The in-memory overlay served on stored cards ([Inner::with_fence]); moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// The card's linked pull requests, newest link first. The forge keeps links in link order (its primary lookups read
/// from the end), so the projection walks it backwards before `limit` (the wire cap): with more links than the cap,
/// the oldest fall off and a new link is never dropped.
pub(super) fn project_card_pull_requests(
    linked: &[crate::forge::host::LinkedPullRequest],
    watches: &[pr_watch::WatchCardState],
    limit: Option<usize>,
) -> Vec<goat2_contracts::ThreadCardPullRequest> {
    let iter = linked.iter().rev().take(limit.unwrap_or(usize::MAX));
    iter.map(|entry| {
        let s = &entry.summary;
        let watch = watches.iter().find(|w| {
            w.number == s.number
                && w.host.eq_ignore_ascii_case(&s.host)
                && w.repository.eq_ignore_ascii_case(&s.repository)
        });
        goat2_contracts::ThreadCardPullRequest {
            host: s.host.clone(),
            repository: s.repository.clone(),
            number: s.number,
            url: s.url.clone(),
            state: s.state.clone(),
            title: goat2_contracts::text::clamp_chars(
                &s.title,
                goat2_contracts::limits::CARD_TITLE_MAX_CHARS,
            ),
            head_branch: s.head_branch.clone(),
            base_branch: s.base_branch.clone(),
            is_draft: s.is_draft,
            updated_at: s.updated_at.clone(),
            merged_at: s.merged_at.clone(),
            closed_at: s.closed_at.clone(),
            linked_at: entry.linked_at.clone(),
            review_decision: s.review_decision.clone(),
            checks_state: s.checks_state.clone(),
            mergeability: s.mergeability.clone(),
            watching: watch.is_some(),
            watch_holding: watch.is_some_and(|w| w.holding),
            watch_started_at: watch.and_then(|w| w.started_at.clone()),
        }
    })
    .collect()
}

impl Inner {
    /// [Host::with_fence]: the stored card with the thread's in-memory fence, provider wait,
    /// background wake flag, and compact linked pull request / watch state overlaid.
    pub(crate) fn with_fence(
        &self,
        mut card: goat2_contracts::ThreadCard,
    ) -> goat2_contracts::ThreadCard {
        let (fenced, provider_wait, start_hold, run_stop, background_wake, can_promote_to_steer) = {
            let runtime = self.runtime.lock().expect("runtime");
            let rt = runtime.get(&card.id);
            (
                rt.and_then(|rt| rt.fenced.clone()),
                rt.and_then(|rt| rt.provider_wait.clone()),
                rt.and_then(|rt| rt.start_hold.clone()),
                rt.and_then(|rt| rt.run_stop.clone()),
                rt.is_some_and(|rt| rt.latest_run_background_wake),
                rt.and_then(|rt| rt.can_promote_to_steer),
            )
        };
        card.fenced = fenced;
        card.provider_wait = provider_wait;
        card.start_hold = start_hold;
        card.run_stop = run_stop;
        card.background_wake = background_wake;
        if card.machine.is_none() {
            if let Ok(qs) = self.held_queues.lock() {
                card.queue_held = qs.is_held(&card.id);
                let rev = qs.current_revision(&card.id, card.applied_seq);
                card.queue_revision = (rev > 0).then_some(rev);
            }
            card.pre_compaction_recommended =
                goat2_host_ports::core::pre_compaction::is_pre_compaction_recommended(
                    card.context_usage.as_deref(),
                    None,
                );
            card.cache_keep_warm = self.bot.runtime().cache_keepwarm_status(&card.id);
            card.can_promote_to_steer = can_promote_to_steer;
            card.active_background_processes =
                Some(self.mcp.bg_processes().active_summaries(&card.id)).filter(|v| !v.is_empty());
            let linked = self.forge.host().linked_thread_prs(&card.id);
            card.pull_requests = if linked.is_empty() {
                None
            } else {
                let watches = self
                    .forge
                    .lock_pr_watch_cache()
                    .expect("pr watch cache")
                    .get(&card.id)
                    .cloned()
                    .unwrap_or_default();
                Some(project_card_pull_requests(
                    &linked,
                    &watches,
                    Some(goat2_contracts::limits::CARD_PULL_REQUESTS_MAX),
                ))
            };
            // Repository key and checkout (never stored; relayed cards keep their owner's).
            card.repository_key = self.forge.repository_keys().key_for(&card);
            card.checkout = self.forge.repository_keys().checkout_for(&card);
            // Map legacy Pen 2 node ids in `launched_by.environment_id` to bound device ids.
            if let Some(by) = card.launched_by.as_mut()
                && let Some(env) = by.environment_id.as_ref()
                && let Some(device) = crate::mcp::remote_dispatch::bound_origin_environment_id(
                    self.mesh.pen_links_slot(),
                    env.as_str(),
                )
            {
                by.environment_id = Some(device);
            }
        }
        card
    }
}
