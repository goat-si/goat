//! One-shot reads and the group read of a zero-idle client, here and on the machine that owns the threads.

use super::*;
use crate::api::{CommandReply, CommandValue, Reason, command_error};
use crate::ws::peer::{MESH_CAP_GROUP_ROLLUPS, PEER_THREAD_PATH};
use crate::ws::peer_open::{CapableStream, OpenRefusal, open_capable};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::{GROUP_PAGE_DEFAULT, GroupPageFilter, ProjectCardPage, ProjectCardRequest};

/// How long the owning machine may take to answer after its stream opened.
const OWNER_ANSWER_WAIT: Duration = Duration::from_secs(15);
const OWNER_OPEN_WAIT: Duration = Duration::from_secs(10);
/// Most rows a peer is sent when its stream starts: the last changed groups. `totals` cover the rest.
const PEER_ROWS_MAX: usize = 5_000;

/// Where a page starts: kind, group, filter, update time, thread, threads sent so far. It names its group and filter,
/// so a cursor of another list cannot be used here.
#[derive(serde::Serialize, serde::Deserialize)]
struct Cursor(String, String, GroupPageFilter, i64, String, u32);

const CURSOR_KIND: &str = "group";

struct GroupAsk {
    key: String,
    filter: GroupPageFilter,
    limit: usize,
    before: Option<String>,
}

/// One page of a group of this host. `reveal` is told each thread that is sent.
fn local_page(
    host: &dyn WsHost,
    tx: &Tx,
    sub_id: &str,
    ask: GroupAsk,
    reveal: impl Fn(&ThreadId),
) -> Result<(), &'static str> {
    const INVALID: &str = "invalid group cursor";
    let after = match &ask.before {
        None => None,
        Some(token) => {
            let raw = URL_SAFE_NO_PAD.decode(token).map_err(|_| INVALID)?;
            let cursor: Cursor = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
            if cursor.0 != CURSOR_KIND || cursor.1 != ask.key || cursor.2 != ask.filter {
                return Err(INVALID);
            }
            Some(cursor)
        }
    };
    let page = with_rollups(host, |rollups| {
        rollups.group_page(
            &ask.key,
            ask.filter,
            after.as_ref().map(|c| (c.3, c.4.as_str())),
            ask.limit,
        )
    })
    .flatten()
    .ok_or("there is no such group")?;
    let seen = after
        .map_or(0, |c| c.5)
        .saturating_add(u32::try_from(page.cards.len()).unwrap_or(u32::MAX));
    for card in serve_local(host, page.cards) {
        reveal(&card.id);
        send(
            tx,
            HostFrame::CardChanged {
                sub_id: sub_id.to_owned(),
                card: Box::new(card),
            },
        );
    }
    if !page.rows.rows.is_empty() {
        send(tx, rows_frame(host, sub_id, page.rows, false));
    }
    let before = page.next.map(|(ms, id)| {
        let cursor = Cursor(
            CURSOR_KIND.into(),
            ask.key.clone(),
            ask.filter,
            ms,
            id,
            seen,
        );
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor).unwrap_or_default())
    });
    let remaining = match before {
        None => 0,
        Some(_) => page.total.saturating_sub(seen).max(1),
    };
    send(
        tx,
        HostFrame::CardPage {
            sub_id: sub_id.to_owned(),
            pages: vec![ProjectCardPage {
                project_id: page.group.project_id.map(|id| id.as_str().to_owned()),
                node_id: None,
                before,
                total_count: page.total,
                remaining,
                parent_thread_id: page.group.owner_thread_id.map(|id| id.0),
                group_key: Some(ask.key),
                omitted_count: 0,
                archived: false,
                subagents: false,
                unread_count: 0,
            }],
            update: false,
            node_id: None,
        },
    );
    Ok(())
}

/// `projectPage.group` on a client's connection. `feeds` are the connection's live subscriptions: a card sent here is
/// one they keep fresh from now on.
pub(in crate::ws) fn group_page(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub_id: String,
    request: ProjectCardRequest,
    include_remote: bool,
    feeds: Vec<project_pages::Hidden>,
) -> Result<(), &'static str> {
    let ProjectCardRequest::Group {
        group_key,
        node_id,
        filter,
        limit,
        before,
    } = request
    else {
        return Err("expected a group read");
    };
    let own = host.this_machine().map(|m| m.node_id);
    let Some(node) = node_id.filter(|node| own.as_ref() != Some(node)) else {
        let ask = GroupAsk {
            key: group_key,
            filter: filter.unwrap_or_default(),
            limit: limit.unwrap_or(GROUP_PAGE_DEFAULT) as usize,
            before,
        };
        return local_page(&**host, tx, &sub_id, ask, |id| {
            for feed in &feeds {
                feed.show(None, id);
            }
        });
    };
    if !include_remote {
        return Err("remote project reads require includeRemote");
    }
    let hub = host.remote_cards().ok_or("unknown project machine")?;
    let machine = hub.machine(&node).ok_or("unknown project machine")?;
    let frame = ClientFrame::SubscribeCards {
        include_remote: None,
        sub_id: sub_id.clone(),
        after: None,
        options: None,
        project_page: Some(ProjectCardRequest::Group {
            group_key,
            node_id: None,
            filter,
            limit,
            before,
        }),
        event_log_id: None,
    };
    let (host, tx) = (host.clone(), tx.clone());
    tokio::spawn(async move {
        let mut again = true;
        let (frames, asked_at) = loop {
            let mut frames = Vec::new();
            let asked_at = hub.card_seq(&machine.node_id);
            let asked = ask_owner(&host, &machine, &frame, |answer| {
                let last = matches!(
                    &answer,
                    HostFrame::CardPage { .. } | HostFrame::Error { .. }
                );
                frames.push(answer);
                last
            })
            .await;
            if let Err(refusal) = asked {
                let (code, message) = refused(refusal, &machine);
                error(&tx, Some(sub_id), None, code, message);
                return;
            }
            // From here on the client hears of every later change. One that came before this and after the answer
            // was made is only known to the owner, which is asked once more.
            if !keep_fresh(&frames, &hub, &machine.node_id, &feeds) || !again {
                break (frames, asked_at);
            }
            again = false;
        };
        for answer in frames {
            if let Some(answer) = from_owner(answer, &hub, &machine, asked_at, &sub_id) {
                send(&tx, answer);
            }
        }
    });
    Ok(())
}

/// Have later changes of a page's threads reach the client, although the hub may not hold their cards. True when the
/// hub already heard of a later change to one of them than the page has.
fn keep_fresh(
    frames: &[HostFrame],
    hub: &RemoteCards,
    node: &str,
    feeds: &[project_pages::Hidden],
) -> bool {
    let mut behind = false;
    for frame in frames {
        let HostFrame::CardChanged { card, .. } = frame else {
            continue;
        };
        for feed in feeds {
            feed.show(Some(node), &card.id);
        }
        hub.watch_threads(node, [card.id.clone()]);
        behind |= hub.is_behind(node, &card.id, card.card_seq);
    }
    behind
}

/// A frame of the owner's page as this host's clients get it: its cards under this host's numbering of that machine.
/// `asked_at`: the hub's number for that machine when the owner was asked. A change since then has a higher one, so a
/// client that already got it keeps it.
fn from_owner(
    frame: HostFrame,
    hub: &RemoteCards,
    machine: &Arc<MachineRef>,
    asked_at: u64,
    sub_id: &str,
) -> Option<HostFrame> {
    let node = machine.node_id.as_str();
    let sub_id = sub_id.to_owned();
    match frame {
        HostFrame::CardChanged { mut card, .. } => {
            if let Some(held) = hub.held_card(node, &card.id)? {
                // The owner's card list can be sent before it looked through a history, so a copy held since before
                // the question may lack its unread state. The answer has it. A copy that changed since is newer.
                let answered = (held.card_seq <= asked_at).then_some(card.unread);
                *card = (*held).clone();
                card.unread = answered.unwrap_or(card.unread);
            } else {
                card.card_seq = asked_at;
                card.machine = Some((**machine).clone());
                hub.label_card(node, &mut card);
            }
            Some(HostFrame::CardChanged { sub_id, card })
        }
        HostFrame::GroupRollups {
            epoch,
            seq,
            rows,
            totals,
            group_count,
            unread_pending,
            ..
        } => Some(HostFrame::GroupRollups {
            sub_id,
            node_id: Some(node.to_owned()),
            // The answer is ahead of the rows this host sends on its own. A client ignores a frame older than one it
            // has, so the answer's number would cost it the changes of other groups that are still on their way.
            seq: hub
                .rollups(node, u64::MAX, 1)
                .filter(|held| held.epoch == epoch)
                .map_or(seq, |held| held.seq.min(seq)),
            epoch,
            reset: false,
            rows: tidy(rows, Some(node)),
            totals,
            group_count,
            unread_pending,
            omitted_count: 0,
            stale: false,
        }),
        HostFrame::CardPage { mut pages, .. } => {
            for page in &mut pages {
                page.node_id = Some(node.to_owned());
            }
            Some(HostFrame::CardPage {
                sub_id,
                pages,
                update: false,
                node_id: None,
            })
        }
        HostFrame::Error { code, message, .. } => Some(HostFrame::Error {
            sub_id: Some(sub_id),
            req_id: None,
            code,
            message,
        }),
        _ => None,
    }
}

fn refused(refusal: OpenRefusal, machine: &MachineRef) -> (&'static str, String) {
    match refusal {
        OpenRefusal::Unreachable => (
            "remote_unreachable",
            format!("{} is offline or unreachable", machine.name),
        ),
        OpenRefusal::Outdated => (
            "remote_outdated",
            format!(
                "{} runs an older GOAT 2; update it to open its groups",
                machine.name
            ),
        ),
    }
}

/// Send one frame to the machine that owns the threads and read its answer until `take` says it is whole.
async fn ask_owner(
    host: &Arc<dyn WsHost>,
    machine: &MachineRef,
    frame: &ClientFrame,
    mut take: impl FnMut(HostFrame) -> bool,
) -> Result<(), OpenRefusal> {
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::Message as Wire;
    let dialer = host.peer_dialer().ok_or(OpenRefusal::Unreachable)?;
    let opened = tokio::time::timeout(
        OWNER_OPEN_WAIT,
        open_capable(&*dialer, machine, PEER_THREAD_PATH, MESH_CAP_GROUP_ROLLUPS),
    )
    .await
    .map_err(|_| OpenRefusal::Unreachable)?;
    let CapableStream { mut socket, .. } = opened?;
    let text = serde_json::to_string(frame).map_err(|_| OpenRefusal::Unreachable)?;
    let exchange = async {
        socket
            .send(Wire::Text(text.into()))
            .await
            .map_err(|_| OpenRefusal::Unreachable)?;
        while let Some(Ok(message)) = socket.next().await {
            let Wire::Text(text) = message else { continue };
            let Ok(answer) = serde_json::from_str::<HostFrame>(&text) else {
                continue;
            };
            if !matches!(answer, HostFrame::Ping { .. }) && take(answer) {
                return Ok(());
            }
        }
        Err(OpenRefusal::Unreachable)
    };
    let answered = tokio::time::timeout(OWNER_ANSWER_WAIT, exchange)
        .await
        .unwrap_or(Err(OpenRefusal::Unreachable));
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
    answered
}

/// `mark_group_read`: here, or on the machine it names.
pub(in crate::ws) async fn mark_group_read(
    host: &Arc<dyn WsHost>,
    frame: ClientFrame,
) -> CommandReply {
    let ClientFrame::MarkGroupRead {
        req_id,
        client_request_id,
        group_key,
        until_seq,
        epoch,
        machine,
    } = frame
    else {
        return Err(command_error(
            Reason::InvalidRequest,
            "expected mark_group_read",
        ));
    };
    let own = host.this_machine().map(|m| m.node_id);
    if let Some(machine) = machine.filter(|m| own.as_ref() != Some(&m.node_id)) {
        let frame = ClientFrame::MarkGroupRead {
            req_id,
            client_request_id,
            group_key,
            until_seq,
            epoch,
            machine: None,
        };
        return ask_owner_to_mark(host, &machine, frame).await;
    }
    // In a task of its own: a peer's stream that ends meanwhile must not leave a committed read untold.
    let owner = host.clone();
    let marked = tokio::spawn(async move {
        let store = owner.store();
        let marked = tokio::task::spawn_blocking(move || {
            store
                .rollups()
                .map(|rollups| rollups.mark_group_read(&group_key, until_seq, &epoch))
        })
        .await;
        sync_reads(&owner);
        marked
    })
    .await
    .flatten()
    .map_err(|err| command_error(Reason::Internal, err.to_string()))?
    .ok_or_else(|| command_error(Reason::NotAvailable, "this host keeps no group rows"))?;
    match marked {
        Ok(read) => Ok(CommandValue {
            group_read: Some(Box::new(read)),
            ..Default::default()
        }),
        Err(StoreError::InvalidEvent(message)) => {
            Err(command_error(Reason::InvalidRequest, message))
        }
        Err(err) => Err(command_error(Reason::Internal, err.to_string())),
    }
}

async fn ask_owner_to_mark(
    host: &Arc<dyn WsHost>,
    machine: &MachineRef,
    frame: ClientFrame,
) -> CommandReply {
    let refusal = |refusal: OpenRefusal| {
        let (code, message) = refused(refusal, machine);
        let mut err = command_error(Reason::NotAvailable, message);
        code.clone_into(&mut err.reason);
        err
    };
    let mut reply = None;
    ask_owner(host, machine, &frame, |answer| {
        reply = match answer {
            HostFrame::CommandResult {
                value: Some(value), ..
            } => Some(Ok(value)),
            HostFrame::CommandResult {
                error: Some(error), ..
            } => Some(Err(error)),
            HostFrame::Error { message, .. } => {
                Some(Err(command_error(Reason::NotAllowed, message)))
            }
            _ => None,
        };
        reply.is_some()
    })
    .await
    .map_err(refusal)?;
    match reply {
        Some(reply) => reply,
        None => Err(refusal(OpenRefusal::Unreachable)),
    }
}

/// A linked machine's group page or group read of this host's threads, on its thread stream. The stream itself needs
/// only the right to read threads, so each frame is checked for its own.
pub(in crate::ws) async fn serve_peer(
    host: Arc<dyn WsHost>,
    tx: Tx,
    frame: ClientFrame,
    may_read_cards: bool,
    may_control: bool,
) {
    match frame {
        ClientFrame::SubscribeCards {
            sub_id,
            project_page:
                Some(ProjectCardRequest::Group {
                    group_key,
                    node_id: None,
                    filter,
                    limit,
                    before,
                }),
            ..
        } => {
            let ask = GroupAsk {
                key: group_key,
                filter: filter.unwrap_or_default(),
                limit: limit.unwrap_or(GROUP_PAGE_DEFAULT) as usize,
                before,
            };
            let answered = if may_read_cards {
                local_page(&*host, &tx, &sub_id, ask, |_| {})
            } else {
                Err("this machine does not share its thread list")
            };
            if let Err(reason) = answered {
                error(&tx, Some(sub_id), None, "bad_frame", reason);
            }
        }
        ClientFrame::MarkGroupRead {
            ref req_id,
            machine: None,
            ..
        } => {
            let req_id = req_id.clone();
            let reply = if may_control {
                mark_group_read(&host, frame).await
            } else {
                Err(command_error(
                    Reason::NotAllowed,
                    "this machine does not let yours change its threads",
                ))
            };
            send(
                &tx,
                match reply {
                    Ok(value) => HostFrame::command_ok(req_id, value),
                    Err(err) => HostFrame::command_err(req_id, err),
                },
            );
        }
        _ => error(&tx, None, None, "bad_frame", "not available to a peer"),
    }
}

/// This host's rows for a linked machine that asked for them beside its cards: the last changed groups, then each
/// change. Ends with the stream.
pub(in crate::ws) async fn peer_rows(host: Arc<dyn WsHost>, tx: Tx, sub_id: String) {
    let start = |host: &dyn WsHost| {
        with_rollups(host, |rollups| rollups.seq_of_newest(PEER_ROWS_MAX)).unwrap_or(0)
    };
    let Some(mut rx) = with_rollups(&*host, |rollups| rollups.watch()) else {
        return;
    };
    resolve_unread(&host);
    let mut at = start(&*host);
    let mut reset = true;
    loop {
        rx.mark_unchanged();
        // Frames of a stream that fell behind are dropped: start over once it is read down.
        if tx.behind() {
            tx.wait_drained().await;
            at = start(&*host);
            reset = true;
        }
        let Some((mut rows, head)) = with_rollups(&*host, |rollups| {
            let rows = rollups.rows_since(at, GROUP_ROLLUP_ROWS_MAX);
            (rows, rollups.seq())
        }) else {
            return;
        };
        at = rows.seq;
        rows.seq = head;
        if rows.unread_pending > 0 {
            resolve_unread(&host);
        }
        if reset || !rows.rows.is_empty() {
            let out = if reset { tx.unbounded() } else { tx.clone() };
            send(&out, rows_frame(&*host, &sub_id, rows, reset));
            reset = false;
        }
        // This frame may be the one that was dropped, and nothing else may ever change.
        if tx.behind() {
            continue;
        }
        if at < head {
            tokio::task::yield_now().await;
            continue;
        }
        if rx.changed().await.is_err() {
            return;
        }
        tokio::time::sleep(ROWS_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_mesh::rollups::RollupFrame;

    #[test]
    fn a_page_from_another_machine_is_not_numbered_ahead_of_the_rows_still_to_come() {
        let hub = RemoteCards::with_default_cap();
        let node: MachineRef =
            serde_json::from_value(serde_json::json!({"nodeId":"m1","name":"m1"})).unwrap();
        let feed = hub.attach(node.clone()).unwrap();
        feed.rollups(vec![RollupFrame {
            epoch: Epoch::new("owner"),
            seq: 7,
            reset: true,
            rows: Vec::new(),
            totals: Default::default(),
            group_count: 0,
            unread_pending: 0,
        }]);
        let page = |epoch: &str, seq: u64| {
            let frame = HostFrame::GroupRollups {
                sub_id: "owner-side".into(),
                node_id: None,
                epoch: Epoch::new(epoch),
                seq,
                reset: false,
                rows: Vec::new(),
                totals: Default::default(),
                group_count: 0,
                unread_pending: 0,
                omitted_count: 0,
                stale: false,
            };
            match from_owner(frame, &hub, &Arc::new(node.clone()), 0, "g") {
                Some(HostFrame::GroupRollups { seq, .. }) => seq,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(page("owner", 12), 7);
        assert_eq!(page("owner", 5), 5);
        assert_eq!(page("restarted", 3), 3);
    }

    /// External jobs belong to the host that serves a card: another machine cannot put a thread into one of them.
    #[test]
    fn a_paged_card_the_hub_does_not_hold_has_only_this_hosts_job() {
        use goat2_contracts::{ExternalJobId, ThreadCard};
        let hub = RemoteCards::with_default_cap();
        let node: Arc<MachineRef> = Arc::new(
            serde_json::from_value(serde_json::json!({"nodeId":"m1","name":"m1"})).unwrap(),
        );
        let _feed = hub.attach((*node).clone()).unwrap();
        let ours = ExternalJobId::new("job_ours");
        let paged = |id: &str| {
            let mut card: ThreadCard = serde_json::from_str(include_str!(
                "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
            ))
            .unwrap();
            card.id = id.into();
            card.external_job_id = Some(ExternalJobId::new("job_theirs"));
            card.origin_client = Some(
                serde_json::from_value(
                    serde_json::json!({"key":"k","label":"l","kind":"other","transport":"mcp"}),
                )
                .unwrap(),
            );
            let frame = HostFrame::CardChanged {
                sub_id: "owner-side".into(),
                card: Box::new(card),
            };
            match from_owner(frame, &hub, &node, 0, "g") {
                Some(HostFrame::CardChanged { card, .. }) => *card,
                other => panic!("{other:?}"),
            }
        };
        let card = paged("mine");
        assert_eq!((card.external_job_id, card.origin_client), (None, None));
        let label = ours.clone();
        assert!(hub.set_card_labels(Arc::new(move |node, card| {
            assert_eq!(node, "m1");
            card.external_job_id = (card.id.as_str() == "mine").then(|| label.clone());
        })));
        assert_eq!(paged("mine").external_job_id, Some(ours));
        assert_eq!(paged("other").external_job_id, None);
    }
}
