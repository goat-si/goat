//! Keeps an answer that is over the caller's byte cap in a file of its thread, so the agent can read
//! what the cut envelope leaves out ([super::outbound::tool_result_with_saved]).
//!
//! Only an agent of a thread on this machine gets a file: an outside client or a remote caller could
//! not open it and learns no path. Private answers get none ([is_private_path]), and neither does a
//! code cell that may hold one.

use std::collections::HashSet;

use goat2_contracts::ThreadId;
use goat2_host_kit::output_spill::SavedOutput;
use goat2_host_ports::untrusted::{ModelTrustTier, UntrustedPart, frame_untrusted_tool_output};

use crate::screen::journal::CellJournalStore;
use crate::screen::supervisor::CellActions;

use super::*;

/// The threads whose code cells may hold a private answer. Screen and code cells of a thread run in one
/// process and its globals stay for later cells, so a thread stays in here until the host stops, which
/// ends that process too.
#[derive(Clone, Default)]
pub(super) struct PrivateThreads(Arc<std::sync::Mutex<HashSet<ThreadId>>>);

impl PrivateThreads {
    pub(super) fn add(&self, thread: &ThreadId) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(thread.clone());
    }

    fn contains(&self, thread: &ThreadId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(thread)
    }
}

/// Answers GOAT keeps out of its files on purpose: memory text (forgetting a memory does not look here),
/// what is on the person's screen (a `screen.run` answer goes to files the host removes after a day,
/// [McpHost::save_long_output]) and the reply to a request sent with a secret
/// ([goat2_host_ports::mcp::secret_fetch]).
pub(super) fn is_private_path(path: &str) -> bool {
    path.starts_with("memory.") || matches!(path, "screen.run" | "secret.fetch")
}

/// A journal step that may have put a private answer into a cell. A stored value can come from any
/// earlier cell of the thread, one before a host restart included.
pub(super) fn step_may_hold_private(path: &str) -> bool {
    is_private_path(path) || path == "goat.load"
}

/// Whether a cell's code names the `screen` global, its only way to a tab, an app or a phone. A mention
/// in a text or comment counts too: it costs a file, never the other way round.
fn names_screen(code: &str) -> bool {
    code.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$')))
        .any(|word| word == "screen")
}

/// Marks a code cell's thread for the private answers that reach the cell without a call through the
/// port: replayed steps, stored values and the `screen` global. Looks before the cell runs and again
/// when dropped, so a cell whose caller went away counts too.
pub(super) struct PrivateReads {
    threads: PrivateThreads,
    thread: ThreadId,
    journal: Arc<CellJournalStore>,
    lineage_id: String,
    actions: Arc<std::sync::Mutex<CellActions>>,
}

impl PrivateReads {
    pub(super) fn watch(
        threads: &PrivateThreads,
        thread: &ThreadId,
        code: &str,
        journal: Arc<CellJournalStore>,
        lineage_id: &str,
        actions: Arc<std::sync::Mutex<CellActions>>,
    ) -> Self {
        let reads = Self {
            threads: threads.clone(),
            thread: thread.clone(),
            journal,
            lineage_id: lineage_id.to_owned(),
            actions,
        };
        if names_screen(code) {
            threads.add(thread);
        }
        reads.look();
        reads
    }

    fn look(&self) {
        // The count has every tab, app and phone call that went out, the calls only those with a label.
        let called_screen = {
            let actions = self
                .actions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            actions.action_count > 0 || !actions.calls.is_empty()
        };
        if called_screen
            || self
                .journal
                .completed_steps_meta(self.thread.as_str(), &self.lineage_id)
                .iter()
                .any(|step| step_may_hold_private(&step.path))
        {
            self.threads.add(&self.thread);
        }
    }
}

impl Drop for PrivateReads {
    fn drop(&mut self) {
        self.look();
    }
}

/// Texts of at least this many bytes with line breaks are written as lines of their own.
const LINES_FROM_BYTES: usize = 1024;

/// The answer as a file an agent searches and slices by line: indented JSON, then each long text of it
/// verbatim under its JSON pointer. The flag says whether the file is JSON alone.
fn readable(mut value: Value) -> Option<(String, bool)> {
    let mut texts = Vec::new();
    lift_long_texts(&mut value, String::new(), &mut texts);
    let mut out = serde_json::to_string_pretty(&value).ok()?;
    for (pointer, text) in &texts {
        out.push_str(&format!(
            "\n\n--- {pointer} ({} bytes) ---\n{text}",
            text.len()
        ));
    }
    Some((out, texts.is_empty()))
}

fn lift_long_texts(value: &mut Value, pointer: String, texts: &mut Vec<(String, String)>) {
    match value {
        Value::String(text) if text.len() >= LINES_FROM_BYTES && text.contains('\n') => {
            let note = format!("[below: {pointer}]");
            texts.push((pointer, std::mem::replace(text, note)));
        }
        Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                lift_long_texts(item, format!("{pointer}/{index}"), texts);
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                let key = key.replace('~', "~0").replace('/', "~1");
                lift_long_texts(item, format!("{pointer}/{key}"), texts);
            }
        }
        _ => {}
    }
}

/// How an untrusted answer is framed, for its file to carry the same frame.
pub(super) struct Frame {
    pub(super) call_id: String,
    pub(super) tier: ModelTrustTier,
}

impl Service {
    /// The thread that gets a file for an over-cap answer of `path`, if one may be written.
    pub(super) fn saving_thread(&self, grant: &McpGrant, path: &str) -> Option<ThreadId> {
        let outside = grant.client.is_some();
        let private = is_private_path(path)
            || (path == "code.run" && self.private_threads.contains(&grant.thread_id));
        (!outside && !private).then(|| grant.thread_id.clone())
    }

    /// Writes the whole answer ([readable], or a plain text as it is) without secrets, unless it fits
    /// `cap` once they are gone: then it is shown whole.
    pub(super) async fn save_output(
        &self,
        thread: ThreadId,
        path: &str,
        value: Value,
        cap: usize,
        frame: Option<Frame>,
    ) -> Option<SavedOutput> {
        let host = Arc::clone(&self.host);
        let path = path.to_owned();
        let untrusted = frame.is_some();
        // Redaction and the write take a while for megabytes of output.
        let written = tokio::task::spawn_blocking(move || {
            let mut value = value;
            host.redact_untrusted_value(&mut value);
            if value.to_string().len() <= cap {
                return None;
            }
            goat2_secret_redaction::redact_json_credentials(&mut value);
            let (mut text, json_alone) = match value {
                Value::String(text) => (text, false),
                other => readable(other)?,
            };
            if let Some(Frame { call_id, tier }) = frame {
                let part = [UntrustedPart::Json(&text)];
                text = frame_untrusted_tool_output(&call_id, &path, &part, tier);
            }
            let extension = if json_alone && !untrusted {
                "json"
            } else {
                "txt"
            };
            let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
            let name = format!("{}-{}.{extension}", path.replace('.', "-"), &digest[..16]);
            Some(SavedOutput {
                path: host.write_tool_output(&thread, &name, &text)?,
                bytes: text.len(),
                lines: text.lines().count(),
            })
        })
        .await;
        written.ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_become_lines_and_everything_else_stays_json() {
        let log = "줄 \"하나\"\n🚀 두울\n".repeat(100);
        let one_line = "x".repeat(5_000);
        let value = json!({"a/b": [{"log": log}], "short": "a\nb", "wide": one_line, "n": 7});
        let (text, json_alone) = readable(value).unwrap();
        assert!(!json_alone);
        let (head, body) = text.split_once("\n\n--- /a~1b/0/log ").unwrap();
        let head: Value = serde_json::from_str(head).unwrap();
        assert_eq!(head["a/b"][0]["log"], "[below: /a~1b/0/log]");
        assert_eq!((&head["short"], &head["n"]), (&json!("a\nb"), &json!(7)));
        assert_eq!(head["wide"], one_line);
        assert_eq!(body, format!("({} bytes) ---\n{log}", log.len()));

        let small = json!({"status": "ok"});
        let (text, json_alone) = readable(small.clone()).unwrap();
        assert!(json_alone);
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), small);
    }

    #[test]
    fn a_screen_call_without_a_label_marks_the_thread() {
        let (threads, thread) = (PrivateThreads::default(), ThreadId::from("thr_1"));
        let actions = Arc::new(std::sync::Mutex::new(CellActions::default()));
        let journal = Arc::new(CellJournalStore::new());
        let watch = || {
            PrivateReads::watch(
                &threads,
                &thread,
                "1",
                journal.clone(),
                "lin_1",
                actions.clone(),
            )
        };
        drop(watch());
        assert!(!threads.contains(&thread));
        let reads = watch();
        actions.lock().unwrap().action_count = 1;
        drop(reads);
        assert!(threads.contains(&thread));
    }

    #[test]
    fn a_cell_that_names_the_screen_global_is_known() {
        for code in [
            "await screen.tab().batch([])",
            "const {listTabs} = screen;",
            "globalThis.screen",
            "globalThis['screen']",
            "x=[...screen.a]",
        ] {
            assert!(names_screen(code), "{code}");
        }
        for code in [
            "goat.call('screenshot.list')",
            "$screen",
            "onscreen",
            "screen_x",
        ] {
            assert!(!names_screen(code), "{code}");
        }
    }

    #[test]
    fn private_answers_are_known_in_calls_and_in_the_journal() {
        for path in ["memory.read", "memory.search", "screen.run", "secret.fetch"] {
            assert!(
                is_private_path(path) && step_may_hold_private(path),
                "{path}"
            );
        }
        assert!(step_may_hold_private("goat.load") && !is_private_path("goat.load"));
        assert!(!step_may_hold_private("thread.read") && !step_may_hold_private("goat.store"));
    }
}
