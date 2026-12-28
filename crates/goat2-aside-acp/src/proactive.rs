//! `/proactive`: Aside's Ultrabrowse for this session. It is an effort of the session, which Remote
//! Control takes as `runtimeConfig.proactiveMode` and the CLI as `--effort ultrabrowse`.

use serde_json::json;

use crate::catalog::{AsideCatalog, EFFORT_ULTRABROWSE, clamp_effort};
use crate::errors::AsideError;
use crate::prompt::ExtractedPrompt;
use crate::server::ServerContext;

const COMMAND: &str = "/proactive";
const DEFAULT_EFFORT: &str = "high";

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Toggle,
    Set(bool),
    /// Switch it on and run this.
    Task(String),
}

fn read(prompt: &ExtractedPrompt) -> Option<Request> {
    let rest = prompt.text.strip_prefix(COMMAND)?;
    if rest.starts_with(|c: char| !c.is_whitespace()) {
        return None;
    }
    let alone = prompt.images.is_empty();
    Some(match rest.trim() {
        "" if alone => Request::Toggle,
        "on" if alone => Request::Set(true),
        "off" if alone => Request::Set(false),
        task => Request::Task(task.to_owned()),
    })
}

/// Whether the prompt switches proactive mode on for a task it names.
pub(crate) fn starts_task(prompt: &ExtractedPrompt) -> bool {
    matches!(read(prompt), Some(Request::Task(_)))
}

/// Runs the command when the prompt is one. What is left to send to Aside, or None when the command was
/// all of it and the session has its answer.
pub(crate) async fn run_command(
    ctx: &ServerContext,
    session_id: &str,
    prompt: ExtractedPrompt,
) -> Result<Option<ExtractedPrompt>, AsideError> {
    let Some(request) = read(&prompt) else {
        return Ok(Some(prompt));
    };
    let (_, catalog) = ctx.resolve_catalog(false).await;
    let session = {
        let mut sessions = ctx.sessions.lock().await;
        let session = sessions
            .get_mut(session_id)
            .ok_or_else(|| AsideError::invalid_selection("Session was deleted"))?;
        let on = session.selection.effort == EFFORT_ULTRABROWSE;
        let wanted = match &request {
            Request::Toggle => !on,
            Request::Set(wanted) => *wanted,
            Request::Task(_) => true,
        };
        let model = catalog.find_model(&session.selection.model);
        if wanted && !on {
            if let Some(model) =
                model.filter(|m| !m.efforts.iter().any(|e| e == EFFORT_ULTRABROWSE))
            {
                return Err(AsideError::invalid_selection(format!(
                    "{} has no proactive mode. Pick another Aside model to use it.",
                    model.name
                )));
            }
            session.set_effort(EFFORT_ULTRABROWSE);
        } else if !wanted && on {
            let before = session.effort_before_proactive.take();
            let before = before.as_deref().unwrap_or(DEFAULT_EFFORT);
            let others: Vec<String> = model
                .iter()
                .flat_map(|m| &m.efforts)
                .filter(|effort| *effort != EFFORT_ULTRABROWSE)
                .cloned()
                .collect();
            session.selection.effort = if others.is_empty() {
                before.to_owned()
            } else {
                clamp_effort(before, &others)
            };
        }
        session.clone()
    };
    ctx.persist_session(session_id).await?;
    ctx.send_session_update(
        session_id,
        json!({
            "sessionUpdate": "config_option_update",
            "configOptions": AsideCatalog::build_config_options(&catalog, &session.selection)
        }),
    );
    if let Request::Task(task) = request {
        return Ok(Some(prompt.with_text(task)));
    }
    ctx.push_selection(session_id).await;
    let answer = if session.selection.effort == EFFORT_ULTRABROWSE {
        "Proactive mode (Ultrabrowse) is on for this chat. Send /proactive off to end it."
            .to_owned()
    } else {
        format!(
            "Proactive mode is off. This chat runs at {} effort.",
            session.selection.effort
        )
    };
    ctx.send_session_update(
        session_id,
        json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": answer }
        }),
    );
    Ok(None)
}
