//! html.render recovery for engines that lose the tool result (lane P3-R, P2-B report).
//!
//! Antigravity (agy 1.3/1.4) replaces an MCP result with a summary string, so the page reference
//! html.render answered never reaches the driver and the row would show nothing. v1 kept every
//! published reference per thread and gave it back to the row by the call's page arguments
//! (apps/server/src/htmlRender/HtmlRender.ts:594-605 recordHtmlRender; packages/provider-acp/src/
//! server/adapter.ts:2756-2800 takeHtmlRender @916b5ccc1b2). GOAT 2 does the same with the two
//! match keys the driver logs for a goat_call to html.render: input {path, title, height}.
//! - Kept per thread, tagged with the calling run; at most [MAX_PER_THREAD]. A run's records go
//!   when its run.finished line is written, and earlier runs' records when the thread records
//!   again, so the map holds only running runs' few references. Accepted cost (lane E, pool
//!   review): a row its engine completes after the run's run.finished can no longer recover its
//!   page; engines complete a turn's items before the turn ends, so this is rare.
//! - Taken oldest first among the records of the item's run whose title and height equal the
//!   item's after the same normalising html.render applies (page_title, clamp_height). A missing
//!   or non-matching key takes nothing: the host never attaches a page to the wrong row.
//! - A failed row (status failed, or outputMeta.isError) takes and drops its match: v1, "a failed
//!   call may have published before the provider lost its result".

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use goat2_contracts::tool_output_meta::{HtmlRenderReference, compact_tool_output_is_writable};
use goat2_contracts::{RunId, ThreadId, TurnItem, TurnItemBody, TurnItemStatus};

use super::{clamp_height, page_title};

/// References kept per thread at most (a run renders a few pages).
pub const MAX_PER_THREAD: usize = 32;

#[derive(Default)]
pub struct Recorded {
    by_thread: Mutex<HashMap<ThreadId, VecDeque<(RunId, super::HtmlRenderReference)>>>,
}

impl Recorded {
    /// Keep a reference html.render just published for this thread's run.
    pub fn record(&self, thread: &ThreadId, run: &RunId, reference: super::HtmlRenderReference) {
        let mut map = self.by_thread.lock().expect("html renders");
        let list = map.entry(thread.clone()).or_default();
        // The recording run is the thread's newest: earlier runs' records are no longer wanted.
        list.retain(|(r, _)| r == run);
        if list.len() >= MAX_PER_THREAD {
            tracing::debug!(thread = %thread, "html.render keeps {MAX_PER_THREAD} pages per run: the oldest one can no longer be recovered");
            list.pop_front();
        }
        list.push_back((run.clone(), reference));
    }

    /// Drop a run's references once its run.finished line is written: its rows have all
    /// completed, so the map holds only running runs' pages (pool review P3).
    pub fn end_run(&self, thread: &ThreadId, run: &RunId) {
        let mut map = self.by_thread.lock().expect("html renders");
        if let Some(list) = map.get_mut(thread) {
            list.retain(|(r, _)| r != run);
            if list.is_empty() {
                map.remove(thread);
            }
        }
    }

    /// Take the oldest reference of this run with this title and height (already normalised).
    fn take(
        &self,
        thread: &ThreadId,
        run: &RunId,
        title: &str,
        height: i64,
    ) -> Option<super::HtmlRenderReference> {
        let mut map = self.by_thread.lock().expect("html renders");
        let list = map.get_mut(thread)?;
        // Only this run's records are searched, and no other run's are touched: a late item of an
        // earlier run must not cost the newer run its pages (lane E review P2).
        let at = list.iter().position(|(r, reference)| {
            r == run && reference.title == title && reference.height == height
        });
        let taken = at
            .and_then(|at| list.remove(at))
            .map(|(_, reference)| reference);
        if list.is_empty() {
            map.remove(thread);
        }
        taken
    }

    /// Give a finished html.render row of this run the page its engine lost (see module doc).
    /// Leaves every other item, and a row that already has its page, unchanged.
    pub fn recover(&self, thread: &ThreadId, run: &RunId, item: &mut TurnItem) {
        let failed = matches!(item.status, TurnItemStatus::Failed);
        let TurnItemBody::DynamicTool {
            input, output_meta, ..
        } = &mut item.body
        else {
            return;
        };
        if input.get("path").and_then(|p| p.as_str()) != Some("html.render") {
            return;
        }
        if output_meta
            .as_ref()
            .is_some_and(|m| m.html_render.is_some())
        {
            return;
        }
        let (Some(title), Some(height)) = (
            input.get("title").and_then(|t| t.as_str()),
            input.get("height").and_then(|h| h.as_f64()),
        ) else {
            return;
        };
        let is_error = output_meta.as_ref().and_then(|m| m.is_error) == Some(true);
        let Some(reference) = self.take(thread, run, &page_title(title), clamp_height(height))
        else {
            return;
        };
        if failed || is_error || !matches!(item.status, TurnItemStatus::Completed) {
            return;
        }
        let mut meta = output_meta.as_deref().cloned().unwrap_or_default();
        meta.html_render = Some(HtmlRenderReference {
            attachment_id: reference.attachment_id,
            title: reference.title,
            height: reference.height.into(),
            heights: None,
            extra: Default::default(),
        });
        // The driver sized its metadata to the contract bound; a page must never push the line past
        // it (a refused append would fence the thread). Such a row stays without its page.
        if !compact_tool_output_is_writable(&meta) {
            tracing::debug!(thread = %thread, "html.render page not attached: the row's metadata would exceed its bound");
            return;
        }
        *output_meta = Some(Box::new(meta));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::tool_output_meta::CompactToolOutput;

    fn reference(id: &str, title: &str, height: i64) -> super::super::HtmlRenderReference {
        super::super::HtmlRenderReference {
            attachment_id: id.into(),
            title: title.into(),
            height,
        }
    }

    fn row(input: serde_json::Value, status: TurnItemStatus) -> TurnItem {
        TurnItem {
            id: "item-1".into(),
            thread_id: "thr_1".into(),
            run_id: Some("run-1".into()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 1,
            status,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: "2026-01-01T00:00:00Z".into(),
            body: TurnItemBody::DynamicTool {
                tool_name: Some("goat_call".into()),
                input,
                output: None,
                output_omitted: Some(true),
                tool_summary: None,
                output_meta: None,
            },
        }
    }

    fn page(item: &TurnItem) -> Option<String> {
        match &item.body {
            TurnItemBody::DynamicTool { output_meta, .. } => output_meta
                .as_ref()
                .and_then(|m| m.html_render.as_ref())
                .map(|r| r.attachment_id.clone()),
            _ => None,
        }
    }

    fn ids() -> (ThreadId, RunId) {
        ("thr_1".into(), "run-1".into())
    }

    #[test]
    fn a_row_without_its_page_gets_the_matching_one_oldest_first_and_only_once() {
        let (t, r) = ids();
        let kept = Recorded::default();
        kept.record(&t, &r, reference("html-a", "Report", 300));
        kept.record(&t, &r, reference("html-b", "Report", 300));
        kept.record(&t, &r, reference("html-c", "Other", 300));
        let input =
            serde_json::json!({"path": "html.render", "title": "  Report ", "height": 299.6});
        let mut first = row(input.clone(), TurnItemStatus::Completed);
        kept.recover(&t, &r, &mut first);
        assert_eq!(page(&first).as_deref(), Some("html-a"));
        let mut second = row(input.clone(), TurnItemStatus::Completed);
        kept.recover(&t, &r, &mut second);
        assert_eq!(page(&second).as_deref(), Some("html-b"));
        let mut third = row(input, TurnItemStatus::Completed);
        kept.recover(&t, &r, &mut third);
        assert_eq!(
            page(&third),
            None,
            "nothing left with that title and height"
        );
    }

    /// html.render keeps inner newlines in a title (page_title trims only the ends), and the ACP
    /// driver logs the title whole: a row titled "Two\nlines" takes that page and never a page
    /// titled "Two" of the same height, even an older one.
    #[test]
    fn a_multi_line_title_matches_only_its_own_page() {
        let (t, r) = ids();
        let kept = Recorded::default();
        kept.record(&t, &r, reference("html-two", &page_title("Two"), 300));
        kept.record(
            &t,
            &r,
            reference("html-lines", &page_title(" Two\nlines\n"), 300),
        );
        let mut lines = row(
            serde_json::json!({"path": "html.render", "title": "Two\nlines", "height": 300}),
            TurnItemStatus::Completed,
        );
        kept.recover(&t, &r, &mut lines);
        assert_eq!(page(&lines).as_deref(), Some("html-lines"));
        let mut again = row(
            serde_json::json!({"path": "html.render", "title": "Two\nlines", "height": 300}),
            TurnItemStatus::Completed,
        );
        kept.recover(&t, &r, &mut again);
        assert_eq!(page(&again), None, "the page titled Two is not taken");
        let mut two = row(
            serde_json::json!({"path": "html.render", "title": "Two", "height": 300}),
            TurnItemStatus::Completed,
        );
        kept.recover(&t, &r, &mut two);
        assert_eq!(page(&two).as_deref(), Some("html-two"));
    }

    #[test]
    fn no_match_key_or_another_run_or_another_tool_takes_nothing() {
        let (t, r) = ids();
        let kept = Recorded::default();
        kept.record(&t, &r, reference("html-a", "Report", 300));
        for input in [
            serde_json::json!({"path": "html.render"}),
            serde_json::json!({"path": "html.render", "title": "Report"}),
            serde_json::json!({"path": "html.render", "title": "Report", "height": 301}),
            serde_json::json!({"path": "thread.send", "title": "Report", "height": 300}),
        ] {
            let mut item = row(input, TurnItemStatus::Completed);
            kept.recover(&t, &r, &mut item);
            assert_eq!(page(&item), None);
        }
        let mut later = row(
            serde_json::json!({"path": "html.render", "title": "Report", "height": 300}),
            TurnItemStatus::Completed,
        );
        kept.recover(&t, &"run-2".into(), &mut later);
        assert_eq!(
            page(&later),
            None,
            "a record of an earlier run is never given out"
        );
    }

    #[test]
    fn a_failed_row_drops_its_match_and_gets_no_page() {
        let (t, r) = ids();
        let kept = Recorded::default();
        kept.record(&t, &r, reference("html-a", "Report", 300));
        kept.record(&t, &r, reference("html-b", "Report", 300));
        let input = serde_json::json!({"path": "html.render", "title": "Report", "height": 300});
        let mut failed = row(input.clone(), TurnItemStatus::Failed);
        kept.recover(&t, &r, &mut failed);
        assert_eq!(page(&failed), None);
        let mut next = row(input, TurnItemStatus::Completed);
        kept.recover(&t, &r, &mut next);
        assert_eq!(page(&next).as_deref(), Some("html-b"));
    }

    /// html.render refuses a title over 200 UTF-16 units and keeps no page. The row the ACP driver
    /// logs for such a call (goat2-engine-acp goat_call_target) must not take, nor use up, the page
    /// of a kept call whose title equals its first 200 units, whether the refused row completed,
    /// completed with isError or failed.
    #[test]
    fn a_refused_over_long_title_leaves_the_page_its_first_200_units_name() {
        use goat2_engine_acp::mcp_tool::{McpCall, goat_call_target};
        let logged = |title: &str| {
            goat_call_target(&McpCall {
                server: goat2_engine_acp::mcp::SERVER_NAME.into(),
                tool: "goat_call".into(),
                arguments: serde_json::json!({"path": "html.render",
                    "args": {"title": title, "height": 300, "html": "x"}}),
            })
        };
        for (kept_title, refused_title) in [
            ("R".repeat(200), format!("{}-refused", "R".repeat(200))),
            ("\u{1F600}".repeat(100), "\u{1F600}".repeat(101)),
        ] {
            let (t, r) = ids();
            let kept = Recorded::default();
            kept.record(
                &t,
                &r,
                reference("html-kept", &page_title(&kept_title), 300),
            );
            let error_meta = CompactToolOutput {
                is_error: Some(true),
                ..Default::default()
            };
            for (status, meta) in [
                (TurnItemStatus::Completed, None),
                (TurnItemStatus::Completed, Some(error_meta)),
                (TurnItemStatus::Failed, None),
            ] {
                let mut refused = row(logged(&refused_title), status);
                if let TurnItemBody::DynamicTool { output_meta, .. } = &mut refused.body {
                    *output_meta = meta.map(Box::new);
                }
                kept.recover(&t, &r, &mut refused);
                assert_eq!(page(&refused), None, "{refused_title}");
            }
            let mut own = row(logged(&kept_title), TurnItemStatus::Completed);
            kept.recover(&t, &r, &mut own);
            assert_eq!(page(&own).as_deref(), Some("html-kept"), "{kept_title}");
        }
    }

    #[test]
    fn a_row_that_has_its_page_keeps_it_and_the_record_stays() {
        let (t, r) = ids();
        let kept = Recorded::default();
        kept.record(&t, &r, reference("html-a", "Report", 300));
        let mut item = row(
            serde_json::json!({"path": "html.render", "title": "Report", "height": 300}),
            TurnItemStatus::Completed,
        );
        if let TurnItemBody::DynamicTool { output_meta, .. } = &mut item.body {
            *output_meta = Some(Box::new(CompactToolOutput {
                html_render: Some(HtmlRenderReference {
                    attachment_id: "html-own".into(),
                    title: "Report".into(),
                    height: 300.into(),
                    heights: None,
                    extra: Default::default(),
                }),
                ..Default::default()
            }));
        }
        kept.recover(&t, &r, &mut item);
        assert_eq!(page(&item).as_deref(), Some("html-own"));
        let mut other = row(
            serde_json::json!({"path": "html.render", "title": "Report", "height": 300}),
            TurnItemStatus::Completed,
        );
        kept.recover(&t, &r, &mut other);
        assert_eq!(page(&other).as_deref(), Some("html-a"));
    }

    #[test]
    fn a_late_row_of_an_earlier_run_leaves_the_newer_runs_pages() {
        let (t, _) = ids();
        let kept = Recorded::default();
        let older: RunId = "run-1".into();
        let newer: RunId = "run-2".into();
        kept.record(&t, &newer, reference("html-new", "Report", 300));
        let input = serde_json::json!({"path": "html.render", "title": "Report", "height": 300});
        let mut late = row(input.clone(), TurnItemStatus::Completed);
        kept.recover(&t, &older, &mut late);
        assert_eq!(page(&late), None);
        let mut current = row(input, TurnItemStatus::Completed);
        kept.recover(&t, &newer, &mut current);
        assert_eq!(page(&current).as_deref(), Some("html-new"));
    }

    #[test]
    fn a_page_that_would_push_the_metadata_past_its_bound_is_not_attached() {
        let (t, r) = ids();
        let kept = Recorded::default();
        kept.record(&t, &r, reference("html-a", "Report", 300));
        let mut item = row(
            serde_json::json!({"path": "html.render", "title": "Report", "height": 300}),
            TurnItemStatus::Completed,
        );
        let mut near = CompactToolOutput {
            thread_id: Some(String::new()),
            ..Default::default()
        };
        let room = goat2_contracts::tool_output_meta::COMPACT_TOOL_OUTPUT_MAX_BYTES
            - goat2_contracts::tool_output_meta::compact_tool_output_bytes(&near)
            - 40;
        near.thread_id = Some("x".repeat(room));
        assert!(compact_tool_output_is_writable(&near));
        if let TurnItemBody::DynamicTool { output_meta, .. } = &mut item.body {
            *output_meta = Some(Box::new(near.clone()));
        }
        kept.recover(&t, &r, &mut item);
        assert_eq!(page(&item), None);
        let TurnItemBody::DynamicTool { output_meta, .. } = &item.body else {
            unreachable!()
        };
        assert_eq!(
            output_meta.as_deref(),
            Some(&near),
            "left as the driver sent it"
        );
    }

    #[test]
    fn a_finished_run_leaves_nothing_behind() {
        let (t, r) = ids();
        let kept = Recorded::default();
        kept.record(&t, &r, reference("html-a", "Report", 300));
        kept.end_run(&t, &"run-other".into());
        assert!(kept.by_thread.lock().unwrap().contains_key(&t));
        kept.end_run(&t, &r);
        assert!(kept.by_thread.lock().unwrap().is_empty());
    }

    #[test]
    fn a_thread_keeps_at_most_the_bound_and_only_its_latest_run() {
        let (t, r) = ids();
        let kept = Recorded::default();
        kept.record(&t, &"run-0".into(), reference("html-old", "Report", 300));
        for i in 0..(MAX_PER_THREAD + 5) {
            kept.record(&t, &r, reference(&format!("html-{i}"), "Report", 300));
        }
        let map = kept.by_thread.lock().unwrap();
        let list = map.get(&t).unwrap();
        assert_eq!(list.len(), MAX_PER_THREAD);
        assert!(list.iter().all(|(run, _)| *run == r));
        assert_eq!(list.front().unwrap().1.attachment_id, "html-5");
    }
}
