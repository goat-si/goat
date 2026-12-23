//! MCP `terminal.*` handlers (v1 `AgentTerminalMcpService.ts`, `AgentTerminalTokens.ts`,
//! `AgentTerminalState.ts`, `entries/terminal.ts` @ `916b5ccc1b2`).
//!
//! Every call enforces:
//! - Person-only grant approval via [Host::require_grant_with_timeout] (`terminal:read` for
//!   `list`/`read`; `terminal:operate` + `RuntimeMode::FullAccess` for `open`/`write`/`clear`/
//!   `restart`/`close`, with `terminal:operate` covering `terminal:read`).
//! - Process-local HMAC-SHA256 signed handles and cursors bound to `(thread_id, owner, root,
//!   generation, mutable)` so handles cannot be forged, replayed across threads or workspaces,
//!   or used across a host restart.
//! - Live `TerminalInfo` ownership verification (`goat2.data`, `goat2.thread == caller.thread_id`,
//!   `goat2.agent_owner == Some("thread:<caller.thread_id>")`, `!is_tui`, workspace `cwd` match,
//!   and generation equality) so an agent can never read another thread's terminals and can never
//!   mutate person-opened drawer, TUI, or other threads' terminals.
//! - Strict UTF-8 output capping (`DEFAULT_READ_BYTES = 8 KiB`, `MAX_READ_BYTES = 32 KiB`) and
//!   input capping (`MAX_WRITE_BYTES = 16 KiB`).

use std::time::Duration;

use goat2_host_ports::core::mcp_terminal::{
    self as tokens, TerminalPermit, TerminalToken, bounded_lossy_utf8, check_token_binding, denied,
    err, invalid, is_agent_owned, issue_token, read_token, terminal_status,
};
use serde_json::{Value, json};

use crate::api::{
    Caller, ErrorCode, SurfaceResult, TerminalHandleKeyedArgs, TerminalListArgs, TerminalOpenArgs,
    TerminalReadArgs, TerminalWriteArgs,
};
use crate::core::Host;
use crate::grants::Grant;
use crate::terminal::{TerminalError, TerminalInfo, service::TerminalCursor, ws::workspace_env};

pub(crate) const DEFAULT_READ_BYTES: usize = 8 * 1024;
pub(crate) const MAX_READ_BYTES: usize = 32 * 1024;
pub(crate) const MAX_WRITE_BYTES: usize = 16 * 1024;
pub(crate) const MAX_LIST_ENTRIES: usize = 100;
const DEFAULT_TERMINAL_COLS: u16 = 80;
const DEFAULT_TERMINAL_ROWS: u16 = 24;

#[allow(clippy::result_large_err)]
async fn permit_for(host: &Host, caller: &Caller) -> Result<TerminalPermit, SurfaceResult> {
    let Some(card) = host.inner.store.card(&caller.thread_id) else {
        return Err(denied("The calling thread is missing."));
    };
    if card.archived_at.is_some() {
        return Err(denied("The calling thread is archived."));
    }
    let root = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .map_err(|err| {
            SurfaceResult::err(
                ErrorCode::Unavailable,
                "worktree_missing",
                err.to_string(),
                false,
            )
        })
        .and_then(|cwd| {
            if cwd.trim().is_empty() {
                Err(invalid("The calling thread has no workspace directory."))
            } else {
                Ok(cwd)
            }
        })?;
    let owner = format!("thread:{}", caller.thread_id.as_str());
    let env = workspace_env(card.workspace, &host.inner.opts.data_dir);
    Ok(TerminalPermit { owner, root, env })
}

fn result_json(
    host: &Host,
    caller: &Caller,
    permit: &TerminalPermit,
    info: &TerminalInfo,
    status_override: Option<&'static str>,
) -> Value {
    let owned = is_agent_owned(info, caller, permit);
    let generation = host.inner.files.terminals().generation(&info.address);
    let handle = issue_token(
        host.inner.files.terminal_token_secret(),
        &TerminalToken {
            thread_id: caller.thread_id.as_str().to_owned(),
            terminal_id: info.address.clone(),
            generation,
            owner: permit.owner.clone(),
            root: permit.root.clone(),
            mutable: owned,
            epoch: None,
            position: None,
        },
    );
    json!({
        "handle": handle,
        "status": status_override.unwrap_or_else(|| terminal_status(info)),
        "owned": owned,
        "pid": Value::Null,
        "exitCode": info.exit_code,
    })
}

fn map_terminal_error(error: TerminalError) -> SurfaceResult {
    tokens::map_terminal_error(error, crate::bot::pool_brain::deadline_refusal)
}

async fn require_grant(
    host: &Host,
    caller: &Caller,
    grant: Grant,
    path: &str,
) -> Result<(), SurfaceResult> {
    host.require_grant_with_timeout(caller, grant, path, host.inner.opts.grant_wait)
        .await
}

async fn recheck_grant(
    host: &Host,
    caller: &Caller,
    grant: Grant,
    path: &str,
) -> Result<(), SurfaceResult> {
    host.require_grant_with_timeout(caller, grant, path, Duration::ZERO)
        .await
}

/// Pre-key-reservation authorization for the 5 keyed `terminal.*` mutations.
#[allow(clippy::result_large_err)]
pub async fn authorize_operate(
    host: &Host,
    caller: &Caller,
    path: &str,
    handle: Option<&str>,
) -> Result<(), SurfaceResult> {
    if host
        .inner
        .store
        .card(&caller.thread_id)
        .is_some_and(|card| host.card_in_plan_mode(&card))
    {
        return Err(crate::core::plan_mode_read_only_error(path));
    }
    require_grant(host, caller, Grant::TerminalOperate, path).await?;
    let permit = permit_for(host, caller).await?;
    if let Some(raw) = handle {
        let token = read_token(host.inner.files.terminal_token_secret(), raw)?;
        check_token_binding(caller, &permit, &token)?;
        if !token.mutable {
            return Err(denied(
                "Only an agent terminal's authenticated opener may mutate it.",
            ));
        }
    }
    Ok(())
}

pub async fn list(host: &Host, caller: &Caller, _args: TerminalListArgs) -> SurfaceResult {
    if let Err(refusal) = require_grant(host, caller, Grant::TerminalRead, "terminal.list").await {
        return refusal;
    }
    let permit = match permit_for(host, caller).await {
        Ok(permit) => permit,
        Err(refusal) => return refusal,
    };
    let all = match host
        .inner
        .files
        .terminals()
        .list(caller.thread_id.as_str())
        .await
    {
        Ok(list) => list,
        Err(error) => return map_terminal_error(error),
    };
    if let Err(refusal) = recheck_grant(host, caller, Grant::TerminalRead, "terminal.list").await {
        return refusal;
    }
    let truncated = all.len() > MAX_LIST_ENTRIES;
    let terminals: Vec<Value> = all
        .into_iter()
        .filter(|info| info.thread_id == caller.thread_id.as_str())
        .take(MAX_LIST_ENTRIES)
        .map(|info| result_json(host, caller, &permit, &info, None))
        .collect();
    SurfaceResult::ok(json!({
        "terminals": terminals,
        "truncated": truncated,
    }))
}

pub async fn read(host: &Host, caller: &Caller, args: TerminalReadArgs) -> SurfaceResult {
    let max_bytes = match args.max_bytes {
        Some(n) if (1..=MAX_READ_BYTES as u32).contains(&n) => n as usize,
        Some(_) => return invalid("Invalid terminal read position or byte budget."),
        None => DEFAULT_READ_BYTES,
    };
    if let Err(refusal) = require_grant(host, caller, Grant::TerminalRead, "terminal.read").await {
        return refusal;
    }
    let permit = match permit_for(host, caller).await {
        Ok(permit) => permit,
        Err(refusal) => return refusal,
    };
    let handle = match read_token(host.inner.files.terminal_token_secret(), &args.handle) {
        Ok(token) => token,
        Err(refusal) => return refusal,
    };
    if let Err(refusal) = check_token_binding(caller, &permit, &handle) {
        return refusal;
    }
    let cursor = match args.cursor.as_deref() {
        Some(raw) => {
            let parsed = match read_token(host.inner.files.terminal_token_secret(), raw) {
                Ok(token) => token,
                Err(refusal) => return refusal,
            };
            if let Err(refusal) = check_token_binding(caller, &permit, &parsed) {
                return refusal;
            }
            if parsed.terminal_id != handle.terminal_id
                || parsed.epoch.is_none()
                || parsed.position.is_none()
            {
                return invalid(
                    "The cursor belongs to another terminal or has no output position.",
                );
            }
            Some(parsed)
        }
        None => None,
    };
    let info = match host
        .inner
        .files
        .terminals()
        .record(&handle.terminal_id)
        .await
    {
        Ok(info) => info,
        Err(error) => return map_terminal_error(error),
    };
    if info.thread_id != caller.thread_id.as_str() {
        return denied("This terminal handle belongs to another opener, binding or workspace.");
    }
    let current_gen = host.inner.files.terminals().generation(&info.address);
    let requested_gen = cursor
        .as_ref()
        .map(|c| c.generation)
        .unwrap_or(handle.generation);
    let gen_reset = requested_gen != current_gen;
    let from_cursor = if gen_reset {
        None
    } else {
        cursor.as_ref().and_then(|c| {
            Some(TerminalCursor {
                epoch: c.epoch?,
                position: c.position?,
            })
        })
    };
    let (read, end_position) = match host
        .inner
        .files
        .terminals()
        .read_for_mcp(&info.address, from_cursor, max_bytes, info.cols, info.rows)
        .await
    {
        Ok(page) => page,
        Err(error) => return map_terminal_error(error),
    };
    if !gen_reset
        && let Some(requested) = from_cursor
        && requested.epoch == read.epoch
        && requested.position > end_position
    {
        return invalid("Terminal position exceeds available output.");
    }
    if let Err(refusal) = recheck_grant(host, caller, Grant::TerminalRead, "terminal.read").await {
        return refusal;
    }
    let raw_len = read.read.data.len();
    let (data, consumed_raw) = bounded_lossy_utf8(&read.read.data, max_bytes);
    let slice_start = read.read.position.saturating_sub(raw_len as u64);
    let (actual_position, actual_eof) = if consumed_raw < raw_len {
        (slice_start.saturating_add(consumed_raw as u64), false)
    } else {
        (read.read.position, read.read.eof)
    };
    let gap = gen_reset || read.reset || read.read.gap;
    let next_cursor = issue_token(
        host.inner.files.terminal_token_secret(),
        &TerminalToken {
            thread_id: handle.thread_id,
            terminal_id: handle.terminal_id,
            generation: current_gen,
            owner: handle.owner,
            root: handle.root,
            mutable: is_agent_owned(&info, caller, &permit),
            epoch: Some(read.epoch),
            position: Some(actual_position),
        },
    );
    SurfaceResult::ok(json!({
        "data": data,
        "nextCursor": next_cursor,
        "retainedStart": read.read.retained_start,
        "gap": gap,
        "status": terminal_status(&info),
        "eof": actual_eof,
    }))
}

pub async fn open(host: &Host, caller: &Caller, _args: TerminalOpenArgs) -> SurfaceResult {
    if let Err(refusal) = require_grant(host, caller, Grant::TerminalOperate, "terminal.open").await
    {
        return refusal;
    }
    let permit = match permit_for(host, caller).await {
        Ok(permit) => permit,
        Err(refusal) => return refusal,
    };
    // Nothing awaits from here to the spawn: the Pool brain deadline of this call still holds.
    if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
        return refusal;
    }
    let info = match host
        .inner
        .files
        .terminals()
        .open_agent(
            caller.thread_id.as_str(),
            &permit.root,
            permit.env.clone(),
            &permit.owner,
            DEFAULT_TERMINAL_COLS,
            DEFAULT_TERMINAL_ROWS,
        )
        .await
    {
        Ok(info) => info,
        Err(error) => return map_terminal_error(error),
    };
    SurfaceResult::ok(result_json(host, caller, &permit, &info, None))
}

#[allow(clippy::result_large_err)]
async fn load_owned_for_mutation(
    host: &Host,
    caller: &Caller,
    path: &str,
    raw_handle: &str,
) -> Result<(TerminalPermit, TerminalInfo), SurfaceResult> {
    require_grant(host, caller, Grant::TerminalOperate, path).await?;
    let permit = permit_for(host, caller).await?;
    let token = read_token(host.inner.files.terminal_token_secret(), raw_handle)?;
    check_token_binding(caller, &permit, &token)?;
    if !token.mutable {
        return Err(denied(
            "Only an agent terminal's authenticated opener may mutate it.",
        ));
    }
    let info = host
        .inner
        .files
        .terminals()
        .record(&token.terminal_id)
        .await
        .map_err(map_terminal_error)?;
    if !is_agent_owned(&info, caller, &permit) {
        return Err(denied("Only the terminal opener may mutate it."));
    }
    if host.inner.files.terminals().generation(&info.address) != token.generation {
        return Err(err(
            ErrorCode::Conflict,
            "conflict",
            "Terminal generation has changed.",
        ));
    }
    recheck_grant(host, caller, Grant::TerminalOperate, path).await?;
    // The callers mutate with no await after this: the Pool brain deadline of the call still holds.
    if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
        return Err(refusal);
    }
    Ok((permit, info))
}

pub async fn write(host: &Host, caller: &Caller, args: TerminalWriteArgs) -> SurfaceResult {
    if args.data.is_empty() || args.data.len() > MAX_WRITE_BYTES {
        return invalid(
            "Invalid terminal operation or input; input must be between 1 byte and 16 KiB.",
        );
    }
    let (permit, info) =
        match load_owned_for_mutation(host, caller, "terminal.write", &args.handle).await {
            Ok(pair) => pair,
            Err(refusal) => return refusal,
        };
    if !info.live {
        return err(ErrorCode::Conflict, "conflict", "Terminal has exited.");
    }
    if let Err(error) = host
        .inner
        .files
        .terminals()
        .write_for_mcp(&info.address, args.data.as_bytes(), info.cols, info.rows)
        .await
    {
        return map_terminal_error(error);
    }
    SurfaceResult::ok(result_json(host, caller, &permit, &info, None))
}

pub async fn clear(host: &Host, caller: &Caller, args: TerminalHandleKeyedArgs) -> SurfaceResult {
    let (permit, info) =
        match load_owned_for_mutation(host, caller, "terminal.clear", &args.handle).await {
            Ok(pair) => pair,
            Err(refusal) => return refusal,
        };
    if let Err(error) = host.inner.files.terminals().clear(&info.address).await {
        return map_terminal_error(error);
    }
    SurfaceResult::ok(result_json(host, caller, &permit, &info, None))
}

pub async fn restart(host: &Host, caller: &Caller, args: TerminalHandleKeyedArgs) -> SurfaceResult {
    let (permit, info) =
        match load_owned_for_mutation(host, caller, "terminal.restart", &args.handle).await {
            Ok(pair) => pair,
            Err(refusal) => return refusal,
        };
    let env = permit.env.clone();
    let restarted = match host
        .inner
        .files
        .terminals()
        .restart(
            &info.address,
            info.cols.max(1),
            info.rows.max(1),
            move |_| env,
        )
        .await
    {
        Ok(next) => next,
        Err(error) => return map_terminal_error(error),
    };
    SurfaceResult::ok(result_json(host, caller, &permit, &restarted, None))
}

pub async fn close(host: &Host, caller: &Caller, args: TerminalHandleKeyedArgs) -> SurfaceResult {
    let (permit, info) =
        match load_owned_for_mutation(host, caller, "terminal.close", &args.handle).await {
            Ok(pair) => pair,
            Err(refusal) => return refusal,
        };
    if let Err(error) = host.inner.files.terminals().close(&info.address).await {
        return map_terminal_error(error);
    }
    SurfaceResult::ok(result_json(host, caller, &permit, &info, Some("closed")))
}
