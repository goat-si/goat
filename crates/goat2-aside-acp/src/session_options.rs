//! `session/set_config_option` and `session/set_mode`: the model, effort, speed and mode of a session.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::catalog::{AsideCatalog, MODE_FULL_ACCESS, MODE_GUARD};
use crate::errors::{AsideError, ERR_INVALID_PARAMS};
use crate::server::{LiveSession, ServerContext};

pub(crate) async fn handle_set_config_option(
    ctx: &Arc<ServerContext>,
    id: Option<Value>,
    params: Value,
) {
    let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Missing sessionId"));
        }
        return;
    };
    let config_id = params
        .get("configId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let value_str = params
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();

    let (_, catalog) = ctx.resolve_catalog(false).await;
    let updated_sess = {
        let mut sessions = ctx.sessions.lock().await;
        let Some(sess) = sessions.get_mut(session_id) else {
            if let Some(req_id) = id {
                ctx.send_message(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": ERR_INVALID_PARAMS, "message": "Unknown sessionId" }
                }));
            }
            return;
        };
        match config_id {
            "model" if !value_str.is_empty() => sess.selection.model = value_str.to_owned(),
            "thought_level" | "effort" if !value_str.is_empty() => {
                sess.set_effort(value_str);
            }
            "serviceTier" | "speed" if !value_str.is_empty() => {
                if let Err(err) = goat2_engine_api::service_tier_policy::validate_aside_speed(
                    &sess.selection.model,
                    Some(value_str),
                ) {
                    if let Some(req_id) = id {
                        ctx.send_error(req_id, &AsideError::invalid_selection(err.to_string()));
                    }
                    return;
                }
                sess.selection.speed = value_str.to_owned();
            }
            "mode" | "permission_mode"
                if value_str == MODE_GUARD || value_str == MODE_FULL_ACCESS =>
            {
                sess.selection.mode = value_str.to_owned();
            }
            "mode" | "permission_mode" => {
                if let Some(req_id) = id {
                    ctx.send_error(
                        req_id,
                        &AsideError::invalid_selection(format!("Invalid mode: {value_str}")),
                    );
                }
                return;
            }
            _ => {}
        }
        catalog.clamp_selection(&mut sess.selection);
        sess.clone()
    };

    if let Err(err) = ctx.persist_session(session_id).await {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &err);
        }
        return;
    }

    show_and_push_options(
        ctx,
        id,
        &updated_sess,
        &catalog,
        |options| json!({ "configOptions": options }),
    );
}

/// Shows the session's options to the client, answers the request and applies them in Aside. That may take
/// long, and the client takes a request without an answer for a bridge that hangs. A turn waits for it.
fn show_and_push_options(
    ctx: &Arc<ServerContext>,
    id: Option<Value>,
    session: &LiveSession,
    catalog: &AsideCatalog,
    result: impl FnOnce(&[Value]) -> Value,
) {
    let options = catalog.build_config_options(&session.selection, session.transport);
    let result = result(&options);
    ctx.send_session_update(
        &session.acp_session_id,
        json!({ "sessionUpdate": "config_option_update", "configOptions": options }),
    );
    if let Some(req_id) = id {
        ctx.send_response(req_id, result);
    }
    let (ctx, session_id) = (Arc::clone(ctx), session.acp_session_id.clone());
    tokio::spawn(async move { ctx.push_selection(&session_id).await });
}

pub(crate) async fn handle_set_mode(ctx: &Arc<ServerContext>, id: Option<Value>, params: Value) {
    let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Missing sessionId"));
        }
        return;
    };
    let Some(mode_id) = params.get("modeId").and_then(Value::as_str) else {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Missing modeId"));
        }
        return;
    };
    let normalized = match mode_id {
        MODE_GUARD | "ask" => MODE_GUARD,
        MODE_FULL_ACCESS => MODE_FULL_ACCESS,
        other => {
            if let Some(req_id) = id {
                ctx.send_error(
                    req_id,
                    &AsideError::invalid_selection(format!("Unsupported modeId: {other}")),
                );
            }
            return;
        }
    };
    let updated_sess = {
        let mut sessions = ctx.sessions.lock().await;
        let Some(sess) = sessions.get_mut(session_id) else {
            if let Some(req_id) = id {
                ctx.send_error(req_id, &AsideError::invalid_selection("Unknown sessionId"));
            }
            return;
        };
        sess.selection.mode = normalized.to_owned();
        sess.clone()
    };
    if let Err(err) = ctx.persist_session(session_id).await {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &err);
        }
        return;
    }
    ctx.send_session_update(
        session_id,
        json!({
            "sessionUpdate": "current_mode_update",
            "currentModeId": normalized
        }),
    );
    let (_, catalog) = ctx.resolve_catalog(false).await;
    show_and_push_options(ctx, id, &updated_sess, &catalog, |_| json!({}));
}
