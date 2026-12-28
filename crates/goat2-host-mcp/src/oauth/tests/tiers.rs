//! Lane W2-B12: per-tool approval tiers through the live gateway. Each case fails on the code before
//! this lane: no tier is enforced, no card is registered, and receipts are not request-bound.

use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

use goat2_contracts::{ApprovalDecisionScope, ConnectorApprovalPreview, ToolApprovalTier};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::auto_review::{AutoReviewClassifier, AutoReviewRequest};
use goat2_host_ports::connectors::provenance::ApprovalActor;
use goat2_host_ports::connectors::registry::ToolSurfaceDescriptor;

use super::*;

pub(super) struct CountingClassifier {
    pub(super) calls: AtomicUsize,
    pub(super) answer: Value,
}

impl AutoReviewClassifier for CountingClassifier {
    fn classify(
        &self,
        _req: AutoReviewRequest,
    ) -> futures_util::future::BoxFuture<'static, Result<Value, String>> {
        self.calls.fetch_add(1, AtomicOrdering::SeqCst);
        let answer = self.answer.clone();
        Box::pin(async move { Ok(answer) })
    }
}

pub(super) struct Rig {
    pub(super) e: Env,
    pub(super) svc: std::sync::Arc<ConnectorService>,
    pub(super) url: String,
    pub(super) token: String,
    client: reqwest::Client,
}

fn tool(name: &str, read_only: bool) -> ToolSurfaceDescriptor {
    ToolSurfaceDescriptor {
        name: name.into(),
        read_only_hint: Some(read_only),
        destructive_hint: Some(false),
        schema_digest: format!("d-{name}"),
    }
}

pub(super) async fn rig(classifier: Option<std::sync::Arc<CountingClassifier>>) -> Rig {
    let e = env().await;
    let svc = ConnectorService::open(e.dir.path()).unwrap();
    let mut rec = svc
        .install_from_catalog_human("notion", goat2_contracts::ConnectorPlacement::RemoteUrl)
        .unwrap();
    rec.id = "fake".to_owned();
    rec.catalog_preset_id = None;
    svc.registry.upsert(rec).unwrap();
    if let Some(c) = classifier {
        svc.set_auto_review_classifier(c);
    }
    e.broker.set_connectors_service(svc.clone());
    signed_in(&e).await;
    let tools = [
        tool("list_messages", true),
        tool("create_page", false),
        tool("post_message", false),
        tool("create_payment", false),
    ];
    let obs = svc
        .record_observed_tools("fake", &tools, &["127.0.0.1".into()])
        .unwrap();
    svc.registry
        .record_human_reconsent("fake", &obs.surface_hash)
        .unwrap();
    svc.mark_cached_tools_consented("fake", &obs.surface_hash);
    let token = e.broker.mint_gateway_token(
        "thr-1",
        "fake",
        &format!("{}/mcp", base(&e.fake)),
        &Default::default(),
    );
    let addr = serve(gateway_router(e.broker.clone())).await;
    Rig {
        e,
        svc,
        url: format!("http://{addr}/mcp/gateway/fake"),
        token,
        client: reqwest::Client::new(),
    }
}

pub(super) fn call(id: u64, tool: &str, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":args}})
}

pub(super) async fn post(r: &Rig, body: &Value) -> (u16, Value) {
    let resp = r
        .client
        .post(&r.url)
        .header(header::AUTHORIZATION, format!("Bearer {}", r.token))
        .json(body)
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

fn upstream_calls(r: &Rig) -> usize {
    r.e.fake.upstream_auth_seen.lock().unwrap().len()
}

pub(super) fn approve(r: &Rig, answer: &Value, scope: ApprovalDecisionScope) {
    let id = answer["approvalId"].as_str().expect("approvalId");
    let hash = answer["approvalHash"].as_str().expect("approvalHash");
    r.svc
        .decide_approval_with_scope(
            ApprovalActor::AuthenticatedHuman,
            id,
            hash,
            true,
            ConnectorService::now_ms(),
            scope,
        )
        .unwrap();
}

#[tokio::test]
async fn blocked_tools_are_refused_and_hidden_from_the_list() {
    let r = rig(None).await;
    r.svc
        .set_tool_tier("fake", "list_messages", Some(ToolApprovalTier::Blocked))
        .unwrap();
    let before = upstream_calls(&r);
    let (status, body) = post(&r, &call(1, "list_messages", json!({}))).await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"], "tool_blocked_by_policy");
    assert_eq!(
        upstream_calls(&r),
        before,
        "a blocked call never leaves the host"
    );
    let (status, body) = post(
        &r,
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let names: Vec<&str> = body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(!names.contains(&"list_messages"), "{names:?}");
    assert!(names.contains(&"send_message"), "{names:?}");
}

#[tokio::test]
async fn needs_approval_holds_then_one_approval_sends_exactly_once() {
    let r = rig(None).await;
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::NeedsApproval))
        .unwrap();
    let page = call(3, "create_page", json!({"title": "Plan"}));
    let before = upstream_calls(&r);
    let (status, held) = post(&r, &page).await;
    assert_eq!(status, 403, "{held}");
    assert_eq!(held["error"], "tool_approval_required");
    assert!(
        held["requestId"]
            .as_str()
            .is_some_and(|s| s.starts_with("creq_"))
    );
    assert_eq!(
        upstream_calls(&r),
        before,
        "held call never reaches upstream"
    );
    let pending = r.svc.approvals.list_pending(ConnectorService::now_ms());
    assert!(pending.iter().any(|p| matches!(
        p,
        ConnectorApprovalPreview::ExternalAction { tool_name, allowed_scopes, .. }
            if tool_name == "create_page" && allowed_scopes == &vec![ApprovalDecisionScope::Once]
    )));
    // A write never accepts an "always" scope.
    let id = held["approvalId"].as_str().unwrap();
    let hash = held["approvalHash"].as_str().unwrap();
    assert!(
        r.svc
            .decide_approval_with_scope(
                ApprovalActor::AuthenticatedHuman,
                id,
                hash,
                true,
                ConnectorService::now_ms(),
                ApprovalDecisionScope::AlwaysForThisBotReadOnly,
            )
            .is_err()
    );
    approve(&r, &held, ApprovalDecisionScope::Once);
    // Different arguments are a different call: still held.
    let (status, _) = post(&r, &call(3, "create_page", json!({"title": "Other"}))).await;
    assert_eq!(status, 403);
    // The approved call goes through once.
    let (status, body) = post(&r, &page).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(upstream_calls(&r), before + 1);
    // Single use: the identical retry is held again.
    let (status, again) = post(&r, &page).await;
    assert_eq!(status, 403, "{again}");
    assert_eq!(again["error"], "tool_approval_required");
    assert_eq!(upstream_calls(&r), before + 1);
}

#[tokio::test]
async fn a_batch_with_one_unapproved_item_spends_no_receipt() {
    let r = rig(None).await;
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::NeedsApproval))
        .unwrap();
    let approved = call(4, "create_page", json!({"title": "A"}));
    let (_, held) = post(&r, &approved).await;
    approve(&r, &held, ApprovalDecisionScope::Once);
    let batch = json!([
        approved.clone(),
        call(5, "create_page", json!({"title": "B"}))
    ]);
    let before = upstream_calls(&r);
    let (status, body) = post(&r, &batch).await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(upstream_calls(&r), before);
    // The approved receipt survived the refused batch.
    let (status, body) = post(&r, &approved).await;
    assert_eq!(status, 200, "{body}");
}

#[tokio::test]
async fn auto_review_escalates_untrusted_runs_without_asking_the_classifier() {
    let classifier = std::sync::Arc::new(CountingClassifier {
        calls: AtomicUsize::new(0),
        answer: json!({"verdict":"allow","confidence":0.99,"reason":"fine"}),
    });
    let r = rig(Some(classifier.clone())).await;
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::AutoReview))
        .unwrap();
    // No tracked run: unknown provenance is untrusted.
    let (status, body) = post(&r, &call(6, "create_page", json!({"title": "X"}))).await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["approvals"][0]["reason"], "auto_review_escalated");
    assert_eq!(classifier.calls.load(AtomicOrdering::SeqCst), 0);
    // A run the person started, then tainted by web content: still escalates, still no call.
    r.svc
        .provenance
        .record_run_start("thr-1", "run-1", true, false, false, false, false, false);
    r.svc.provenance.record_source(
        "thr-1",
        "run-1",
        goat2_host_ports::connectors::provenance::TurnProvenanceSource::WebContent,
    );
    let (status, _) = post(&r, &call(7, "create_page", json!({"title": "Y"}))).await;
    assert_eq!(status, 403);
    assert_eq!(classifier.calls.load(AtomicOrdering::SeqCst), 0);
    r.svc.provenance.clear_run("thr-1", "run-1");
    // Only the person's own input: the classifier decides and its allow sends the call.
    r.svc
        .provenance
        .record_run_start("thr-1", "run-2", true, false, false, false, false, false);
    let (status, body) = post(&r, &call(8, "create_page", json!({"title": "Z"}))).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(classifier.calls.load(AtomicOrdering::SeqCst), 1);
}

#[tokio::test]
async fn auto_review_block_is_final_and_high_risk_still_needs_a_receipt() {
    let classifier = std::sync::Arc::new(CountingClassifier {
        calls: AtomicUsize::new(0),
        answer: json!({"verdict":"block","confidence":0.2,"reason":"exfiltration"}),
    });
    let r = rig(Some(classifier.clone())).await;
    r.svc
        .provenance
        .record_run_start("thr-1", "run-1", true, false, false, false, false, false);
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::AutoReview))
        .unwrap();
    let (status, body) = post(&r, &call(9, "create_page", json!({"title": "X"}))).await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"], "auto_review_blocked");
    assert!(
        body.get("approvalId").is_none(),
        "a block offers no card to override it"
    );
    // A high-risk one-shot action cannot be relaxed by any tier.
    assert!(
        r.svc
            .set_tool_tier(
                "fake",
                "create_payment",
                Some(ToolApprovalTier::AlwaysAllow)
            )
            .is_err()
    );
    let (status, body) = post(&r, &call(10, "create_payment", json!({"amount": 5}))).await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"], "high_risk_one_time_receipt_required");
}

#[tokio::test]
async fn an_approved_call_retried_with_a_fresh_rpc_id_is_the_same_action() {
    let r = rig(None).await;
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::NeedsApproval))
        .unwrap();
    let (status, held) = post(
        &r,
        &call(20, "create_page", json!({"title": "Plan", "tags": ["a"]})),
    )
    .await;
    assert_eq!(status, 403, "{held}");
    approve(&r, &held, ApprovalDecisionScope::Once);
    // A wrong card id named by the caller never spends this card's receipt.
    let resp = r
        .client
        .post(&r.url)
        .header(header::AUTHORIZATION, format!("Bearer {}", r.token))
        .header("x-goat-approval-request", "creq_someone_else")
        .json(&call(
            21,
            "create_page",
            json!({"tags": ["a"], "title": "Plan"}),
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    // Fresh JSON-RPC id, same arguments in another key order, naming the card: sent once.
    let resp = r
        .client
        .post(&r.url)
        .header(header::AUTHORIZATION, format!("Bearer {}", r.token))
        .header(
            "x-goat-approval-request",
            held["requestId"].as_str().unwrap(),
        )
        .json(&call(
            22,
            "create_page",
            json!({"tags": ["a"], "title": "Plan"}),
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let (status, _) = post(
        &r,
        &call(23, "create_page", json!({"title": "Plan", "tags": ["a"]})),
    )
    .await;
    assert_eq!(status, 403, "single use");
}

#[tokio::test]
async fn an_escalated_external_send_goes_through_once_a_person_approves_it() {
    let r = rig(None).await;
    r.svc
        .set_tool_tier("fake", "post_message", Some(ToolApprovalTier::AutoReview))
        .unwrap();
    let send = call(30, "post_message", json!({"channel": "#eng", "text": "hi"}));
    let (status, held) = post(&r, &send).await;
    assert_eq!(status, 403, "{held}");
    approve(&r, &held, ApprovalDecisionScope::Once);
    // Still no tracked run (untrusted) and no classifier: the person's receipt sends it.
    let (status, body) = post(&r, &send).await;
    assert_eq!(status, 200, "{body}");
}

pub(super) struct BotScope;

impl McpOAuthScope for BotScope {
    fn allows(&self, _thread_id: &str, _server: &str) -> bool {
        true
    }
    fn bot_id(&self, thread_id: &str) -> Option<String> {
        (thread_id == "thr-1").then(|| "bot-1".to_owned())
    }
}

#[tokio::test]
async fn a_card_receipt_is_spent_only_by_the_thread_whose_call_it_held() {
    let r = rig(None).await;
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::NeedsApproval))
        .unwrap();
    let page = call(40, "create_page", json!({"title": "Plan"}));
    let (status, held) = post(&r, &page).await;
    assert_eq!(status, 403, "{held}");
    approve(&r, &held, ApprovalDecisionScope::Once);
    // Another thread's token, same server, same exact call: still held.
    let other = r.e.broker.mint_gateway_token(
        "thr-2",
        "fake",
        &format!("{}/mcp", base(&r.e.fake)),
        &Default::default(),
    );
    let resp = r
        .client
        .post(&r.url)
        .header(header::AUTHORIZATION, format!("Bearer {other}"))
        .json(&page)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    // The thread it was held for spends it.
    let (status, body) = post(&r, &page).await;
    assert_eq!(status, 200, "{body}");
}

#[tokio::test]
async fn a_held_batch_names_each_card_it_was_approved_with() {
    let r = rig(None).await;
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::NeedsApproval))
        .unwrap();
    let batch = json!([
        call(50, "create_page", json!({"title": "A"})),
        call(51, "create_page", json!({"title": "B"})),
    ]);
    let (status, held) = post(&r, &batch).await;
    assert_eq!(status, 403, "{held}");
    let cards = held["approvals"].as_array().unwrap().clone();
    assert_eq!(cards.len(), 2);
    for card in &cards {
        approve(&r, card, ApprovalDecisionScope::Once);
    }
    let ids: Vec<&str> = cards
        .iter()
        .map(|c| c["requestId"].as_str().unwrap())
        .collect();
    let send = |named: String| {
        r.client
            .post(&r.url)
            .header(header::AUTHORIZATION, format!("Bearer {}", r.token))
            .header("x-goat-approval-request", named)
            .json(&batch)
            .send()
    };
    // Naming only one card holds the whole batch and spends nothing.
    assert_eq!(
        send(ids[0].to_owned()).await.unwrap().status().as_u16(),
        403
    );
    // Naming both sends it once.
    assert_eq!(send(ids.join(", ")).await.unwrap().status().as_u16(), 200);
    assert_eq!(send(ids.join(", ")).await.unwrap().status().as_u16(), 403);
}

#[tokio::test]
async fn always_for_this_bot_is_reachable_and_sticks_for_that_bot_only() {
    let r = rig(None).await;
    r.e.broker.set_scope(std::sync::Arc::new(BotScope));
    r.svc
        .set_tool_tier(
            "fake",
            "list_messages",
            Some(ToolApprovalTier::NeedsApproval),
        )
        .unwrap();
    let (status, held) = post(&r, &call(60, "list_messages", json!({"q": "a"}))).await;
    assert_eq!(status, 403, "{held}");
    let pending = r.svc.approvals.list_pending(ConnectorService::now_ms());
    assert!(pending.iter().any(|p| matches!(
        p,
        ConnectorApprovalPreview::ExternalAction { allowed_scopes, bot_id: Some(bot), .. }
            if bot == "bot-1" && allowed_scopes.contains(&ApprovalDecisionScope::AlwaysForThisBotReadOnly)
    )));
    approve(&r, &held, ApprovalDecisionScope::AlwaysForThisBotReadOnly);
    // This call and later ones with other arguments run for this bot without a card.
    let (status, body) = post(&r, &call(61, "list_messages", json!({"q": "a"}))).await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = post(&r, &call(62, "list_messages", json!({"q": "b"}))).await;
    assert_eq!(status, 200, "{body}");
    // A thread of no bot still asks.
    let other = r.e.broker.mint_gateway_token(
        "thr-2",
        "fake",
        &format!("{}/mcp", base(&r.e.fake)),
        &Default::default(),
    );
    let resp = r
        .client
        .post(&r.url)
        .header(header::AUTHORIZATION, format!("Bearer {other}"))
        .json(&call(63, "list_messages", json!({"q": "b"})))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
}

/// The pending card a held answer names: (account, policy version) for receipt lookups.
fn held_card(r: &Rig, held: &Value) -> (String, u64) {
    let id = held["approvalId"].as_str().expect("approvalId");
    r.svc
        .approvals
        .list_pending(ConnectorService::now_ms())
        .into_iter()
        .find_map(|p| match p {
            ConnectorApprovalPreview::ExternalAction {
                approval_id,
                account_id,
                policy_version,
                ..
            } if approval_id == id => Some((account_id, policy_version)),
            _ => None,
        })
        .expect("the held answer names an open card")
}

/// Request ids of the unspent card receipts thread thr-1 holds for exactly this action.
fn live_receipts(r: &Rig, held: &Value, (account, version): &(String, u64)) -> Vec<String> {
    r.svc
        .standing_grants
        .find_request_bound_receipts(
            "thr-1",
            account,
            "fake",
            "create_page",
            held["approvalHash"].as_str().unwrap(),
            *version,
            ConnectorService::now_ms(),
        )
        .into_iter()
        .filter_map(|rc| rc.request_id.map(|id| id.as_str().to_owned()))
        .collect()
}

fn decline(r: &Rig, answer: &Value) {
    r.svc
        .decide_approval_with_scope(
            ApprovalActor::AuthenticatedHuman,
            answer["approvalId"].as_str().unwrap(),
            answer["approvalHash"].as_str().unwrap(),
            false,
            ConnectorService::now_ms(),
            ApprovalDecisionScope::Once,
        )
        .unwrap();
}

#[tokio::test]
async fn identical_calls_on_one_thread_are_each_sent_only_by_their_own_approval() {
    let r = rig(None).await;
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::NeedsApproval))
        .unwrap();
    let page = call(60, "create_page", json!({"title": "Same"}));
    let start = upstream_calls(&r);
    // Two identical held calls (a retry with a fresh RPC id too) share one open card, so the
    // person's answer can only ever belong to one held action.
    let (_, first) = post(&r, &page).await;
    let (_, second) = post(&r, &call(61, "create_page", json!({"title": "Same"}))).await;
    assert_eq!(first["error"], "tool_approval_required", "{first}");
    assert_eq!(second["approvalId"], first["approvalId"], "{second}");
    assert_eq!(second["requestId"], first["requestId"]);
    let card = held_card(&r, &first);
    let open_cards = r
        .svc
        .approvals
        .list_pending(ConnectorService::now_ms())
        .into_iter()
        .filter(|p| matches!(p, ConnectorApprovalPreview::ExternalAction { tool_name, .. } if tool_name == "create_page"))
        .count();
    assert_eq!(open_cards, 1);
    // Approval 1: exactly one receipt, carrying card 1's request id, spent by one send.
    approve(&r, &first, ApprovalDecisionScope::Once);
    assert_eq!(
        live_receipts(&r, &first, &card),
        vec![first["requestId"].as_str().unwrap().to_owned()]
    );
    let (status, body) = post(&r, &page).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(upstream_calls(&r), start + 1);
    assert!(live_receipts(&r, &first, &card).is_empty());
    // The next identical call is a new held action with its own card.
    let (status, third) = post(&r, &page).await;
    assert_eq!(status, 403, "{third}");
    assert_ne!(third["requestId"], first["requestId"]);
    // Declining that card authorizes nothing: the call stays held, on a fresh card.
    decline(&r, &third);
    assert!(live_receipts(&r, &first, &card).is_empty());
    let (status, fourth) = post(&r, &page).await;
    assert_eq!(status, 403, "{fourth}");
    assert_ne!(fourth["requestId"], third["requestId"]);
    assert_eq!(upstream_calls(&r), start + 1);
    // Approval 2, given separately, sends exactly one more and binds its own request id.
    approve(&r, &fourth, ApprovalDecisionScope::Once);
    assert_eq!(
        live_receipts(&r, &first, &card),
        vec![fourth["requestId"].as_str().unwrap().to_owned()]
    );
    let (status, body) = post(&r, &page).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(upstream_calls(&r), start + 2);
    let (status, _) = post(&r, &page).await;
    assert_eq!(status, 403);
    assert_eq!(upstream_calls(&r), start + 2);
}

#[tokio::test]
async fn a_batch_of_two_identical_calls_needs_two_separate_approvals() {
    let r = rig(None).await;
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::NeedsApproval))
        .unwrap();
    let batch = json!([
        call(70, "create_page", json!({"title": "Twin"})),
        call(71, "create_page", json!({"title": "Twin"})),
    ]);
    let start = upstream_calls(&r);
    let (status, held) = post(&r, &batch).await;
    assert_eq!(status, 403, "{held}");
    let cards = held["approvals"].as_array().unwrap().clone();
    assert_eq!(cards.len(), 2, "one card per held item");
    assert_ne!(cards[0]["requestId"], cards[1]["requestId"]);
    let card = held_card(&r, &cards[0]);
    // One approval covers one item: the batch stays held on the other, still-open card and
    // spends nothing.
    approve(&r, &cards[0], ApprovalDecisionScope::Once);
    let (status, again) = post(&r, &batch).await;
    assert_eq!(status, 403, "{again}");
    let still = again["approvals"].as_array().unwrap();
    assert_eq!(still.len(), 1);
    assert_eq!(still[0]["requestId"], cards[1]["requestId"]);
    assert_eq!(upstream_calls(&r), start);
    assert_eq!(live_receipts(&r, &cards[0], &card).len(), 1);
    // The second, separate approval lets the batch go once, spending both receipts.
    approve(&r, &cards[1], ApprovalDecisionScope::Once);
    let (status, body) = post(&r, &batch).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(upstream_calls(&r), start + 1);
    assert!(live_receipts(&r, &cards[0], &card).is_empty());
    let (status, _) = post(&r, &batch).await;
    assert_eq!(status, 403);
    assert_eq!(upstream_calls(&r), start + 1);
}

#[tokio::test]
async fn auto_review_allow_never_sends_a_protected_action() {
    let classifier = std::sync::Arc::new(CountingClassifier {
        calls: AtomicUsize::new(0),
        answer: json!({"verdict":"allow","confidence":0.99,"reason":"fine"}),
    });
    let r = rig(Some(classifier.clone())).await;
    // The tool list now carries a neutral name whose verified metadata says it destroys data.
    let tools = [
        tool("list_messages", true),
        tool("create_page", false),
        tool("delete_page", false),
        tool("run_shell_command", false),
        ToolSurfaceDescriptor {
            destructive_hint: Some(true),
            ..tool("archive_page", false)
        },
    ];
    let obs = r
        .svc
        .record_observed_tools("fake", &tools, &["127.0.0.1".into()])
        .unwrap();
    r.svc
        .registry
        .record_human_reconsent("fake", &obs.surface_hash)
        .unwrap();
    r.svc.mark_cached_tools_consented("fake", &obs.surface_hash);
    // The person's own run, so Auto review asks the classifier, which says allow.
    r.svc
        .provenance
        .record_run_start("thr-1", "run-1", true, false, false, false, false, false);
    let before = upstream_calls(&r);
    for (id, name) in [
        (80, "delete_page"),
        (81, "run_shell_command"),
        (82, "archive_page"),
    ] {
        r.svc
            .set_tool_tier("fake", name, Some(ToolApprovalTier::AutoReview))
            .unwrap();
        let (status, body) = post(&r, &call(id, name, json!({"id": "p1"}))).await;
        assert_eq!(status, 403, "{name}: {body}");
        assert_eq!(
            body["approvals"][0]["reason"], "protected_action",
            "{name}: {body}"
        );
    }
    assert_eq!(
        upstream_calls(&r),
        before,
        "nothing protected left the host"
    );
    // A plain write under the same tier still goes through on the classifier's allow.
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::AutoReview))
        .unwrap();
    let (status, body) = post(&r, &call(83, "create_page", json!({"title": "Z"}))).await;
    assert_eq!(status, 200, "{body}");
}
