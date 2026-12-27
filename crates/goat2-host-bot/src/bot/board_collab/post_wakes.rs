//! Board wakes before they enter their thread: each goes on from the run that wrote the post and from the thread that waited
//! for it.
//!
//! A bot's conversation takes board work through a hidden flow. A person's post starts one at hop 0. A post of another
//! participant is a hand-off, checked like any other. A post of the bot's own worker goes on at the same hop. A wake whose
//! cause is not known, and one that is only owed because the thread waits, still arrives: its run can work and answer, and
//! hands nothing on. Every other thread just gets its place, and its answers are never hidden.

use goat2_board::{BoardError, BoardWake, WakeConfirm, store::BoardStore};
use goat2_contracts::{BoardMembersInput, BoardPrincipal, BoardReadInput, InputId, ThreadId};
use goat2_host_core::bot::runtime::{BoardWakeAdmit, BoardWakeTicket};
use goat2_host_ports::board::{AuthenticatedPrincipal, BoardServiceError};

use super::*;

/// What a wake is for.
enum Cause {
    /// A wait that ended without a post (its time was up, or it was cancelled).
    WaitOver,
    Person,
    /// The host itself.
    Host,
    Thread(ThreadId, Option<String>),
    /// The event or its author is gone (compacted while its wake waited).
    Unknown,
}

/// Reports the send of a wake.
struct Ticket {
    host: Host,
    prepared: Option<Prepared>,
    /// The place of the woken input, when no flow of its own holds it.
    place: Option<(ThreadId, Cursor)>,
    /// Saved places nobody needs once the wake is in.
    done: Vec<String>,
}

impl BoardWakeTicket for Ticket {
    fn sent(self: Box<Self>, input: &InputId) {
        if let Some(prepared) = self.prepared {
            prepared.sent(input);
        }
        // A wake can be joined to one that is still queued, and then no input of its own was accepted.
        if let Some((thread, at)) = self.place {
            let ordinary = owning_bot(&self.host, &thread).is_none();
            let now_ms = chrono::Utc::now().timestamp_millis();
            with_flows(&self.host, |f| {
                (f.ledger.join(input, at, (&thread, ordinary), now_ms), ())
            });
        }
        with_flows(&self.host, |f| {
            let ended = (self.done.iter()).fold(false, |any, work| f.ledger.end_work(work) | any);
            (ended, ())
        });
    }
}

/// Prepare a committed board wake before it enters its target actor.
pub(crate) async fn admit_board_wake(host: &Host, wake: &BoardWake) -> BoardWakeAdmit {
    // A thread of another machine is woken by that machine.
    let Some(target) = participant(host, &wake.thread) else {
        return BoardWakeAdmit::Deliver(None);
    };
    let to_conversation = is_bot_conversation(host, &wake.thread);
    let cause = match cause(host, wake).await {
        Ok(cause) => cause,
        Err(error) => {
            tracing::warn!(%error, "board wake author unavailable");
            return match to_conversation {
                true => BoardWakeAdmit::Hold,
                false => BoardWakeAdmit::Deliver(None),
            };
        }
    };
    let waiters: Vec<String> = (std::iter::once(&wake.confirm).chain(&wake.also))
        .filter_map(|confirm| match confirm {
            WakeConfirm::Waiter(w) | WakeConfirm::Timeout(w) => Some(w.waiter_id.to_string()),
            _ => None,
        })
        .collect();
    let waited = with_flows(host, |f| {
        let places = waiters.iter().filter_map(|id| f.ledger.work_at(id));
        (false, places.max_by_key(|at| at.hop))
    })
    .0;
    let post = match &cause {
        Cause::Thread(thread, key) => key
            .as_ref()
            .and_then(|key| posted_by(host, &wake.board_id, key, thread)),
        _ => None,
    };
    let ticket = |prepared, place| {
        BoardWakeAdmit::Deliver(Some(Box::new(Ticket {
            host: host.clone(),
            prepared,
            place,
            done: waiters.clone(),
        })))
    };
    if !to_conversation {
        let at = place_in_thread(host, wake, &target, &cause, post.as_ref(), waited);
        return ticket(None, at.map(|at| keep(host, wake, at)));
    }
    if let (Cause::WaitOver, Some(at)) = (&cause, &waited) {
        return ticket(None, Some(keep(host, wake, at.clone())));
    }
    let waited_hop = waited.as_ref().map_or(0, |at| at.hop);
    let result = match enter_conversation(host, wake, &target, cause, post.as_ref(), waited_hop) {
        // The thread waits for this post, so it is woken all the same. Bots that keep waiting for each other end here too.
        Err(refusal) if !matches!(refusal, Refusal::Unavailable(_)) && wake.wakes_waiter() => {
            let author = (post.as_ref())
                .and_then(|p| p.at.as_ref())
                .map_or(0, |at| at.hop);
            let hop = author.max(waited_hop) + 1;
            match hop <= 2 * MAX_AUTO_HOPS {
                true => open_board(host, &wake.thread, &wake.request_id, sealed(hop)),
                false => Err(refusal),
            }
        }
        other => other,
    };
    match result {
        Ok(prepared) => ticket(prepared, None),
        Err(Refusal::Unavailable(error)) => {
            tracing::warn!(%error, "board wake admission unavailable");
            BoardWakeAdmit::Hold
        }
        Err(error) => {
            tracing::info!(error = %error.message(), "bot board hand-off refused");
            with_flows(host, |f| {
                let ended = (waiters.iter()).fold(false, |any, id| f.ledger.end_work(id) | any);
                (ended, ())
            });
            BoardWakeAdmit::Drop
        }
    }
}

/// A run that can work and answer and hands nothing on.
fn sealed(hop: u32) -> BoardStart {
    BoardStart {
        hop: hop.max(1),
        sealed: true,
        ..BoardStart::default()
    }
}

/// Work of the woken bot itself comes back to it: it goes on at the same hop, or hands nothing on when its place is gone.
fn go_on(host: &Host, target: &Participant, at: Option<&Cursor>, waited_hop: u32) -> BoardStart {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let start = with_flows(host, |f| {
        let before = f.ledger.flows.len();
        let start = at.and_then(|at| f.ledger.continue_on_board(at, &target.id, now_ms));
        (f.ledger.flows.len() != before, start)
    })
    .0;
    match start {
        Some(start) => BoardStart {
            hop: start.hop.max(waited_hop),
            ..start
        },
        None => sealed(waited_hop),
    }
}

/// How the wake enters a bot's conversation.
fn enter_conversation(
    host: &Host,
    wake: &BoardWake,
    target: &Participant,
    cause: Cause,
    post: Option<&PostedBy>,
    waited_hop: u32,
) -> Result<Option<Prepared>, Refusal> {
    let open = |start| open_board(host, &wake.thread, &wake.request_id, start);
    let author = match cause {
        Cause::Person => return open(BoardStart::default()),
        Cause::Host | Cause::WaitOver => return open(sealed(waited_hop)),
        Cause::Unknown => return Err(Refusal::FlowUnknown),
        Cause::Thread(author, _) => author,
    };
    let Some(post) = post else {
        // Without the run that wrote it, a post of this machine is refused like any flow the host does not know.
        if host.store().card(&author).is_some() {
            return Err(Refusal::FlowUnknown);
        }
        // A thread of another machine has no record here, except where this one launched it.
        let at = origin::launched_from(host, &wake.thread, &author);
        return open(go_on(host, target, at.as_ref(), waited_hop));
    };
    let at = post.at.clone().map(|at| Cursor {
        hop: at.hop.max(waited_hop),
        ..at
    });
    if participant(host, &author).is_some_and(|author| author.id == target.id) {
        return open(go_on(host, target, at.as_ref(), waited_hop));
    }
    let message = Message {
        from_thread: &author,
        from_run: &post.run,
        to_thread: &wake.thread,
        delivery: &wake.request_id,
        board: true,
        about: &About::default(),
    };
    prepare_from(host, &message, (at, post.internal))
}

/// The place of a wake in a thread that is not a bot's conversation: a bot's worker, or a thread of nobody's bot. None: it
/// has nothing to do with bots, or its cause is not known.
fn place_in_thread(
    host: &Host,
    wake: &BoardWake,
    target: &Participant,
    cause: &Cause,
    post: Option<&PostedBy>,
    waited: Option<Cursor>,
) -> Option<Cursor> {
    let waited_hop = waited.as_ref().map_or(0, |at| at.hop);
    match cause {
        Cause::WaitOver => waited,
        Cause::Person => {
            let event = wake.event.as_ref()?;
            Some(Cursor::root(&InputId::new(event.as_str())))
        }
        Cause::Thread(author, _) => {
            let at = post?.at.clone()?;
            let author = participant(host, author)?;
            let counts = author.id != target.id && (author.bot || target.bot);
            let follow = author.bot || target.bot || !at.is_root() || at.hop > 0;
            follow.then(|| Cursor {
                hop: at.hop.max(waited_hop) + u32::from(counts),
                ..at
            })
        }
        Cause::Host | Cause::Unknown => None,
    }
}

/// Saves the place under the key of the wake, so its input has it before any run can take it.
fn keep(host: &Host, wake: &BoardWake, at: Cursor) -> (ThreadId, Cursor) {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let place = at.clone();
    with_flows(host, |f| {
        (
            f.ledger
                .start_work(&wake.request_id, at, &wake.thread, None, now_ms),
            (),
        )
    });
    (wake.thread.clone(), place)
}

/// Who wrote the event `wake` is for, and under which request key.
async fn cause(host: &Host, wake: &BoardWake) -> Result<Cause, BoardServiceError> {
    let Some(event_id) = wake.event.clone() else {
        return Ok(match &wake.confirm {
            WakeConfirm::Waiter(_) | WakeConfirm::Timeout(_) => Cause::WaitOver,
            WakeConfirm::Delivery(_) => Cause::Unknown,
            WakeConfirm::Doorbell => Cause::Host,
        });
    };
    if matches!(wake.confirm, WakeConfirm::Doorbell) {
        return Ok(Cause::Host);
    }
    let board = wake.board_id.clone();
    host.board()
        .with_store(move |store| {
            // The event's seq from the board's index, then that one event: no journal scan.
            let Some(seq) = store.event_seq(&board, &event_id)? else {
                return Ok(Cause::Unknown);
            };
            let epoch = store.summary(&board)?.ok_or(BoardError::NotFound)?.epoch;
            let page = match store.read(
                &AuthenticatedPrincipal::Person,
                &BoardReadInput {
                    tail: None,
                    seqs: Vec::new(),
                    channel: None,
                    compact: false,
                    board_id: board.clone(),
                    after_seq: Some(seq.saturating_sub(1)),
                    epoch: Some(epoch),
                    limit: Some(1),
                    query: None,
                },
            ) {
                Ok(page) => page,
                Err(BoardError::EventCompacted { .. }) => return Ok(Cause::Unknown),
                Err(error) => return Err(error),
            };
            let Some(event) = page.events.into_iter().find(|e| e.event_id == event_id) else {
                return Ok(Cause::Unknown);
            };
            let member_id = match event.author {
                BoardPrincipal::Person => return Ok(Cause::Person),
                BoardPrincipal::System => return Ok(Cause::Host),
                BoardPrincipal::Member { member_id } => member_id,
            };
            let members = store.members(
                &AuthenticatedPrincipal::Person,
                &BoardMembersInput {
                    board_id: board,
                    include_inactive: true,
                },
            )?;
            Ok(members
                .members
                .into_iter()
                .find(|m| m.member_id == member_id)
                .map_or(Cause::Unknown, |m| {
                    Cause::Thread(m.thread_key, event.client_request_id)
                }))
        })
        .await
}
