//! A scoped search of another machine (W4-1 remote): `/mesh/search` carries the scope root, message
//! bounds, roles, hits per thread and context to a peer that advertises `search_threads.scoped/1`; the
//! peer resolves `thread` / `subtree` against its own cards and answers with the hits' context.

use goat2_contracts::{ItemId, ParentRef, ThreadCreated, ThreadId};

use super::federated::{PeerSearchRequest, PeerSearchResultsPayload};
use super::scope::{ScopeRoot, resolve_scope_root};
use super::tests::{World, created};
use super::{MessageRole, SearchRequest, SearchResults};
use crate::store::ThreadStore;

fn req(query: &str) -> SearchRequest {
    SearchRequest {
        query: query.into(),
        limit: 50,
        ..SearchRequest::default()
    }
}

fn child_of(w: &World, id: &str, parent: &ThreadId) -> ThreadId {
    let id = ThreadId::from(id);
    let created = ThreadCreated {
        parent: Some(ParentRef {
            thread_id: parent.clone(),
            by_item_id: ItemId::from("spawn"),
            wake_policy: Default::default(),
        }),
        ..created(id.as_str(), Some("p"))
    };
    w.store().create(&id, created).unwrap();
    id
}

fn scoped(query: &str) -> SearchRequest {
    SearchRequest {
        scope_root: Some(ScopeRoot {
            thread_id: ThreadId::from("root"),
            subtree: true,
        }),
        message_after: Some("2026-12-01T00:00:00.000000Z".into()),
        message_before: Some("2026-12-02T00:00:00.000000Z".into()),
        roles: Some(vec![MessageRole::User]),
        hits_per_thread: 5,
        context: 1,
        ..req(query)
    }
}

#[test]
fn a_scoped_wire_request_carries_its_root_filters_hits_and_context() {
    let wire = PeerSearchRequest::from_search_request(&scoped("petrel"), 10);
    let json = serde_json::to_value(&wire).unwrap();
    assert_eq!(json["scope"], "subtree", "{json}");
    assert_eq!(json["threadId"], "root", "{json}");
    assert_eq!(
        json["messageAfter"], "2026-12-01T00:00:00.000000Z",
        "{json}"
    );
    assert_eq!(
        json["messageBefore"], "2026-12-02T00:00:00.000000Z",
        "{json}"
    );
    assert_eq!(json["roles"], serde_json::json!(["user"]), "{json}");
    assert_eq!(json["hitsPerThread"], 5, "{json}");
    assert_eq!(json["context"], 1, "{json}");

    let back: PeerSearchRequest = serde_json::from_value(json).unwrap();
    let local = back.into_local_request().unwrap();
    let sent = scoped("petrel");
    assert_eq!(local.scope_root, sent.scope_root);
    assert_eq!(local.message_after, sent.message_after);
    assert_eq!(local.message_before, sent.message_before);
    assert_eq!(local.roles, sent.roles);
    assert_eq!((local.hits_per_thread, local.context), (5, 1));
    // The peer walks its own cards: no thread ids cross machines.
    assert_eq!(local.thread_ids, None);

    // A plain search sends the same JSON as before, so an older peer reads it unchanged.
    let plain =
        serde_json::to_value(PeerSearchRequest::from_search_request(&req("petrel"), 10)).unwrap();
    for key in [
        "scope",
        "threadId",
        "messageAfter",
        "messageBefore",
        "roles",
        "hitsPerThread",
        "context",
    ] {
        assert!(plain.get(key).is_none(), "{key} in {plain}");
    }
}

#[test]
fn a_peer_refuses_scoped_fields_out_of_bounds() {
    let base = serde_json::to_value(PeerSearchRequest::from_search_request(
        &scoped("petrel"),
        10,
    ))
    .unwrap();
    for (key, value) in [
        ("hitsPerThread", serde_json::json!(21)),
        ("context", serde_json::json!(4)),
        ("roles", serde_json::json!([])),
        ("roles", serde_json::json!(["user", "assistant", "user"])),
        ("messageAfter", serde_json::json!("yesterday")),
        ("messageBefore", serde_json::json!("2026-11-30T00:00:00Z")),
        ("threadId", serde_json::json!("")),
    ] {
        let mut json = base.clone();
        json[key] = value;
        let refused = serde_json::from_value::<PeerSearchRequest>(json.clone())
            .map_err(|_| "unreadable")
            .and_then(PeerSearchRequest::into_local_request);
        assert!(refused.is_err(), "{key} accepted: {json}");
    }
    // A scope needs its root, and a root needs its scope.
    let mut json = base.clone();
    json.as_object_mut().unwrap().remove("threadId");
    let no_root = serde_json::from_value::<PeerSearchRequest>(json)
        .unwrap()
        .into_local_request();
    assert!(no_root.is_err());
    let mut json = base;
    json.as_object_mut().unwrap().remove("scope");
    let no_scope = serde_json::from_value::<PeerSearchRequest>(json)
        .unwrap()
        .into_local_request();
    assert!(no_scope.is_err());
}

#[test]
fn a_peer_resolves_the_subtree_on_its_own_cards_and_returns_context() {
    let mut w = World::new();
    let root = w.thread("root", "lead", Some("p"));
    let child = child_of(&w, "child", &root);
    let other = w.thread("other", "lead elsewhere", Some("p"));
    w.say(&root, "petrel plan", Some("noted"));
    w.say(&child, "petrel detail", Some("child reply"));
    w.say(&other, "petrel elsewhere", None);

    let wire = SearchRequest {
        scope_root: Some(ScopeRoot {
            thread_id: root.clone(),
            subtree: true,
        }),
        hits_per_thread: 5,
        context: 1,
        ..req("petrel")
    };
    let json = serde_json::to_string(&PeerSearchRequest::from_search_request(&wire, 10)).unwrap();
    let mut local = serde_json::from_str::<PeerSearchRequest>(&json)
        .unwrap()
        .into_local_request()
        .unwrap();
    let truncated = resolve_scope_root(&mut local, &w.store().cards()).unwrap();
    assert!(!truncated);
    assert_eq!(local.thread_ids, Some(vec![root.clone(), child.clone()]));
    let matches = w.search(local.clone());
    let mut found: Vec<&str> = matches.iter().map(|m| m.thread_id.as_str()).collect();
    found.sort();
    assert_eq!(found, vec!["child", "root"]);
    let child_hit = matches.iter().find(|m| m.thread_id == child).unwrap();
    assert_eq!(
        child_hit.context.as_ref().unwrap().after[0].text,
        "child reply"
    );

    // The reply keeps each hit's context on the way back.
    let results = SearchResults {
        matches: matches.clone(),
        total: matches.len(),
        truncated: false,
        next_offset: None,
        index_complete: true,
        progress: None,
        peer_warnings: Vec::new(),
        unavailable_hosts: Vec::new(),
        local_only: false,
    };
    let payload = serde_json::to_string(&PeerSearchResultsPayload::from(results)).unwrap();
    let back =
        SearchResults::from(serde_json::from_str::<PeerSearchResultsPayload>(&payload).unwrap());
    assert_eq!(back.matches, matches);

    // `thread` reads the root alone, and a root this machine does not have is refused.
    let mut one = SearchRequest {
        scope_root: Some(ScopeRoot {
            thread_id: root.clone(),
            subtree: false,
        }),
        ..req("petrel")
    };
    resolve_scope_root(&mut one, &w.store().cards()).unwrap();
    assert_eq!(one.thread_ids, Some(vec![root]));
    let mut missing = SearchRequest {
        scope_root: Some(ScopeRoot {
            thread_id: ThreadId::from("not-here"),
            subtree: true,
        }),
        ..req("petrel")
    };
    assert!(resolve_scope_root(&mut missing, &w.store().cards()).is_err());
    // Without a root nothing changes.
    let mut plain = req("petrel");
    assert!(!resolve_scope_root(&mut plain, &w.store().cards()).unwrap());
    assert_eq!(plain.thread_ids, None);
}

#[test]
fn only_a_plain_search_may_go_to_a_peer_without_the_scoped_capability() {
    assert!(!req("petrel").needs_scoped_peer());
    assert!(scoped("petrel").needs_scoped_peer());
    for one in [
        SearchRequest {
            scope_root: scoped("x").scope_root,
            ..req("petrel")
        },
        SearchRequest {
            message_before: Some("2026-12-02T00:00:00.000000Z".into()),
            ..req("petrel")
        },
        SearchRequest {
            hits_per_thread: 2,
            ..req("petrel")
        },
        SearchRequest {
            context: 1,
            ..req("petrel")
        },
    ] {
        assert!(one.needs_scoped_peer(), "{one:?}");
    }
}
