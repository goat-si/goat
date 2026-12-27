// Parity-Pair: packages/goat2-client/src/inboxRequests.ts
//! The open requests of a thread, and the one a listed summary stands for.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::actions::InboxRequestFacts;
use super::fleet::InboxReadiness;
use super::{InboxRequestKind, is_codex_hooks, is_owner_only_request};
use crate::feed_projection::requests::parse_approval_options;
use crate::indexes::js_trim;

/// What a list says about a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxListedRequest {
    /// None for a summary that does not name its request.
    #[serde(default)]
    pub request_id: Option<String>,
    pub kind: InboxRequestKind,
    /// The words the list shows for it. A long text is cut and ends with `…`.
    #[serde(default)]
    pub words: Vec<String>,
}

/// An open request of a thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxOpenRequest {
    pub request_id: String,
    pub kind: InboxRequestKind,
    /// The texts a list can show for it, its summary first.
    #[serde(default)]
    pub texts: Vec<String>,
}

fn one_line(text: &str) -> String {
    text.split(crate::indexes::is_js_whitespace)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn says_same(listed: &str, text: &str) -> bool {
    if listed == text {
        return true;
    }
    listed
        .strip_suffix('…')
        .map(str::trim_end)
        .is_some_and(|start| !start.is_empty() && text.starts_with(start))
}

/// The request `listed` stands for among `open` (oldest first).
///
/// A list that names a request means that one: no other ever takes its place. Otherwise it is the request on screen
/// (`keeping`) while that is open, else the newest of the kind with the same words, else the newest of the kind, which is the
/// one a computer lists. A request this device already answered is never matched again.
pub fn match_open_request<'a>(
    listed: &InboxListedRequest,
    open: &'a [InboxOpenRequest],
    keeping: Option<&str>,
    answered: &[String],
) -> Option<&'a InboxOpenRequest> {
    let waiting = |request: &&InboxOpenRequest| !answered.contains(&request.request_id);
    if let Some(id) = listed.request_id.as_deref().filter(|id| !id.is_empty()) {
        return open
            .iter()
            .filter(waiting)
            .find(|request| request.request_id == id);
    }
    let same_kind = || {
        open.iter()
            .filter(waiting)
            .filter(|request| request.kind == listed.kind)
    };
    let words: Vec<String> = listed
        .words
        .iter()
        .map(|words| one_line(words))
        .filter(|words| !words.is_empty())
        .collect();
    same_kind()
        .find(|request| Some(request.request_id.as_str()) == keeping)
        .or_else(|| {
            same_kind().rfind(|request| {
                request
                    .texts
                    .iter()
                    .map(|text| one_line(text))
                    .any(|text| words.iter().any(|words| says_same(words, &text)))
            })
        })
        .or_else(|| same_kind().next_back())
}

/// An open request with all its thread's log says about it.
#[derive(Debug, Clone, PartialEq)]
pub struct InboxThreadRequest {
    pub open: InboxOpenRequest,
    pub facts: InboxRequestFacts,
    /// Ready when the log holds everything a person needs to answer. Otherwise older lines are missing.
    pub readiness: InboxReadiness,
    /// The `request.opened` line, or the same request as a checkpoint lists it.
    pub opened: Value,
    /// The approval or question item, when the lines hold it.
    pub item: Option<Value>,
}

/// An `item.completed` line. An engine that was started again can use an item id of an earlier run.
struct LoggedItem<'a> {
    run: &'a str,
    id: &'a str,
    item: &'a Value,
}

/// What the host takes for the approval of one script call.
const ONE_CALL: [&str; 3] = ["accept", "decline", "cancel"];

fn text(object: &Map<String, Value>, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(js_trim)
        .unwrap_or_default()
        .to_owned()
}

fn array<'a>(object: Option<&'a Map<String, Value>>, key: &str) -> &'a [Value] {
    object
        .and_then(|object| object.get(key))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn read(opened: &Value, items: &[LoggedItem<'_>]) -> Option<InboxThreadRequest> {
    let line = opened.as_object()?;
    let request_id = text(line, "requestId");
    let kind = InboxRequestKind::from_wire(&text(line, "kind"))?;
    let inline_item_value = line.get("item").filter(|item| item.is_object());
    let logged_item_value = {
        let (run, id) = (text(line, "runId"), text(line, "itemId"));
        if id.is_empty() {
            None
        } else {
            items
                .iter()
                .rfind(|item| item.id == id && (run.is_empty() || item.run == run))
                .map(|item| item.item)
        }
    };
    let item_value = inline_item_value.or(logged_item_value);
    let item = item_value.and_then(Value::as_object);
    let object = |key: &str| {
        line.get(key).and_then(Value::as_object).or_else(|| {
            item.and_then(|item| item.get(key))
                .and_then(Value::as_object)
        })
    };
    let secret = object("secret");
    let handoff = object("handoff");
    let mut questions = array(item, "questions");
    if questions.is_empty() {
        questions = array(Some(line), "restartQuestions");
    }
    let options = array(Some(line), "options");

    let asked: Vec<String> = questions
        .iter()
        .filter_map(Value::as_object)
        .map(|question| {
            let words = text(question, "question");
            if words.is_empty() {
                text(question, "header")
            } else {
                words
            }
        })
        .collect();
    let mut texts: Vec<String> = Vec::new();
    let prompt = item.map(|item| text(item, "prompt")).unwrap_or_default();
    let label = secret
        .map(|secret| text(secret, "label"))
        .unwrap_or_default();
    let title = handoff
        .map(|handoff| text(handoff, "title"))
        .unwrap_or_default();
    for candidate in [
        text(line, "summary"),
        text(line, "context"),
        prompt,
        asked.join("\n"),
    ]
    .into_iter()
    .chain(asked)
    .chain([label, title])
    {
        if !candidate.is_empty() && !texts.contains(&candidate) {
            texts.push(candidate);
        }
    }

    // A request outside a run, and an agent's own, has no item. Its line is all there is.
    let line_is_all = text(line, "runId").is_empty() || text(line, "origin") == "agent";
    let is_whole = match kind {
        InboxRequestKind::Resend | InboxRequestKind::Signin => true,
        InboxRequestKind::Question => {
            !questions.is_empty() || ((line_is_all || !options.is_empty()) && !texts.is_empty())
        }
        InboxRequestKind::Decision => !options.is_empty() || (line_is_all && !texts.is_empty()),
        InboxRequestKind::Approval => {
            !texts.is_empty()
                && (item.is_some() || line_is_all || !text(line, "context").is_empty())
        }
        InboxRequestKind::Secret => secret.is_some_and(|secret| !text(secret, "kind").is_empty()),
        InboxRequestKind::Handoff => handoff.is_some(),
        InboxRequestKind::Unsupported => false,
    };
    let is_live = [Some(line), item]
        .into_iter()
        .flatten()
        .all(|object| matches!(text(object, "responseCapability").as_str(), "" | "live"));
    let hooks = item.is_some_and(|item| is_codex_hooks(&text(item, "requestKind")));
    let readiness = if hooks || is_owner_only_request(&request_id) {
        InboxReadiness::OwnerOnly
    } else if kind == InboxRequestKind::Unsupported || !is_live {
        InboxReadiness::Unsupported
    } else if is_whole {
        InboxReadiness::Ready
    } else {
        InboxReadiness::NeedsLoading
    };
    let mut approval_decisions: Vec<String> =
        parse_approval_options(item.and_then(|item| item.get("options")))
            .into_iter()
            .map(|option| option.decision)
            .collect();
    if line.get("codeCellApproval").is_some_and(Value::is_object) {
        // One call of a script is approved, never the session.
        approval_decisions.retain(|decision| ONE_CALL.contains(&decision.as_str()));
        if approval_decisions.is_empty() {
            approval_decisions = ONE_CALL.map(str::to_owned).to_vec();
        }
    }
    let exact = if kind == InboxRequestKind::Approval {
        let item_exact = |value: &Value| {
            value
                .as_object()
                .and_then(|obj| obj.get("exact"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        match (inline_item_value, logged_item_value) {
            (Some(a), Some(b)) => item_exact(a) && item_exact(b),
            (Some(only), None) | (None, Some(only)) => item_exact(only),
            (None, None) => false,
        }
    } else {
        false
    };
    Some(InboxThreadRequest {
        facts: InboxRequestFacts {
            kind,
            approval_decisions,
            has_options: !options.is_empty(),
            secret_kind: secret
                .map(|secret| text(secret, "kind"))
                .filter(|kind| !kind.is_empty()),
            exact,
        },
        open: InboxOpenRequest {
            request_id,
            kind,
            texts,
        },
        readiness,
        opened: opened.clone(),
        item: item_value.cloned(),
    })
}

/// The open requests that a stretch of a thread's log leaves, oldest first. A checkpoint lists what was open, an opened
/// request joins, a resolved one leaves. Lines are taken by `seq`, whatever their order here.
pub fn open_requests(lines: &[Value]) -> Vec<InboxThreadRequest> {
    let mut ordered: Vec<&Value> = lines.iter().collect();
    ordered.sort_by_key(|line| line.get("seq").and_then(Value::as_u64).unwrap_or(u64::MAX));
    let mut open: Vec<(String, &Value)> = Vec::new();
    let mut items: Vec<LoggedItem<'_>> = Vec::new();
    let id_of = |value: &Value| value.as_object().map(|object| text(object, "requestId"));
    for line in ordered {
        match line.get("type").and_then(Value::as_str).unwrap_or_default() {
            "checkpoint" => {
                let fold = line.get("fold").and_then(Value::as_object);
                if !fold.is_some_and(|fold| fold.contains_key("openRequests")) {
                    continue;
                }
                open.clear();
                for request in array(fold, "openRequests") {
                    if let Some(id) = id_of(request).filter(|id| !id.is_empty()) {
                        open.push((id, request));
                    }
                }
            }
            "request.opened" | "request_opened" => {
                if let Some(id) = id_of(line).filter(|id| !id.is_empty())
                    && !open.iter().any(|(known, _)| *known == id)
                {
                    open.push((id, line));
                }
            }
            "request.resolved" | "request_resolved" => {
                let id = id_of(line).unwrap_or_default();
                open.retain(|(known, _)| *known != id);
            }
            "item.completed" | "item_completed" => {
                if let Some(item) = line.get("item")
                    && let Some(id) = item.get("id").and_then(Value::as_str)
                {
                    let run = line
                        .get("runId")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    items.push(LoggedItem { run, id, item });
                }
            }
            _ => {}
        }
    }
    open.iter()
        .filter_map(|(_, opened)| read(opened, &items))
        .collect()
}
