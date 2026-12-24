//! Which prompt is on the screen, and the permission to answer it once.
//!
//! A person sees a prompt on another device, some time after it was drawn. An [ActionTicket] ties their tap to what they
//! saw: this process, this screen, this occurrence of the prompt and this exact option. [TicketBook::redeem] compares all of
//! it with the terminal as it is now and gives out each ticket once. What it returns is typed with the terminal service's
//! revision check, which covers the time between the comparison and the write.

use std::collections::VecDeque;
use std::sync::Arc;

use uuid::Uuid;

use super::redact::{MirrorRedactor, PromptView};
pub use super::reducer::PromptKind;

pub const MAX_TICKET_TTL_MS: u64 = 120_000;
/// Tickets that can be open at once; the oldest goes first.
pub const MAX_OPEN_TICKETS: usize = 64;
/// Redeemed requests remembered to recognise a repeat. An older one finds no ticket and is refused as well.
const MAX_SPENT: usize = 256;
const MAX_REQUEST_ID_BYTES: usize = 128;

/// The longest text one paste may carry, in characters after line ends were unified.
pub const MAX_PASTE_CHARS: usize = 20_000;
const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

/// The screen something was read from (the terminal service's screen revision).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScreenStamp {
    pub attach_id: u64,
    pub grid_seq: u64,
    pub output_seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OptionRole {
    /// Lets the program go on: once, always, or with changes.
    Approve,
    Deny,
    /// An answer to a question.
    Answer,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PromptOption {
    /// As the program shows it, unredacted.
    pub label: String,
    pub role: OptionRole,
}

/// What an answer to a prompt decides about.
#[derive(Clone, PartialEq, Eq)]
pub enum PromptSubject {
    Command {
        text: String,
        /// False when the program cut the command short on its screen.
        complete: bool,
    },
    /// The question itself says all of it ("Edit src/main.rs?").
    Question,
    /// The program shows something apart from the question that could not be read.
    Unknown,
}

/// A prompt as read from the screen, unredacted. Its `Debug` shows no text.
#[derive(Clone, PartialEq, Eq)]
pub struct PromptContent {
    pub kind: PromptKind,
    pub question: String,
    pub subject: PromptSubject,
    pub options: Vec<PromptOption>,
}

impl std::fmt::Debug for PromptContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PromptContent")
            .field("kind", &self.kind)
            .field("options", &self.options.len())
            .finish_non_exhaustive()
    }
}

/// One appearance of a prompt. The same question asked twice has two of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PromptOccurrenceId {
    epoch: u64,
    number: u64,
}

/// Numbers the prompts of one terminal.
#[derive(Debug, Default)]
pub struct PromptTracker {
    epoch: u64,
    last_number: u64,
    current: Option<Sighting>,
    /// The prompt that was answered, and the screen it was last seen on.
    answered: Option<Sighting>,
}

#[derive(Debug, Clone)]
struct Sighting {
    id: PromptOccurrenceId,
    content: PromptContent,
    screen: ScreenStamp,
}

impl PromptTracker {
    /// The occurrence of the prompt on a stable screen. A prompt is a new occurrence after a screen without it, after
    /// other content, in another epoch, and after [Self::input_sent] once the screen moved.
    pub fn observe(
        &mut self,
        epoch: u64,
        content: Option<&PromptContent>,
        screen: ScreenStamp,
    ) -> Option<PromptOccurrenceId> {
        if epoch != self.epoch {
            self.epoch = epoch;
            self.current = None;
            self.answered = None;
        }
        let Some(content) = content else {
            self.current = None;
            self.answered = None;
            return None;
        };
        if let Some(current) = self.current.as_mut()
            && current.content == *content
        {
            current.screen = screen;
            return Some(current.id);
        }
        // The screen from before the answer still shows the answered prompt.
        if self
            .answered
            .as_ref()
            .is_some_and(|answered| answered.screen == screen)
        {
            return None;
        }
        self.last_number += 1;
        let id = PromptOccurrenceId {
            epoch,
            number: self.last_number,
        };
        self.answered = None;
        self.current = Some(Sighting {
            id,
            content: content.clone(),
            screen,
        });
        Some(id)
    }

    /// Something was typed into the terminal, by an answer or by a person at it. The prompt on screen counts as answered:
    /// if the same question shows on a later screen, it was asked again.
    pub fn input_sent(&mut self) {
        if let Some(current) = self.current.take() {
            self.answered = Some(current);
        }
    }
}

/// The terminal as it is now, all of it from one stable screen read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTerminal {
    pub epoch: u64,
    pub child_pid: u32,
    /// The start time of that process: a pid alone can come back.
    pub child_start_time: u64,
    pub screen: ScreenStamp,
    pub cols: u16,
    pub rows: u16,
    pub prompt: Option<(PromptOccurrenceId, PromptContent)>,
}

/// Permission for one actor to choose one option of one prompt occurrence, once. Its `Debug` leaves the option out,
/// because a label can hold a command.
#[derive(Clone, PartialEq, Eq)]
pub struct ActionTicket {
    id: Uuid,
    epoch: u64,
    child_pid: u32,
    child_start_time: u64,
    screen_revision: ScreenStamp,
    cols: u16,
    rows: u16,
    prompt_occurrence_id: PromptOccurrenceId,
    exact_option_label: String,
    actor: String,
    expires_at_ms: u64,
}

impl std::fmt::Debug for ActionTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionTicket")
            .field("id", &self.id)
            .field("prompt_occurrence_id", &self.prompt_occurrence_id)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish_non_exhaustive()
    }
}

impl ActionTicket {
    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }
}

/// What a redeemed ticket allows: choose this option while the terminal still shows this screen.
#[derive(Clone, PartialEq, Eq)]
pub struct Answer {
    prompt: PromptOccurrenceId,
    pub option_label: String,
    pub screen: ScreenStamp,
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Answer")
            .field("screen", &self.screen)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketRefusal {
    /// No such ticket: never issued, voided, refused before, or pushed out by newer ones.
    NotFound,
    /// Used by another request.
    Spent,
    /// This same request was already accepted. Nothing is typed again.
    AlreadyAccepted,
    /// The request id belongs to a request for another ticket.
    RequestIdReused,
    InvalidRequestId,
    WrongActor,
    Expired,
    OtherEpoch,
    OtherProcess,
    /// No prompt on the screen now.
    NoPrompt,
    OtherPrompt,
    AlreadyAnswered,
    ScreenMoved,
    Resized,
    /// The prompt does not show exactly this option, or shows it more than once.
    NoSuchOption,
    /// The person was not shown all of what this option allows.
    NotFullyShown,
}

/// The open tickets of one terminal. Times are on the host's monotonic clock.
#[derive(Debug)]
pub struct TicketBook {
    /// The terminal's own redactor: what it hides decides what may be approved.
    redactor: Arc<MirrorRedactor>,
    open: VecDeque<ActionTicket>,
    /// `client_request_id` and ticket of each accepted request, oldest first.
    spent: VecDeque<(String, Uuid)>,
    answered: Option<PromptOccurrenceId>,
}

impl TicketBook {
    pub fn new(redactor: Arc<MirrorRedactor>) -> Self {
        Self {
            redactor,
            open: VecDeque::new(),
            spent: VecDeque::new(),
            answered: None,
        }
    }

    /// A ticket for `option_label` of the prompt on screen. An option that would approve something the person cannot see in
    /// full gets none ([PromptView]).
    pub fn issue(
        &mut self,
        live: &LiveTerminal,
        option_label: &str,
        actor: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<ActionTicket, TicketRefusal> {
        let (prompt, content) = live.prompt.as_ref().ok_or(TicketRefusal::NoPrompt)?;
        if self.answered == Some(*prompt) {
            return Err(TicketRefusal::AlreadyAnswered);
        }
        self.check_option(content, option_label)?;
        let ticket = ActionTicket {
            id: Uuid::new_v4(),
            epoch: live.epoch,
            child_pid: live.child_pid,
            child_start_time: live.child_start_time,
            screen_revision: live.screen,
            cols: live.cols,
            rows: live.rows,
            prompt_occurrence_id: *prompt,
            exact_option_label: option_label.to_owned(),
            actor: actor.to_owned(),
            expires_at_ms: now_ms.saturating_add(ttl_ms.min(MAX_TICKET_TTL_MS)),
        };
        if self.open.len() >= MAX_OPEN_TICKETS {
            self.open.pop_front();
        }
        self.open.push_back(ticket.clone());
        Ok(ticket)
    }

    /// Uses a ticket up. A ticket that no longer fits the terminal is gone too, since its screen never comes back. Only a
    /// request that is not its actor's leaves it in place.
    pub fn redeem(
        &mut self,
        ticket: Uuid,
        client_request_id: &str,
        actor: &str,
        live: &LiveTerminal,
        now_ms: u64,
    ) -> Result<Answer, TicketRefusal> {
        if client_request_id.is_empty() || client_request_id.len() > MAX_REQUEST_ID_BYTES {
            return Err(TicketRefusal::InvalidRequestId);
        }
        if let Some((_, used)) = self.spent.iter().find(|(id, _)| id == client_request_id) {
            return Err(if *used == ticket {
                TicketRefusal::AlreadyAccepted
            } else {
                TicketRefusal::RequestIdReused
            });
        }
        if self.spent.iter().any(|(_, used)| *used == ticket) {
            return Err(TicketRefusal::Spent);
        }
        let at = self
            .open
            .iter()
            .position(|open| open.id == ticket)
            .ok_or(TicketRefusal::NotFound)?;
        if self.open[at].actor != actor {
            return Err(TicketRefusal::WrongActor);
        }
        let ticket = self.open.remove(at).ok_or(TicketRefusal::NotFound)?;
        let content = ticket.fits(live, now_ms)?;
        self.check_option(content, &ticket.exact_option_label)?;

        if self.spent.len() >= MAX_SPENT {
            self.spent.pop_front();
        }
        self.spent
            .push_back((client_request_id.to_owned(), ticket.id));
        self.answered = Some(ticket.prompt_occurrence_id);
        // The other options of this prompt, on every device.
        self.open
            .retain(|open| open.prompt_occurrence_id != ticket.prompt_occurrence_id);
        Ok(Answer {
            prompt: ticket.prompt_occurrence_id,
            option_label: ticket.exact_option_label,
            screen: ticket.screen_revision,
        })
    }

    /// The terminal refused this answer and nothing was typed: its prompt can be answered again, with a new ticket. Never
    /// call it when it is not known whether the answer was typed.
    pub fn not_typed(&mut self, answer: &Answer) {
        if self.answered == Some(answer.prompt) {
            self.answered = None;
        }
    }

    /// After the machine slept, events were lost, the program ended or the terminal was attached again.
    pub fn void_all(&mut self) {
        self.open.clear();
    }

    fn check_option(&self, content: &PromptContent, label: &str) -> Result<(), TicketRefusal> {
        let mut matching = content
            .options
            .iter()
            .enumerate()
            .filter(|(_, option)| option.label == label);
        let (Some((index, _)), None) = (matching.next(), matching.next()) else {
            return Err(TicketRefusal::NoSuchOption);
        };
        let view = PromptView::of(content, &self.redactor);
        if view.options.get(index).is_some_and(|option| option.offered) {
            Ok(())
        } else {
            Err(TicketRefusal::NotFullyShown)
        }
    }
}

impl ActionTicket {
    /// The prompt on screen, when everything but the option is as the ticket knows it.
    fn fits<'a>(
        &self,
        live: &'a LiveTerminal,
        now_ms: u64,
    ) -> Result<&'a PromptContent, TicketRefusal> {
        if now_ms >= self.expires_at_ms {
            return Err(TicketRefusal::Expired);
        }
        if live.epoch != self.epoch {
            return Err(TicketRefusal::OtherEpoch);
        }
        if (live.child_pid, live.child_start_time) != (self.child_pid, self.child_start_time) {
            return Err(TicketRefusal::OtherProcess);
        }
        let (prompt, content) = live.prompt.as_ref().ok_or(TicketRefusal::NoPrompt)?;
        if *prompt != self.prompt_occurrence_id {
            return Err(TicketRefusal::OtherPrompt);
        }
        if (live.cols, live.rows) != (self.cols, self.rows) {
            return Err(TicketRefusal::Resized);
        }
        if live.screen != self.screen_revision {
            return Err(TicketRefusal::ScreenMoved);
        }
        Ok(content)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteRefusal {
    Empty,
    TooLong,
    /// A bracketed-paste marker, with or without its escape character.
    PasteMarker,
    /// Any other control character. A tab counts: a program that does not take bracketed paste would complete on it.
    ControlCharacter,
}

/// `text` as one bracketed paste, without an Enter. Nothing is dropped from the text: it is refused instead, so a person
/// never sends something other than what they see.
pub fn frame_paste(text: &str) -> Result<Vec<u8>, PasteRefusal> {
    let text = text.replace("\r\n", "\n");
    if text.is_empty() {
        return Err(PasteRefusal::Empty);
    }
    if text.chars().count() > MAX_PASTE_CHARS {
        return Err(PasteRefusal::TooLong);
    }
    if text.contains("[200~") || text.contains("[201~") {
        return Err(PasteRefusal::PasteMarker);
    }
    if text.chars().any(|c| c.is_control() && c != '\n') {
        return Err(PasteRefusal::ControlCharacter);
    }
    Ok([PASTE_START, &text, PASTE_END].concat().into_bytes())
}
