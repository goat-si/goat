//! Running one command: the boxed part functions and their partition.

use super::*;

/// Runs one command. The arms live in part functions (execute_0 to execute_10), each built in its own frame and
/// boxed ([execute_part]): a debug build keeps every temporary of a function in its stack frame, so the
/// single match these arms were (about 860 KiB of frame, measured) pushed 2 MiB test threads near
/// their limit; now a command pays only its own part's frame. A new Command needs an arm in one
/// execute_N and the same N in [execute_part], which lists every variant (no wildcard), so a new
/// variant is a compile error there until it is placed.
pub(super) async fn execute(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> Executed {
    // Serialize same-bot changes before taking a Hub write, through its finish.
    let _lifecycle = match &frame {
        Command::UpdateBot { bot_id, .. }
        | Command::ResetBotMemory { bot_id, .. }
        | Command::WriteBotNotes { bot_id, .. }
        | Command::BotChatTab { bot_id, .. } => {
            Some(crate::bot::commands::lock_bot_lifecycle(bot_id).await)
        }
        _ => None,
    };
    let part = execute_part(&frame);
    let protected = bot_writes::protected(host, &frame)?;
    let effect = execute_boxed(
        part,
        host,
        frame,
        arrived,
        conn_id,
        conn_alive,
        restrict_workspace,
    );
    bot_writes::run(host, protected, effect).await
}

pub use goat2_host_ports::core::commands::execute_part;

/// One part of [execute], built in its own frame and boxed.
#[inline(never)]
fn execute_boxed<'a>(
    part: u8,
    host: &'a Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&'a Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + 'a>> {
    match part {
        0 => Box::pin(execute_0(host, frame, arrived)),
        1 => Box::pin(execute_1(host, frame, arrived, conn_id, conn_alive)),
        2 => Box::pin(execute_2(host, frame, arrived)),
        3 => Box::pin(execute_3(host, frame, arrived)),
        4 => Box::pin(execute_4(
            host,
            frame,
            arrived,
            conn_id != 0 && conn_alive.is_some() && !restrict_workspace,
            conn_id != 0 && conn_alive.is_some() && restrict_workspace,
        )),
        5 => Box::pin(execute_5(host, frame, arrived)),
        6 => Box::pin(execute_6(host, frame, arrived)),
        7 => Box::pin(execute_7(host, frame, arrived)),
        8 => Box::pin(execute_8(host, frame, arrived, restrict_workspace)),
        9 => Box::pin(execute_9(host, frame, arrived)),
        11 => Box::pin(execute_11(host, frame)),
        12 => Box::pin(execute_12(host, frame)),
        13 => Box::pin(execute_13(host, frame)),
        14 => Box::pin(execute_14(host, frame)),
        15 => Box::pin(async move {
            crate::forge::ws::pr_writes::execute_write(host, host.inner.forge.host(), frame)
                .await
                .map_err(Into::into)
        }),
        16 => Box::pin(execute_16(host, frame)),
        _ => Box::pin(execute_10(host, frame, arrived)),
    }
}
