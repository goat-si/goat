//! Scoped chat history search (W4-1): thread and subtree scopes, message time and role filters,
//! several hits per thread with neighbouring messages, and the fan-out rule for such searches.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_contracts::{
    ForkedFrom, ItemId, LaunchLineage, LaunchLineageKind, ParentRef, ProjectId, ProjectText,
    ThreadCreated, ThreadId, ThreadSearchSource,
};

use super::federated::{
    PeerDescriptor, PeerSearchClient, PeerSearchError, PeerSearchOutput, search_with_peers,
};
use super::scope::subtree_thread_ids;
use super::tests::{World, created};
use super::{MessageRole, SearchRequest};
use crate::store::ThreadStore;

fn req(query: &str) -> SearchRequest {
    SearchRequest {
        query: query.into(),
        limit: 50,
        ..SearchRequest::default()
    }
}

fn ids(matches: &[super::SearchMatch]) -> Vec<&str> {
    matches.iter().map(|m| m.thread_id.as_str()).collect()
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

fn launched_by(w: &World, id: &str, launcher: &ThreadId) -> ThreadId {
    let id = ThreadId::from(id);
    let created = ThreadCreated {
        launched_by: Some(LaunchLineage {
            kind: LaunchLineageKind::Launch,
            thread_id: ProjectText::parse(launcher.as_str()).unwrap(),
            environment_id: None,
            environment_label: None,
            thread_title: None,
            via: None,
            work_kind: None,
            run_id: None,
        }),
        ..created(id.as_str(), Some("p"))
    };
    w.store().create(&id, created).unwrap();
    id
}

fn forked_from(w: &World, id: &str, source: &ThreadId) -> ThreadId {
    let id = ThreadId::from(id);
    let created = ThreadCreated {
        forked_from: Some(ForkedFrom {
            thread_id: source.clone(),
            epoch: None,
            seq: 1,
            run_id: None,
        }),
        ..created(id.as_str(), Some("p"))
    };
    w.store().create(&id, created).unwrap();
    id
}

fn side_chat_of(w: &World, id: &str, main: &ThreadId) -> ThreadId {
    let id = ThreadId::from(id);
    let created = ThreadCreated {
        side_chat_of: Some(main.clone()),
        ..created(id.as_str(), Some("p"))
    };
    w.store().create(&id, created).unwrap();
    id
}

#[test]
fn a_thread_search_reads_only_that_thread_and_keeps_several_hits_newest_first() {
    let mut w = World::new();
    let mine = w.thread("mine", "release notes", Some("p"));
    let other = w.thread("other", "unrelated", Some("p"));
    w.say(&mine, "kittiwake first sighting", None);
    w.say(&other, "kittiwake elsewhere", None);
    w.say(
        &mine,
        "kittiwake second sighting",
        Some("noted the kittiwake twice"),
    );

    // Today's search: one best hit per thread across every thread.
    assert_eq!(w.search(req("kittiwake")).len(), 2);

    let scoped = w.search(SearchRequest {
        thread_ids: Some(vec![mine.clone()]),
        hits_per_thread: 5,
        ..req("kittiwake")
    });
    assert_eq!(ids(&scoped), vec!["mine", "mine", "mine"]);
    let snippets: Vec<&str> = scoped.iter().map(|m| m.snippet.as_str()).collect();
    assert_eq!(
        snippets,
        vec![
            "noted the kittiwake twice",
            "kittiwake second sighting",
            "kittiwake first sighting"
        ]
    );
    // One hit per thread stays the default inside a scope too.
    let one = w.search(SearchRequest {
        thread_ids: Some(vec![mine]),
        ..req("kittiwake")
    });
    assert_eq!(one.len(), 1);
    // An empty scope finds nothing.
    assert!(
        w.search(SearchRequest {
            thread_ids: Some(Vec::new()),
            ..req("kittiwake")
        })
        .is_empty()
    );
}

#[test]
fn a_subtree_holds_the_root_its_children_and_their_launches_but_no_sibling() {
    let mut w = World::new();
    let root = w.thread("root", "lead", Some("p"));
    let child = child_of(&w, "child", &root);
    let grandchild = launched_by(&w, "grandchild", &child);
    let great = child_of(&w, "great", &grandchild);
    let fork = forked_from(&w, "fork", &root);
    let side = side_chat_of(&w, "side", &root);
    let other_root = w.thread("other-root", "lead elsewhere", Some("p"));
    let sibling = child_of(&w, "sibling", &other_root);
    let unrelated = w.thread("unrelated", "solo", Some("p"));
    for id in [
        &root,
        &child,
        &grandchild,
        &great,
        &fork,
        &side,
        &other_root,
        &sibling,
        &unrelated,
    ] {
        w.say(id, &format!("petrel report from {id}"), None);
    }

    let subtree = subtree_thread_ids(&w.store().cards(), &root);
    assert!(!subtree.truncated);
    assert_eq!(
        subtree
            .thread_ids
            .iter()
            .map(ThreadId::as_str)
            .collect::<Vec<_>>(),
        vec!["root", "child", "fork", "grandchild", "great"]
    );
    // A child's own subtree leaves its parent out.
    assert_eq!(
        subtree_thread_ids(&w.store().cards(), &child).thread_ids,
        vec![child.clone(), grandchild.clone(), great.clone()]
    );

    let mut found = ids(&w.search(SearchRequest {
        thread_ids: Some(subtree.thread_ids.clone()),
        hits_per_thread: 5,
        ..req("petrel")
    }))
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    found.sort();
    assert_eq!(found, vec!["child", "fork", "grandchild", "great", "root"]);
}

#[test]
fn project_and_all_scopes_keep_their_filters() {
    let mut w = World::new();
    let a = w.thread("in-a", "a", Some("proj-a"));
    let b = w.thread("in-b", "b", Some("proj-b"));
    w.say(&a, "shearwater migration", None);
    w.say(&b, "shearwater migration", None);
    let project = w.search(SearchRequest {
        project_ids: Some(vec![ProjectId::new("proj-a")]),
        ..req("shearwater")
    });
    assert_eq!(ids(&project), vec!["in-a"]);
    let mut all = w.find("shearwater");
    all.sort();
    assert_eq!(all, vec!["in-a", "in-b"]);
}

#[test]
fn a_korean_two_character_word_finds_every_hit_of_a_scoped_thread() {
    let mut w = World::new();
    let pay = w.thread("pay", "untitled", None);
    let other = w.thread("other", "untitled", None);
    w.say(&pay, "결제 페이지가 느려요", Some("결제 캐시를 붙였습니다"));
    w.say(&other, "결제 다른 일", None);
    w.say(&pay, "다시 결제 확인", None);
    let found = w.search(SearchRequest {
        thread_ids: Some(vec![pay]),
        hits_per_thread: 10,
        ..req("결제")
    });
    let got: Vec<(&str, &str)> = found
        .iter()
        .map(|m| (m.thread_id.as_str(), m.snippet.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("pay", "다시 결제 확인"),
            ("pay", "결제 캐시를 붙였습니다"),
            ("pay", "결제 페이지가 느려요"),
        ]
    );
}

#[test]
fn since_and_until_bound_the_message_time_and_leave_titles_out() {
    let mut w = World::new();
    let id = w.thread("dated", "albatross log", None);
    w.say(&id, "albatross early", None);
    w.say(&id, "albatross late", None);
    // The bound is the later message's own time (no sleep: the store stamps each line).
    let both = w.search(SearchRequest {
        thread_ids: Some(vec![id.clone()]),
        hits_per_thread: 5,
        ..req("albatross")
    });
    let mid = both
        .iter()
        .find(|m| m.snippet == "albatross late")
        .and_then(|m| m.message_created_at.clone())
        .expect("the later message's time");
    let titled = w.thread("titled", "albatross only in the title", None);
    let _ = titled;

    let snippets = |found: Vec<super::SearchMatch>| -> Vec<String> {
        found.into_iter().map(|m| m.snippet).collect()
    };
    let since = w.search(SearchRequest {
        message_after: Some(mid.clone()),
        hits_per_thread: 5,
        ..req("albatross")
    });
    assert_eq!(snippets(since), vec!["albatross late"]);
    let until = w.search(SearchRequest {
        message_before: Some(mid),
        hits_per_thread: 5,
        ..req("albatross")
    });
    assert_eq!(snippets(until), vec!["albatross early"]);
    // Without a filter the title-only thread is found as well.
    assert!(w.find("albatross").contains(&"titled".to_owned()));
}

#[test]
fn a_role_filter_keeps_only_that_side_of_the_conversation() {
    let mut w = World::new();
    let id = w.thread("roles", "gannet", None);
    w.say(
        &id,
        "where is the gannet colony",
        Some("the gannet colony is north"),
    );
    let answers = w.search(SearchRequest {
        roles: Some(vec![MessageRole::Assistant]),
        hits_per_thread: 5,
        ..req("gannet")
    });
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].source, ThreadSearchSource::Assistant);
    let asked = w.search(SearchRequest {
        roles: Some(vec![MessageRole::User]),
        hits_per_thread: 5,
        ..req("gannet")
    });
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].source, ThreadSearchSource::User);
}

#[test]
fn context_returns_the_neighbouring_messages_oldest_first() {
    let mut w = World::new();
    let id = w.thread("ctx", "talk", None);
    w.say(&id, "alpha question", Some("beta   answer\nwith a break"));
    w.say(&id, "the puffin decision", Some("gamma reply"));
    w.say(&id, "delta follow up", Some("epsilon wrap"));
    let one = w.search(SearchRequest {
        thread_ids: Some(vec![id.clone()]),
        hits_per_thread: 5,
        context: 1,
        ..req("puffin")
    });
    assert_eq!(one.len(), 1);
    let ctx = one[0].context.clone().expect("context asked for");
    let line = |m: &super::ContextMessage| (m.role, m.text.clone());
    assert_eq!(
        ctx.before.iter().map(line).collect::<Vec<_>>(),
        vec![(
            MessageRole::Assistant,
            "beta answer with a break".to_owned()
        )]
    );
    assert_eq!(
        ctx.after.iter().map(line).collect::<Vec<_>>(),
        vec![(MessageRole::Assistant, "gamma reply".to_owned())]
    );
    let two = w.search(SearchRequest {
        context: 2,
        ..req("puffin")
    });
    let ctx = two[0].context.clone().unwrap();
    assert_eq!(
        ctx.before
            .iter()
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha question", "beta answer with a break"]
    );
    assert_eq!(
        ctx.after
            .iter()
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>(),
        vec!["gamma reply", "delta follow up"]
    );
    // No context unless asked.
    assert!(w.search(req("puffin"))[0].context.is_none());
}

/// Counts peer searches; every one fails.
#[derive(Default)]
struct CountingPeers {
    asked: AtomicUsize,
}

#[async_trait::async_trait]
impl PeerSearchClient for CountingPeers {
    fn connected_peers(&self) -> Vec<PeerDescriptor> {
        vec![PeerDescriptor {
            peer_id: "peer".into(),
            device_id: "peer".into(),
            name: "Peer".into(),
        }]
    }

    async fn search_peer(
        &self,
        _peer: &PeerDescriptor,
        _req: SearchRequest,
    ) -> Result<PeerSearchOutput, PeerSearchError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Err(PeerSearchError::Unavailable("test peer".into()))
    }
}

#[tokio::test]
async fn a_scoped_or_filtered_search_never_fans_out_to_peers() {
    let mut w = World::new();
    let id = w.thread("local", "cormorant", None);
    w.say(&id, "cormorant sighting", None);
    let peers = Arc::new(CountingPeers::default());
    let client: Arc<dyn PeerSearchClient> = peers.clone();
    for scoped in [
        SearchRequest {
            thread_ids: Some(vec![id.clone()]),
            ..req("cormorant")
        },
        SearchRequest {
            roles: Some(vec![MessageRole::User]),
            ..req("cormorant")
        },
        SearchRequest {
            hits_per_thread: 3,
            ..req("cormorant")
        },
    ] {
        let found = search_with_peers(w.index().clone(), Some(client.clone()), scoped)
            .await
            .unwrap();
        assert_eq!(ids(&found.matches), vec!["local"]);
        assert!(found.unavailable_hosts.is_empty());
        // The reply says the connected peer was not asked.
        assert!(found.local_only);
    }
    assert_eq!(peers.asked.load(Ordering::SeqCst), 0);
    // A plain search still asks the peer.
    let plain = search_with_peers(w.index().clone(), Some(client), req("cormorant"))
        .await
        .unwrap();
    assert_eq!(peers.asked.load(Ordering::SeqCst), 1);
    assert!(!plain.local_only);
}

#[test]
fn silent_bot_controls_never_become_search_snippets_or_context() {
    let mut w = World::new();
    let id = ThreadId::from("quiet");
    let mut bot = created("Quiet", None);
    bot.kind = goat2_contracts::ThreadKind::Bot;
    bot.bot_id = Some(goat2_contracts::BotId::new("b"));
    w.store().create(&id, bot).unwrap();
    w.say(
        &id,
        "Describe the protocol",
        Some("Use NO_REPLY to stay silent"),
    );
    w.say(&id, "status", Some("`NO_REPLY`"));
    w.say(&id, "ping", Some("HEARTBEAT_OK"));
    let hits = w.search(SearchRequest {
        hits_per_thread: 5,
        context: 5,
        ..req("NO_REPLY")
    });
    assert_eq!(hits.len(), 1);
    assert!(hits[0].snippet.contains("Use NO_REPLY"));
    assert!(
        hits[0]
            .context
            .as_ref()
            .unwrap()
            .after
            .iter()
            .all(|m| m.role == MessageRole::User)
    );
    assert!(w.search(req("HEARTBEAT_OK")).is_empty());
}
