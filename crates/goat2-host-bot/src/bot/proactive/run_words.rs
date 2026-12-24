//! Who wrote the messages of a run, read from the log. [super::chat_tool] changes settings only on the
//! person's own words.

use std::collections::BTreeSet;

use goat2_contracts::{InputId, LogEvent, NotificationSource, RunId};
use goat2_host_core::core::Host;
use goat2_host_ports::connectors::provenance::is_person_composed_input;

use super::channels::names_channel;
use crate::api::Caller;

const INPUT_PAGES: usize = 20;
const PAGE: usize = 500;

/// What was said around a run that only the person started.
#[derive(Debug, Default)]
pub(super) struct Words {
    /// The person's messages in the run.
    person: Vec<String>,
    /// The bot's reply right before them, so "yes, that one" and "put it back" have something to
    /// point at. Only a reply to the person's own messages: a proactive message, or a reply to a
    /// report, can repeat what others wrote.
    bot_before: Option<String>,
}

impl Words {
    /// The person's own messages in the run.
    pub(super) fn person(&self) -> &[String] {
        &self.person
    }

    /// Those, and the bot's reply right before them.
    pub(super) fn said(&self) -> impl Iterator<Item = &String> {
        self.person.iter().chain(&self.bot_before)
    }

    pub(super) fn name(&self, name: &str, id: &str) -> bool {
        self.person
            .iter()
            .chain(&self.bot_before)
            .any(|text| names_channel(text, name, id))
    }
}

/// The messages of one run, collected from the log newest line first.
struct RunInputs {
    run: RunId,
    wanted: BTreeSet<InputId>,
    started: bool,
    texts: Vec<String>,
}

impl RunInputs {
    fn new(run: RunId, wanted: BTreeSet<InputId>) -> Self {
        Self {
            run,
            wanted,
            started: false,
            texts: Vec::new(),
        }
    }

    fn complete(&self) -> bool {
        self.started && self.wanted.is_empty() && !self.texts.is_empty()
    }

    /// Reads the next older line. False once a message is not the person's own, unchanged words. An
    /// agent can change the text of a message that waits, so a changed one does not count.
    fn take(&mut self, event: &LogEvent) -> bool {
        match event {
            LogEvent::InputSteering(e) if e.run_id == self.run => {
                self.wanted.insert(e.input_id.clone());
            }
            LogEvent::InputDelivered(e) if e.run_id == self.run => {
                self.wanted.insert(e.input_id.clone());
            }
            LogEvent::RunStarted(e) if e.run_id == self.run => {
                self.started = true;
                self.wanted.extend(e.input_ids.iter().cloned());
            }
            LogEvent::InputChanged(e) if e.text.is_some() && self.wanted.contains(&e.input_id) => {
                return false;
            }
            LogEvent::InputAccepted(input) if self.wanted.remove(&input.input_id) => {
                if !is_person_composed_input(
                    &input.from,
                    input.created_by.as_ref(),
                    input.sender_thread_id.as_ref(),
                    input.creation_source.as_ref(),
                ) {
                    return false;
                }
                self.texts.push(input.text.clone());
            }
            _ => {}
        }
        true
    }
}

/// The words of a run whose every message was written by the person: those it started with, and
/// those that joined it since, whether the engine has read them yet or not. None for any other run.
/// Read from the log, because the thread's state forgets a joined message once it is read.
pub(super) fn persons_words(host: &Host, caller: &Caller) -> Option<Words> {
    let fold = host.store().fold(&caller.thread_id)?;
    if fold.active_run_id.as_ref() != Some(&caller.run_id) || fold.active_run_input_ids.is_empty() {
        return None;
    }
    let mut wanted: BTreeSet<InputId> = fold.active_run_input_ids.iter().cloned().collect();
    let joined = fold.steered_inputs.iter().chain(&fold.pending_steers);
    wanted.extend(joined.map(|q| q.input_id.clone()));
    let mut run = RunInputs::new(caller.run_id.clone(), wanted);
    // The bot's last reply before the run, and the run that wrote it.
    let mut reply: Option<(String, RunInputs)> = None;
    let mut before = host.store().last_seq(&caller.thread_id)? + 1;
    'pages: for _ in 0..INPUT_PAGES {
        let page = host.store().read_page(&caller.thread_id, before, PAGE);
        let Some((lines, first)) = page
            .ok()
            .and_then(|(lines, _)| lines.first().map(|l| l.seq).map(|first| (lines, first)))
        else {
            break;
        };
        // Newest first, so a message is known to belong to a run before its own line is read.
        for line in lines.iter().rev() {
            if !run.complete() {
                if !run.take(&line.event) {
                    return None;
                }
                continue;
            }
            if let Some((_, by)) = &mut reply {
                let own = by.take(&line.event);
                if own && !by.complete() {
                    continue;
                }
                if !own {
                    // A reply to a report or a channel message can repeat what others wrote there,
                    // also when the person's message joined that run.
                    reply = None;
                }
                break 'pages;
            }
            match &line.event {
                LogEvent::UserNotified(n) if n.source == Some(NotificationSource::Watchdog) => {}
                LogEvent::UserNotified(n) => match (&n.source, &n.run_id) {
                    (None | Some(NotificationSource::Session), Some(by)) => {
                        reply = Some((n.text.clone(), RunInputs::new(by.clone(), BTreeSet::new())));
                    }
                    _ => break 'pages,
                },
                LogEvent::InputAccepted(_) | LogEvent::SessionCleared(_) => break 'pages,
                _ => {}
            }
        }
        before = first;
    }
    run.complete().then(|| Words {
        person: run.texts,
        bot_before: reply.filter(|(_, by)| by.complete()).map(|(text, _)| text),
    })
}
