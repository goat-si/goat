// Parity-Pair: packages/goat2-client/src/cloudThread.ts
//! A cloud session as a row among the threads: its key, its status, and where it stands in Priority.
//!
//! The rules are those of a thread. A session is no thread on its host, so what a person did with its row (`CloudThreadMarks`) is kept
//! on their device.

use std::collections::HashMap;

use goat2_contracts::{CloudAgentLifecycle, CloudAgentResult, CloudAgentSessionState};
use serde::{Deserialize, Serialize};

use super::{CloudAgentsError, read, read_result, wrong_kind};

/// A thread's own status names (`ThreadStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudThreadStatus {
    Queued,
    Running,
    NeedsYou,
    Failed,
    Idle,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CloudThreadMarks {
    pub visited_at: Option<String>,
    /// The person marked the row as unread.
    pub unread: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudThread {
    pub key: String,
    pub status: CloudThreadStatus,
    pub unread: bool,
    /// 0: waits for the person. 1: works. 2: has something unread. None: not in Priority.
    pub rank: Option<u8>,
    /// Priority's order within a rank. A look at the provider never moves it.
    pub prompted_at: String,
}

/// The row's key. The parts cannot run into each other, because no id of a machine or a session holds a colon.
pub fn cloud_thread_key(node_id: Option<&str>, session_id: &str) -> String {
    format!("cloud:{}:{session_id}", node_id.unwrap_or("local"))
}

fn status(lifecycle: &CloudAgentLifecycle) -> CloudThreadStatus {
    use CloudAgentLifecycle as L;
    match lifecycle {
        L::Submitting => CloudThreadStatus::Queued,
        L::Booting | L::Running => CloudThreadStatus::Running,
        L::WaitingInput | L::BudgetPaused | L::Unconfirmed => CloudThreadStatus::NeedsYou,
        L::Failed => CloudThreadStatus::Failed,
        // A state the provider does not tell, or a newer one, asks nothing of a person.
        L::PrReady | L::Sleeping | L::Expired | L::Unknown(_) => CloudThreadStatus::Idle,
    }
}

/// A time as hosts and apps write it, `YYYY-MM-DDTHH:MM:SS[.fraction]Z`, in a form that compares. This layer has no calendar and needs none.
fn instant(at: &str) -> Option<(&str, u32)> {
    let (whole, fraction) = at.strip_suffix('Z')?.split_at_checked(19)?;
    let shape = whole.bytes().enumerate().all(|(at, byte)| match at {
        4 | 7 => byte == b'-',
        10 => byte == b'T',
        13 | 16 => byte == b':',
        _ => byte.is_ascii_digit(),
    });
    let digits = match fraction {
        "" => "0",
        fraction => fraction.strip_prefix('.')?,
    };
    let plain = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    // Milliseconds, as the other client reads it.
    let millis = format!("{digits:0<3}").get(..3)?.parse().ok()?;
    (shape && plain).then_some((whole, millis))
}

pub fn cloud_thread(
    session: &CloudAgentSessionState,
    node_id: Option<&str>,
    marks: &CloudThreadMarks,
) -> CloudThread {
    let status = status(&session.lifecycle);
    let prompted_at = session.last_prompt_at.as_ref();
    let prompted_at = prompted_at.unwrap_or(&session.created_at);
    // Whoever sends a message has seen what came before it.
    let seen = [marks.visited_at.as_deref(), Some(prompted_at.as_str())];
    let seen = seen.into_iter().flatten().filter_map(instant).max();
    let ended = session.completed_at.as_deref().and_then(instant);
    let finished = matches!(status, CloudThreadStatus::Failed | CloudThreadStatus::Idle);
    let unread = finished
        && (marks.unread || matches!((ended, seen), (Some(ended), Some(seen)) if ended > seen));
    CloudThread {
        key: cloud_thread_key(node_id, &session.id),
        status,
        unread,
        rank: match status {
            CloudThreadStatus::NeedsYou => Some(0),
            CloudThreadStatus::Queued | CloudThreadStatus::Running => Some(1),
            CloudThreadStatus::Failed | CloudThreadStatus::Idle => unread.then_some(2),
        },
        prompted_at: prompted_at.clone(),
    }
}

/// The rows of a `sessions` or `session` answer, in its order. `marks_json` maps a row's key to what the person did with it, or is empty.
pub fn cloud_threads(
    result_json: &str,
    node_id: Option<&str>,
    marks_json: &str,
) -> Result<Vec<CloudThread>, CloudAgentsError> {
    let marks: HashMap<String, CloudThreadMarks> = if marks_json.trim().is_empty() {
        HashMap::new()
    } else {
        read("the marks", marks_json).map_err(CloudAgentsError::InvalidRequest)?
    };
    let sessions = match read_result("the answer", result_json)? {
        CloudAgentResult::Sessions { sessions, .. } => sessions,
        CloudAgentResult::Session { session, .. } => vec![*session],
        _ => return Err(wrong_kind("the answer")),
    };
    let none = CloudThreadMarks::default();
    let row = |session: &CloudAgentSessionState| {
        let key = cloud_thread_key(node_id, &session.id);
        cloud_thread(session, node_id, marks.get(&key).unwrap_or(&none))
    };
    Ok(sessions.iter().map(row).collect())
}
