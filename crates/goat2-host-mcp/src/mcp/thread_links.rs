//! #7315: a thread link stands for the thread it names wherever a tool takes a thread id, so a person can
//! paste one to an agent. `goat-thread://v1/<id>`, its machine form `goat-thread://v1/goat2-remote:<node>:<id>`,
//! and the Codex app's `codex://threads/<uuid>` (the thread an import made).
//!
//! Only the text is read. It runs before authorization and keyed replay, so a link gets the same checks,
//! answers and receipts as the id, and says nothing about whether the thread exists.

use crate::api::{ErrorCode, SurfaceResult};
use serde_json::Value;

const ID_FIELDS: [&str; 4] = [
    "threadId",
    "parentThreadId",
    "targetThreadId",
    "sourceThreadId",
];

struct Named {
    host: Option<String>,
    thread_id: String,
}

fn percent_decoded(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%' {
            let hex = text.get(at + 1..at + 3)?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The thread a link names. `None` when `text` is not a thread link, an error when it is a broken one.
fn named(text: &str) -> Option<Result<Named, &'static str>> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("codex://") {
        let thread = rest
            .strip_prefix("threads/")
            .and_then(goat2_contracts::codex_thread_id);
        return Some(
            thread
                .map(|id| Named {
                    host: None,
                    thread_id: id.to_string(),
                })
                .ok_or("a Codex link must name a conversation: codex://threads/<uuid>"),
        );
    }
    let id = ["goat-thread://", "t3-thread://"]
        .iter()
        .find_map(|scheme| text.strip_prefix(scheme))?;
    let broken = "a thread link must name a thread: goat-thread://v1/<threadId>";
    let plain = |id: &str| {
        !id.is_empty() && !id.contains(['/', '\\', '?', '#']) && !id.contains(char::is_whitespace)
    };
    let Some(id) = id.strip_prefix("v1/").filter(|id| plain(id)) else {
        return Some(Err(broken));
    };
    let Some(remote) = id.strip_prefix("goat2-remote:") else {
        return Some(Ok(Named {
            host: None,
            thread_id: id.to_owned(),
        }));
    };
    let parts = remote.split_once(':').and_then(|(node, id)| {
        let (node, id) = (percent_decoded(node)?, percent_decoded(id)?);
        (!node.trim().is_empty() && !id.trim().is_empty()).then_some(Named {
            host: Some(node),
            thread_id: id,
        })
    });
    Some(parts.ok_or(broken))
}

/// Replaces every thread link in `args` with the id it names, and its machine with `host`.
pub(super) fn resolve(path: &str, args: &mut Value) -> Result<(), Box<SurfaceResult>> {
    // A Discord thread is not a GOAT thread.
    if path.starts_with("discord.") {
        return Ok(());
    }
    let refused = |message: String| {
        Box::new(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            message,
            false,
        ))
    };
    let Some(fields) = args.as_object_mut() else {
        return Ok(());
    };
    let mut hosts: Vec<Option<String>> = Vec::new();
    let mut replace = |value: &mut Value| -> Result<(), Box<SurfaceResult>> {
        match value.as_str().and_then(named) {
            None => {}
            Some(Err(why)) => return Err(refused(why.to_owned())),
            Some(Ok(found)) => {
                hosts.push(found.host);
                *value = Value::String(found.thread_id);
            }
        }
        Ok(())
    };
    for field in ID_FIELDS {
        if let Some(value) = fields.get_mut(field) {
            replace(value)?;
        }
    }
    if let Some(list) = fields.get_mut("threadIds").and_then(Value::as_array_mut) {
        for value in list {
            replace(value)?;
        }
    }
    let Some(host) = hosts.iter().flatten().next().cloned() else {
        return Ok(());
    };
    if hosts.iter().flatten().any(|other| *other != host) {
        return Err(refused(
            "the links name threads on different machines; call once for each machine".to_owned(),
        ));
    }
    match fields.get("host").and_then(Value::as_str) {
        None => {
            fields.insert("host".to_owned(), Value::String(host));
        }
        Some(given) if given == host => {}
        Some(_) => {
            return Err(refused(
                "the link names its own machine; leave out host".to_owned(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SESSION: &str = "019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b";

    fn resolved(path: &str, mut args: Value) -> Result<Value, String> {
        match resolve(path, &mut args) {
            Ok(()) => Ok(args),
            Err(refusal) => match *refusal {
                SurfaceResult::Error { error } => {
                    assert_eq!(error.reason, "invalid_params");
                    Err(error.message)
                }
                _ => panic!("a refusal"),
            },
        }
    }

    #[test]
    fn a_link_becomes_the_id_it_names() {
        let codex = format!("codex://threads/{}", SESSION.to_ascii_uppercase());
        for (link, id) in [
            ("goat-thread://v1/thr_1".to_owned(), "thr_1".to_owned()),
            (codex, format!("codex-{SESSION}")),
            ("thr_1".to_owned(), "thr_1".to_owned()),
        ] {
            let args = json!({"threadId": link, "text": link});
            let expected = json!({"threadId": id, "text": link});
            assert_eq!(resolved("thread.send", args).unwrap(), expected, "{link}");
        }
        let args =
            json!({"action": "reparent", "threadId": "a", "parentThreadId": "goat-thread://v1/b"});
        assert_eq!(
            resolved("thread.organize", args).unwrap()["parentThreadId"],
            "b"
        );
        let many = json!({"threadIds": ["a", "goat-thread://v1/b"]});
        assert_eq!(
            resolved("thread.status", many).unwrap(),
            json!({"threadIds": ["a", "b"]})
        );
    }

    #[test]
    fn a_link_to_another_machine_names_its_host() {
        let link = "goat-thread://v1/goat2-remote:node%2D1:thr_1";
        let expected = json!({"threadId": "thr_1", "host": "node-1"});
        assert_eq!(
            resolved("thread.read", json!({"threadId": link})).unwrap(),
            expected
        );
        let same = json!({"threadId": link, "host": "node-1"});
        assert_eq!(resolved("thread.read", same).unwrap(), expected);
        assert!(resolved("thread.read", json!({"threadId": link, "host": "other"})).is_err());
        let two = json!({"threadIds": [link, "goat-thread://v1/goat2-remote:node-2:x"]});
        assert!(resolved("thread.status", two).is_err());
    }

    #[test]
    fn a_broken_link_is_refused_and_other_text_is_left_alone() {
        for link in [
            "codex://threads/new",
            "codex://settings",
            "goat-thread://v1/",
            "goat-thread://v2/thr_1",
            "goat-thread://v1/a/b",
            "goat-thread://v1/goat2-remote:node",
            "goat-thread://v1/goat2-remote:%zz:thr_1",
        ] {
            assert!(
                resolved("thread.read", json!({"threadId": link})).is_err(),
                "{link}"
            );
        }
        let discord = json!({"threadId": "goat-thread://v1/x"});
        assert_eq!(
            resolved("discord.thread_read", discord.clone()).unwrap(),
            discord
        );
        assert_eq!(resolved("thread.read", Value::Null).unwrap(), Value::Null);
    }
}
