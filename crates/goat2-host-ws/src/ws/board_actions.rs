//! WebSocket board actions executed as the person ([super::serve]).

use goat2_contracts::{
    BOARD_WS_LIST_MAX, BOT_ROOMS_LIST_MAX, BoardChannelOp, BoardErrorCode, BoardId, BoardJoinInput,
    BoardJoinResult, BoardMembersInput, BoardThreadBoard, BoardThreadBoards, BoardWsAction,
    BoardWsActionResult, BotId, BotProfile, BotRoom, BotRooms, ThreadId,
};
use goat2_host_ports::board::{
    BoardCaller, BoardEffectiveWakePolicy, BoardServiceError, BoardServiceResult, HostBoardRuntime,
};

use super::BoardHub;
use crate::api::WsHost;

/// Runs one action as the person.
pub(super) async fn act(
    hub: &BoardHub,
    host: &dyn WsHost,
    action: BoardWsAction,
    v2: bool,
) -> BoardServiceResult<BoardWsActionResult> {
    let service = hub.runtime().service_dyn();
    let person = BoardCaller::Person;
    Ok(match action {
        BoardWsAction::Post { input } => {
            let _write = host
                .begin_board_write(&input.board_id)
                .await
                .map_err(|reason| {
                    BoardServiceError::new(
                        BoardErrorCode::Busy,
                        format!("This board's Hub takes no writes now ({reason}); retry"),
                    )
                })?;
            BoardWsActionResult::Post {
                result: Box::new(service.post(&person, input).await?),
            }
        }
        BoardWsAction::Channel { input } => {
            let board_id = input.board_id.clone();
            let writes = input.op != BoardChannelOp::List;
            let _write = if writes {
                host.begin_board_write(&board_id).await.map_err(|reason| {
                    BoardServiceError::new(
                        BoardErrorCode::Busy,
                        format!("This board's Hub takes no writes now ({reason}); retry"),
                    )
                })?
            } else {
                None
            };
            let result = service.channel(&person, input).await?;
            if writes {
                hub.nudge(&board_id);
            }
            BoardWsActionResult::Channel {
                result: Box::new(result),
            }
        }
        // The person resolves a Needs-you item (the store refuses anything else from the person).
        BoardWsAction::Ack { input } => {
            let _write = host
                .begin_board_write(&input.board_id)
                .await
                .map_err(|reason| {
                    BoardServiceError::new(
                        BoardErrorCode::Busy,
                        format!("This board's Hub takes no writes now ({reason}); retry"),
                    )
                })?;
            BoardWsActionResult::Ack {
                result: Box::new(service.ack(&person, input).await?),
            }
        }
        BoardWsAction::Join { input } => BoardWsActionResult::Join {
            result: Box::new(service.join(&person, input).await?),
        },
        BoardWsAction::Leave { input } => {
            let board_id = input.board_id.clone();
            let result = service.leave(&person, input).await?;
            hub.nudge(&board_id);
            BoardWsActionResult::Leave {
                result: Box::new(result),
            }
        }
        BoardWsAction::PlanUpdate { input } => {
            let board_id = input.board_id.clone();
            let result = plan_update_compat(service.as_ref(), &person, input, v2).await?;
            hub.nudge(&board_id);
            BoardWsActionResult::PlanUpdate {
                result: Box::new(result),
            }
        }
        BoardWsAction::Read { input } => BoardWsActionResult::Read {
            result: Box::new(service.read(&person, input).await?),
        },
        BoardWsAction::Members { input } => {
            let mut result = service.members(&person, input).await?;
            goat2_host_ports::board::enrich_members(host, &mut result, false);
            BoardWsActionResult::Members {
                result: Box::new(result),
            }
        }
        BoardWsAction::PlanRead { input } => {
            let mut result = service.plan_read(&person, input).await?;
            if !v2 {
                super::strip_plan_v2(&mut result.plan);
            }
            BoardWsActionResult::PlanRead {
                result: Box::new(result),
            }
        }
        BoardWsAction::Summary { board_id } => BoardWsActionResult::Summary {
            summary: service.summary(&person, &board_id).await?.map(Box::new),
            board_id,
        },
        BoardWsAction::ListForThread { thread_id } => BoardWsActionResult::ListForThread {
            result: Box::new(list_for_thread(hub.runtime(), thread_id).await?),
        },
        BoardWsAction::ListBotRooms {} => BoardWsActionResult::ListBotRooms {
            result: Box::new(list_bot_rooms(hub.runtime(), &host.bots()).await?),
        },
        BoardWsAction::JoinThread {
            board_id,
            alias,
            thread_id,
        } => {
            let _write = host.begin_board_write(&board_id).await.map_err(|reason| {
                BoardServiceError::new(
                    BoardErrorCode::Busy,
                    format!("This board's Hub takes no writes now ({reason}); retry"),
                )
            })?;
            let result = join_thread(hub.runtime(), host, &board_id, thread_id, alias).await?;
            hub.nudge(&board_id);
            BoardWsActionResult::JoinThread {
                result: Box::new(result),
            }
        }
        BoardWsAction::Status { board_id } => BoardWsActionResult::Status {
            result: Box::new(host.board_status(&board_id).await?),
        },
        BoardWsAction::Wake { input } => BoardWsActionResult::Wake {
            result: Box::new(host.board_wake(input).await?),
        },
    })
}

/// Preserves v2 outcome metadata when a legacy (non-v2) client submits a plan update.
/// Fails closed if reading the current plan fails so a transient error never strips metadata.
pub(super) async fn plan_update_compat(
    service: &dyn goat2_host_ports::board::BoardService,
    person: &BoardCaller,
    mut input: goat2_contracts::BoardPlanUpdateInput,
    v2: bool,
) -> BoardServiceResult<goat2_contracts::BoardPlanUpdateResult> {
    if !v2 {
        let current = service
            .plan_read(
                person,
                goat2_contracts::BoardPlanReadInput {
                    board_id: input.board_id.clone(),
                },
            )
            .await?;
        if current.plan.revision == input.expected_revision {
            let prev: std::collections::HashMap<_, _> = current
                .plan
                .outcomes
                .into_iter()
                .map(|o| (o.id, (o.channel, o.members)))
                .collect();
            for outcome in &mut input.outcomes {
                if let Some((ch, mem)) = prev.get(&outcome.id) {
                    if outcome.channel.is_none() {
                        outcome.channel = ch.clone();
                    }
                    if outcome.members.is_empty() {
                        outcome.members = mem.clone();
                    }
                }
            }
        }
    }
    let mut result = service.plan_update(person, input).await?;
    if !v2 {
        super::strip_plan_v2(&mut result.plan);
    }
    Ok(result)
}

/// The person enrols `thread_id` on the owner's board as an explicit member (it sees nothing posted
/// before its join). Both threads must exist here and share a partition; the board is created when
/// the owner has none yet.
async fn join_thread(
    runtime: &HostBoardRuntime,
    host: &dyn WsHost,
    board_id: &BoardId,
    thread_id: ThreadId,
    alias: Option<String>,
) -> BoardServiceResult<BoardJoinResult> {
    let Some(owner) = board_id.owner_thread_id() else {
        return Err(BoardServiceError::new(
            BoardErrorCode::InvalidInput,
            "invalid board id",
        ));
    };
    if owner == thread_id {
        return Err(BoardServiceError::new(
            BoardErrorCode::InvalidInput,
            "the owner is already on its own board",
        ));
    }
    let threads = host.store();
    for (thread, role) in [(&owner, "owner"), (&thread_id, "thread")] {
        if threads.card(thread).is_none() {
            return Err(BoardServiceError::new(
                BoardErrorCode::NotFound,
                format!("no such {role} thread on this host"),
            ));
        }
    }
    let partition_of = |thread| {
        host.board_partition(thread).ok_or_else(|| {
            BoardServiceError::new(
                BoardErrorCode::Forbidden,
                "cannot determine board trust partition",
            )
        })
    };
    let partition = partition_of(&thread_id)?;
    let owner_partition = partition_of(&owner)?;
    if partition != owner_partition {
        return Err(BoardServiceError::new(
            BoardErrorCode::Forbidden,
            "the thread and the board's owner are in different trust partitions",
        ));
    }
    let service = runtime.service_dyn();
    // An existing board may have been created before joins checked lineage. Verify
    // the owner's stored partition too, even if both threads now agree.
    let owner_caller = BoardCaller::thread(owner.clone(), owner_partition);
    if service.summary(&owner_caller, board_id).await?.is_none() {
        runtime
            .create_board(
                owner,
                owner_partition,
                BoardEffectiveWakePolicy::for_new_board(None),
            )
            .await?;
    }
    let caller = BoardCaller::thread(thread_id, partition);
    service
        .join(
            &caller,
            BoardJoinInput {
                alias,
                channels: Vec::new(),
                board_id: board_id.clone(),
            },
        )
        .await
}

/// The boards `thread_id` owns or is an active member of: its own first, then by board id.
async fn list_for_thread(
    runtime: &HostBoardRuntime,
    thread_id: ThreadId,
) -> BoardServiceResult<BoardThreadBoards> {
    let root = runtime.threads_root().to_path_buf();
    let mut candidates = runtime
        .with_store(move |_| {
            let mut boards = Vec::new();
            let entries = match std::fs::read_dir(&root) {
                Ok(entries) => entries,
                // No thread has a folder yet: no boards.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(boards),
                Err(error) => return Err(error.into()),
            };
            {
                for entry in entries {
                    let entry = entry?;
                    let name = entry.file_name();
                    let Some(name) = name.to_str() else { continue };
                    // A board folder is a real folder; a link is never followed.
                    let is_dir = std::fs::symlink_metadata(entry.path().join("board"))
                        .is_ok_and(|meta| meta.is_dir());
                    if is_dir {
                        boards.push(BoardId::for_owner(&ThreadId::new(name)));
                    }
                }
            }
            Ok(boards)
        })
        .await?;
    let own = BoardId::for_owner(&thread_id);
    candidates.sort_by_key(|board| (board != &own, board.clone()));
    let service = runtime.service_dyn();
    let mut boards = Vec::new();
    let mut truncated = false;
    for board_id in candidates {
        let input = BoardMembersInput {
            board_id: board_id.clone(),
            include_inactive: false,
        };
        let members = match service.members(&BoardCaller::Person, input).await {
            Ok(members) => members,
            // A folder that holds no readable board (removed meanwhile, or not a board) is skipped;
            // a storage failure is the caller's error, never a silently shorter list.
            Err(error) if error.code() == BoardErrorCode::NotFound => continue,
            // Another thread's board that goes with its thread right now is no failure of this list.
            Err(error)
                if error.code() == BoardErrorCode::Busy && runtime.store().is_going(&board_id) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let Some(membership) = members
            .members
            .into_iter()
            .find(|member| member.thread_key == thread_id)
        else {
            continue;
        };
        let Ok(Some(summary)) = service.summary(&BoardCaller::Person, &board_id).await else {
            continue;
        };
        if boards.len() == BOARD_WS_LIST_MAX {
            truncated = true;
            break;
        }
        boards.push(BoardThreadBoard {
            summary,
            membership,
        });
    }
    Ok(BoardThreadBoards {
        thread_id,
        boards,
        truncated,
    })
}

/// The boards two or more of `bots` are active on, the most recently active first. A thread counts for
/// a bot only when it is one of that bot's own chats, so a bot's coding threads never make a room.
pub(super) async fn list_bot_rooms(
    runtime: &HostBoardRuntime,
    bots: &[BotProfile],
) -> BoardServiceResult<BotRooms> {
    if bots.len() < 2 {
        return Ok(BotRooms {
            rooms: Vec::new(),
            truncated: false,
        });
    }
    let bot_of = |thread: &ThreadId| -> Option<BotId> {
        bots.iter()
            .find(|bot| bot.archived_at.is_none() && bot.owns_chat(thread))
            .map(|bot| bot.bot_id.clone())
    };
    let owners = runtime.with_store(|store| store.board_owners()).await?;
    let service = runtime.service_dyn();
    let mut rooms = Vec::new();
    for owner_thread_id in owners {
        let board_id = BoardId::for_owner(&owner_thread_id);
        let input = BoardMembersInput {
            board_id: board_id.clone(),
            include_inactive: false,
        };
        let mut members = match service.members(&BoardCaller::Person, input).await {
            Ok(members) => members.members,
            // Removed since the folder was listed.
            Err(error) if error.code() == BoardErrorCode::NotFound => continue,
            // One board that cannot be read does not hide the others.
            Err(error) => {
                tracing::warn!(board = %board_id, code = ?error.code(), "board left out of the bot rooms");
                continue;
            }
        };
        members.sort_by_key(|member| (member.thread_key != owner_thread_id, member.joined_at_seq));
        let mut bot_ids: Vec<BotId> = Vec::new();
        for bot in members
            .iter()
            .filter_map(|member| bot_of(&member.thread_key))
        {
            if !bot_ids.contains(&bot) {
                bot_ids.push(bot);
            }
        }
        if bot_ids.len() < 2 {
            continue;
        }
        let summary = match service.summary(&BoardCaller::Person, &board_id).await {
            Ok(Some(summary)) => summary,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(board = %board_id, code = ?error.code(), "board left out of the bot rooms");
                continue;
            }
        };
        if summary.tombstoned {
            continue;
        }
        rooms.push(BotRoom {
            board_id,
            owner_thread_id,
            bot_ids,
            last_event_at: summary.last_event_at,
        });
    }
    rooms.sort_by(|a, b| {
        b.last_event_at
            .cmp(&a.last_event_at)
            .then_with(|| a.board_id.cmp(&b.board_id))
    });
    let truncated = rooms.len() > BOT_ROOMS_LIST_MAX;
    rooms.truncate(BOT_ROOMS_LIST_MAX);
    Ok(BotRooms { rooms, truncated })
}
