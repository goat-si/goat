//! Parser of the text the Aside CLI writes to stderr during a turn (NO_COLOR, without --json).
//!
//! A call is an empty line and "name(key: value) [id]". Only the first call of a turn has no id. A result is an
//! empty line and " > text". It names no call, and its further lines carry no mark. All calls of a step come
//! before its results. The results come in the order of their calls, and a call that printed nothing has none.
//! A thought starts with "Thinking: " on the next line, may hold empty lines, and arrives in pieces.
//!
//! The CLI writes a result at once, and what the model does next follows a second or more later. So only a
//! line that comes after a pause can end a result. A line that looks like the next result may be text of this
//! one, unless a write starts there. A pipe can hide where a write starts, and then the owner stays unknown.

use std::fs::File;
use std::io::{ErrorKind, PipeWriter, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_engine_api::spawn_guard::create_locked;
use serde_json::{Map, Value};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::cli::CliStreamEvent;
use crate::cli_args;
use crate::cli_batch::{Batch, BoundedText, Start};
use crate::steer::TurnPrompts;

/// Longest stderr line read; the rest of a longer one is dropped.
const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Results are printed at once, the next step a second or more later.
const PAUSE: Duration = Duration::from_millis(100);

/// The pause where a shorter one can also come from a busy machine: between two calls, or inside a write that
/// did not fit into the pipe.
const LONG_PAUSE: Duration = Duration::from_secs(1);

/// Longest call without an id whose end is looked for, and how often: each time reads all of it again.
const MAX_PARSED_CALL_BYTES: usize = 64 * 1024;
const MAX_CALL_ENDS: usize = 64;

/// Room for all a pipe holds, so that a read takes everything there is.
const READ_BYTES: usize = 128 * 1024;

/// Reads that may wait for the parser.
const QUEUED_READS: usize = 64;

/// Whether the pipe may have been full, so that the next read goes on with the same write. macOS tells the size of a
/// pipe, which is a multiple of 512. On Windows, as measured, only a read that fills our buffer ends inside a write.
/// Elsewhere only the least a full pipe can hold is known.
fn may_end_in_a_write(_stderr: &File, read: usize) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        let size = _stderr.metadata().map_or(0, |pipe| pipe.st_blksize());
        read as u64 >= size || read.is_multiple_of(512)
    }
    #[cfg(windows)]
    {
        read >= READ_BYTES
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        read >= 8 * 1024
    }
}

#[cfg(unix)]
fn stderr_pipe() -> std::io::Result<(File, PipeWriter)> {
    let (reader, writer) = create_locked(std::io::pipe)?;
    Ok((File::from(std::os::fd::OwnedFd::from(reader)), writer))
}

/// A pipe with room for one byte. As measured, one waiting writer then has each write read on its own. Windows may take
/// the size as a hint. With more room, writes can share a read, and then their owner stays unknown.
#[cfg(windows)]
fn stderr_pipe() -> std::io::Result<(File, PipeWriter)> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    let (mut reader, mut writer) = (std::ptr::null_mut(), std::ptr::null_mut());
    create_locked(|| {
        // SAFETY: both pointers are valid for the call. Without security attributes no child inherits an end.
        let made = unsafe {
            windows_sys::Win32::System::Pipes::CreatePipe(
                &raw mut reader,
                &raw mut writer,
                std::ptr::null(),
                1,
            )
        };
        if made == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    })?;
    // SAFETY: CreatePipe just made both handles, and nothing else owns them.
    let (reader, writer) = unsafe {
        (
            File::from_raw_handle(reader),
            OwnedHandle::from_raw_handle(writer),
        )
    };
    Ok((reader, PipeWriter::from(writer)))
}

/// What one read of stderr took, and when.
pub(crate) struct StderrRead {
    bytes: Vec<u8>,
    at: Instant,
    /// It may have ended inside a write.
    full: bool,
}

/// The bridge's own hold on the stderr of a CLI. A process the CLI left behind can keep stderr open for long, so the
/// bridge says itself where the output ends.
pub(crate) struct StderrEnd {
    stderr: PipeWriter,
    exited: Arc<AtomicBool>,
    mark: Vec<u8>,
}

impl StderrEnd {
    /// Ends the reading. All that the CLI wrote is in the pipe before the mark. Waits while the pipe is full.
    pub(crate) fn finish(mut self) {
        self.exited.store(true, Ordering::Release);
        let _ = self.stderr.write_all(&self.mark);
    }
}

/// A pipe for the stderr of a CLI, which a thread of its own reads. The CLI can start its next write 5 microseconds
/// after the last one, so the thread sleeps in the read itself, and takes what comes before it wakes up the parser.
pub(crate) fn open_stderr() -> std::io::Result<(PipeWriter, StderrEnd, mpsc::Receiver<StderrRead>)>
{
    let (mut stderr, writer) = stderr_pipe()?;
    let exited = Arc::new(AtomicBool::new(false));
    // No output can hold it by chance, and what a process left behind writes may follow it.
    let mark = format!("\0{}\0", uuid::Uuid::new_v4()).into_bytes();
    let end = StderrEnd {
        stderr: writer.try_clone()?,
        exited: Arc::clone(&exited),
        mark: mark.clone(),
    };
    let (sender, received) = mpsc::channel(QUEUED_READS);
    std::thread::spawn(move || {
        let mut buffer = vec![0; READ_BYTES];
        let mut reads = Vec::new();
        let mut held = Vec::new();
        let mut open = true;
        while open {
            match stderr.read(&mut buffer) {
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) | Ok(0) => open = false,
                Ok(read) => {
                    let at = Instant::now();
                    let full = may_end_in_a_write(&stderr, read);
                    let mut bytes = std::mem::take(&mut held);
                    bytes.extend_from_slice(&buffer[..read]);
                    if exited.load(Ordering::Acquire) {
                        let end = bytes.windows(mark.len()).position(|part| part == mark);
                        open = end.is_none() && !sender.is_closed();
                        // The mark may be split over two reads.
                        let begun = (1..mark.len()).rev().find(|n| bytes.ends_with(&mark[..*n]));
                        let kept = end.unwrap_or(bytes.len() - begun.unwrap_or(0));
                        held = bytes.split_off(kept);
                    }
                    reads.push(StderrRead { bytes, at, full });
                }
            }
            if !open || reads.len() >= QUEUED_READS || !more_comes(&stderr) {
                for read in reads.drain(..) {
                    // The rest is still read, or the CLI would wait for room in the pipe.
                    let _ = sender.blocking_send(read);
                }
            }
        }
    });
    Ok((writer, end, received))
}

/// Whether there is more to read within a millisecond.
#[cfg(unix)]
fn more_comes(stderr: &File) -> bool {
    use std::os::fd::AsRawFd;
    let mut waiting = libc::pollfd {
        fd: stderr.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd, whose descriptor lives as long as the file.
    unsafe { libc::poll(&raw mut waiting, 1, 1) > 0 }
}

/// Windows cannot wait for a pipe without reading it.
#[cfg(windows)]
fn more_comes(_stderr: &File) -> bool {
    false
}

/// The events of the stderr of a running CLI.
pub(crate) struct StderrEvents {
    reads: mpsc::Receiver<StderrRead>,
    unread: std::io::Cursor<Vec<u8>>,
    line: Vec<u8>,
    /// The last read may have ended inside a write.
    full: bool,
    last_read: Instant,
    parser: Option<StderrLineParser>,
    /// Changes when the CLI prints answer text.
    answered: watch::Receiver<()>,
    printed: Arc<watch::Sender<()>>,
    prompts: Arc<TurnPrompts>,
}

impl StderrEvents {
    pub(crate) fn new(
        reads: mpsc::Receiver<StderrRead>,
        answered: watch::Receiver<()>,
        printed: Arc<watch::Sender<()>>,
        prompts: Arc<TurnPrompts>,
        resumed: Option<String>,
    ) -> Self {
        Self {
            reads,
            unread: std::io::Cursor::default(),
            line: Vec::new(),
            full: false,
            last_read: Instant::now(),
            parser: Some(StderrLineParser {
                session: resumed,
                ..StderrLineParser::default()
            }),
            answered,
            printed,
            prompts,
        }
    }

    /// The next events, which may be none, until stderr ends.
    pub(crate) async fn next(&mut self) -> Option<Vec<CliStreamEvent>> {
        let parser = self.parser.as_mut()?;
        let position = usize::try_from(self.unread.position()).unwrap_or(usize::MAX);
        let unread = self.unread.get_ref().get(position..).unwrap_or_default();
        if unread.is_empty() {
            let pause = match parser.pause {
                Pause::None if !self.full => Some(PAUSE),
                Pause::None | Pause::Short => Some(LONG_PAUSE),
                Pause::Long => None,
            }
            .filter(|_| self.line.is_empty());
            let read = tokio::select! {
                biased;
                // First, so that a late wake-up is not taken for a pause of the CLI.
                read = self.reads.recv() => read,
                Ok(()) = self.answered.changed() => return Some(parser.answer_text()),
                () = tokio::time::sleep_until(self.last_read + pause.unwrap_or_default()),
                    if pause.is_some() =>
                {
                    return Some(parser.pause(pause == Some(LONG_PAUSE)));
                }
            };
            let Some(read) = read else {
                let mut events = Vec::new();
                if !self.line.is_empty() {
                    events = parser.feed_line(&String::from_utf8_lossy(&self.line));
                }
                events.extend(self.parser.take()?.finish());
                return Some(events);
            };
            self.printed.send_replace(());
            // The parser may be late, but the times of the reads still show the pause.
            let events = match pause {
                Some(pause) if read.at >= self.last_read + pause => {
                    parser.pause(read.at >= self.last_read + LONG_PAUSE)
                }
                _ => Vec::new(),
            };
            parser.write_starts =
                self.line.is_empty() && (!self.full || parser.pause == Pause::Long);
            // The CLI prints a mark in one write. Another program that has its stderr may not.
            parser.split_mark |=
                parser.after_empty_line && self.line.len() < " > ".len() && !self.full;
            self.full = read.full;
            self.last_read = read.at;
            self.unread = std::io::Cursor::new(read.bytes);
            return Some(events);
        }
        let end = unread.iter().position(|byte| *byte == b'\n');
        let taken = end.map_or(unread.len(), |end| end + 1);
        let kept = taken.min(MAX_LINE_BYTES - self.line.len());
        self.line.extend_from_slice(&unread[..kept]);
        self.unread.set_position((position + taken) as u64);
        if end.is_none() {
            return Some(Vec::new());
        }
        parser.steered |= self.prompts.steered();
        let events = parser.feed_line(&String::from_utf8_lossy(&self.line));
        self.line.clear();
        Some(events)
    }
}

/// Stateful parser for non-JSON NO_COLOR=1 aside CLI stderr lines.
#[derive(Default)]
struct StderrLineParser {
    block: Block,
    /// Lines of what may be a call, until it is complete.
    open_call: String,
    /// How many lines could have been its last one.
    call_ends: usize,
    batch: Batch,
    /// The output may hold the start of a call over several lines.
    call_in_output: bool,
    calls: u64,
    batches: u64,
    session: Option<String>,
    session_printed: bool,
    after_empty_line: bool,
    /// The next line surely starts a write.
    write_starts: bool,
    /// The empty line before surely started a write.
    empty_line_starts_write: bool,
    /// A write ended between the empty line and the end of the mark of a result.
    split_mark: bool,
    /// How long the CLI has printed nothing.
    pause: Pause,
    /// The person sent a message into the turn, after which a call may have no id again.
    steered: bool,
    /// The CLI printed something this parser does not know, so no result has a certain owner.
    unknown_format: bool,
}

#[derive(Default, Clone, Copy, PartialEq, PartialOrd)]
enum Pause {
    #[default]
    None,
    Short,
    Long,
}

/// What a line without a marker of its own continues.
#[derive(Default, Clone, Copy, PartialEq)]
enum Block {
    #[default]
    None,
    Thinking,
    Output,
}

impl StderrLineParser {
    fn feed_line(&mut self, raw_line: &str) -> Vec<CliStreamEvent> {
        let line = raw_line.trim_end_matches(&['\r', '\n'][..]);
        let mut events = Vec::new();
        let write_starts = std::mem::take(&mut self.write_starts);
        let split_mark = std::mem::take(&mut self.split_mark);
        if !self.open_call.is_empty() {
            if line.starts_with(' ') && self.open_call.len() < MAX_LINE_BYTES {
                self.open_call.push('\n');
                self.open_call.push_str(line);
                match self.end_of_call(line) {
                    Some(call) if self.can_start(&call) => {
                        self.open_call.clear();
                        events.push(self.start_call(call));
                    }
                    Some(_) => events = self.abandon_call(),
                    None => {}
                }
                return events;
            }
            events = self.abandon_call();
        }
        if line.is_empty() {
            self.after_empty_line = true;
            self.empty_line_starts_write = write_starts;
            if self.block == Block::Output {
                self.batch.line(line);
            }
            return events;
        }
        let after_empty_line = std::mem::take(&mut self.after_empty_line);
        let pause = std::mem::take(&mut self.pause);
        let in_output = self.block == Block::Output;

        if let Some(text) = line.strip_prefix(" > ").or((line == " >").then_some(""))
            && self.calls > 0
            && (after_empty_line || !in_output)
        {
            self.block = Block::Output;
            self.batch.doubt |= split_mark;
            let certain = !in_output || (after_empty_line && self.empty_line_starts_write);
            self.batch.start(Start::of_result(certain), text);
            return events;
        }
        // What starts a write is no further line of a result.
        let starts_write = write_starts || (after_empty_line && self.empty_line_starts_write);
        if (!in_output || pause > Pause::None || starts_write)
            && let Some(marked) = self.marker(line, after_empty_line, pause)
        {
            events.extend(marked);
            return events;
        }
        if after_empty_line && self.block == Block::Thinking {
            events.push(CliStreamEvent::ThoughtDelta("\n".to_owned()));
        }
        if in_output {
            self.look_for_call(line, after_empty_line);
        }
        events.extend(self.plain_line(line));
        events
    }

    /// A call the CLI printed right after a result can end up in one read with it, and then looks like its text.
    fn look_for_call(&mut self, line: &str, after_empty_line: bool) {
        let ends = split_id(line).is_some();
        if after_empty_line {
            self.batch.doubt |= ends && split_call(line).is_some();
            self.call_in_output = !ends && opens_call(line);
        } else if self.call_in_output {
            self.call_in_output = line.starts_with(' ') && !ends;
            self.batch.doubt |= line.starts_with(' ') && ends;
        }
    }

    /// The open call, when this line is its last one.
    fn end_of_call(&mut self, line: &str) -> Option<PrintedCall> {
        if split_id(line).is_none() {
            let may_end = line.ends_with(')') && self.open_call.len() <= MAX_PARSED_CALL_BYTES;
            if !may_end || self.call_ends >= MAX_CALL_ENDS {
                return None;
            }
            self.call_ends += 1;
        }
        complete_call(&self.open_call, true)
    }

    /// Nothing was printed for a while, so the results printed so far are whole. GOAT writes a row once, so
    /// a result waits for the end of the step while its owner could still turn out to be another call.
    fn pause(&mut self, long: bool) -> Vec<CliStreamEvent> {
        self.pause = if long { Pause::Long } else { Pause::Short };
        if self.unknown_format {
            return Vec::new();
        }
        self.batch.show_owned().unwrap_or_default()
    }

    /// The CLI printed answer text. After a pause it says that every call is over. Without one it was
    /// written before the calls just read.
    fn answer_text(&mut self) -> Vec<CliStreamEvent> {
        if self.pause != Pause::Long {
            return Vec::new();
        }
        self.block = Block::None;
        self.end_batch(true)
    }

    /// Reports what is left when stderr ends. How the turn ended decides about calls without a result.
    fn finish(&mut self) -> Vec<CliStreamEvent> {
        let mut events = self.abandon_call();
        events.extend(self.end_batch(false));
        events
    }

    fn plain_line(&mut self, line: &str) -> Option<CliStreamEvent> {
        match self.block {
            Block::Thinking => return Some(CliStreamEvent::ThoughtDelta(format!("{line}\n"))),
            Block::Output => self.batch.line(line),
            // Nothing is known to print this. It is kept, but belongs to no call.
            Block::None if self.calls > 0 => self.batch.unmarked(line),
            Block::None => return Some(CliStreamEvent::UnknownLine(line.to_owned())),
        }
        None
    }

    /// The events of a line that starts something new.
    fn marker(
        &mut self,
        line: &str,
        after_empty_line: bool,
        pause: Pause,
    ) -> Option<Vec<CliStreamEvent>> {
        let after = |prefix: &str| {
            line.trim()
                .strip_prefix(prefix)
                .map(str::trim)
                .filter(|rest| !rest.is_empty())
                .map(str::to_owned)
        };
        if let Some(id) =
            after("created new session:").or_else(|| after("continuing existing session:"))
        {
            return Some(self.session_line(id).into_iter().collect());
        }
        if let Some(rest) = line.strip_prefix("Thinking:") {
            let mut events = self.end_batch(true);
            self.block = Block::Thinking;
            let thought = rest.trim_start();
            if !thought.is_empty() {
                events.push(CliStreamEvent::ThoughtDelta(format!("{thought}\n")));
            }
            return Some(events);
        }
        if let Some(message) = after("• Error").or_else(|| after("Error:")) {
            self.block = Block::None;
            return Some(vec![CliStreamEvent::ErrorLine(message)]);
        }

        let thinking = self.block == Block::Thinking;
        if self.block != Block::None && !after_empty_line {
            return None;
        }
        // Prose may look like a call, unless it is written exactly as the CLI writes one.
        let call = complete_call(line, !thinking);
        if !call
            .as_ref()
            .map_or_else(|| opens_call(line), |call| self.can_start(call))
        {
            self.batch.doubt |= self.calls == 0 && split_call(line).is_some();
            return None;
        }
        // Calls of one step come at once. A call after a pause means that the earlier ones are over.
        let mut events = if pause == Pause::Long || self.batch.has_output() {
            self.end_batch(true)
        } else {
            Vec::new()
        };
        match call {
            Some(call) => events.push(self.start_call(call)),
            None => {
                line.clone_into(&mut self.open_call);
                self.call_ends = 0;
            }
        }
        Some(events)
    }

    /// Only the first session line counts, and none in a thought: another one would send the next message to another
    /// session. It also counts when a resumed turn got a new session. Answer text may
    /// overtake it, as it comes through another pipe.
    fn session_line(&mut self, id: String) -> Option<CliStreamEvent> {
        if self.calls == 0 && self.block != Block::Thinking && !self.session_printed {
            self.session_printed = true;
            self.session = Some(id.clone());
            return Some(CliStreamEvent::SessionId(id));
        }
        if self.session.as_ref() != Some(&id) {
            eprintln!(r#"aside-acp: {{"level":"warn","event":"later_session_line_ignored"}}"#);
        }
        None
    }

    /// In a thought, a later call without an id is prose.
    fn can_start(&self, call: &PrintedCall) -> bool {
        call.id.is_some() || self.calls == 0 || self.steered || self.block != Block::Thinking
    }

    fn start_call(&mut self, call: PrintedCall) -> CliStreamEvent {
        self.block = Block::None;
        self.calls += 1;
        if call.id.is_none() && self.calls > 1 && !self.steered && !self.unknown_format {
            self.unknown_format = true;
            eprintln!(r#"aside-acp: {{"level":"warn","event":"unknown_cli_output_format"}}"#);
        }
        let id = call
            .id
            .unwrap_or_else(|| format!("cli-tool-{}", self.calls));
        let shown = call.fields.as_ref().map(cli_args::shortened);
        // A change of a file is made from what was written, not from what the row shows.
        let fields = call.fields.and_then(cli_args::bounded).unwrap_or_default();
        self.batch.call(id.clone(), call.name.clone(), fields);
        let printed = match call.name.as_str() {
            "bash" => call.args.trim().to_owned(),
            _ => cli_args::without_data(call.args.trim()),
        };
        CliStreamEvent::ToolStart {
            id,
            name: call.name,
            args_preview: BoundedText::arguments(&printed),
            fields: shown.and_then(cli_args::bounded),
        }
    }

    /// The open lines did not become a call. In a thought they can be prose. Elsewhere they are a call this parser
    /// cannot read, so the owners of what its step prints are in doubt.
    fn abandon_call(&mut self) -> Vec<CliStreamEvent> {
        let lines = std::mem::take(&mut self.open_call);
        let Some((name, args)) = split_call(&lines) else {
            return Vec::new();
        };
        self.batch.doubt |= self.calls == 0 || self.block == Block::None;
        if self.block == Block::None || lines.len() > MAX_PARSED_CALL_BYTES {
            eprintln!(r#"aside-acp: {{"level":"warn","event":"unreadable_call"}}"#);
            return vec![self.start_call(PrintedCall {
                name: name.to_owned(),
                args: args.trim_end().trim_end_matches(')').to_owned(),
                id: None,
                fields: None,
            })];
        }
        lines
            .lines()
            .filter_map(|line| self.plain_line(line))
            .collect()
    }

    /// Shows what the batch printed. With "over", its calls without a result end too.
    fn end_batch(&mut self, over: bool) -> Vec<CliStreamEvent> {
        let mut batch = std::mem::take(&mut self.batch);
        let owned = (!self.unknown_format).then(|| batch.show_owned()).flatten();
        let mut events = owned.unwrap_or_else(|| {
            self.batches += 1;
            batch.show_apart(self.batches)
        });
        if over {
            events.extend(batch.close());
        }
        events
    }
}

struct PrintedCall {
    name: String,
    args: String,
    id: Option<String>,
    fields: Option<Map<String, Value>>,
}

/// The call that ends with this text. With "loose", an id is enough where the arguments do not parse.
fn complete_call(text: &str, loose: bool) -> Option<PrintedCall> {
    let (name, rest) = split_call(text)?;
    let (args, id) = match split_id(rest) {
        Some((args, id)) => (args, Some(id.to_owned())),
        None => (rest.strip_suffix(')')?, None),
    };
    let fields = cli_args::parse(args);
    ((loose && id.is_some()) || fields.is_some()).then(|| PrintedCall {
        name: name.to_owned(),
        args: args.to_owned(),
        id,
        fields,
    })
}

/// The text before ") [id]", and the id.
fn split_id(text: &str) -> Option<(&str, &str)> {
    let (before, id) = text.strip_suffix(']')?.rsplit_once(") [")?;
    (!id.is_empty() && !id.contains(char::is_whitespace)).then_some((before, id))
}

/// Whether the line may be the first of a call over several lines.
fn opens_call(line: &str) -> bool {
    let Some((_, rest)) = split_call(line) else {
        return false;
    };
    match rest.chars().next() {
        Some(quote @ ('\'' | '"')) => rest[1..].contains(&format!("{quote}: ")),
        _ => rest
            .split_once(": ")
            .is_some_and(|(key, _)| !key.is_empty() && key.chars().all(is_name_char)),
    }
}

/// "name(rest" of a line that starts like a tool call.
fn split_call(line: &str) -> Option<(&str, &str)> {
    let (name, rest) = line.split_once('(')?;
    let valid = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| is_name_char(c) || c == '-');
    valid.then_some((name, rest))
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The events of printed text, in which "|" starts a write and a form feed is a pause before one.
    fn feed(text: &str) -> Vec<CliStreamEvent> {
        let mut parser = StderrLineParser::default();
        let mut events = Vec::new();
        for write in text.split_inclusive(['|', '\u{c}']) {
            for line in write.trim_end_matches(['|', '\u{c}']).split_inclusive('\n') {
                events.extend(parser.feed_line(line));
            }
            if write.ends_with('\u{c}') {
                events.extend(parser.pause(true));
            }
            parser.write_starts = true;
        }
        events.extend(parser.finish());
        events
    }

    /// Every started tool: its id, its name and the last output reported for it.
    fn tools(text: &str) -> Vec<(String, String, Option<String>)> {
        let mut tools: Vec<(String, String, Option<String>)> = Vec::new();
        for event in feed(text) {
            match event {
                CliStreamEvent::ToolStart { id, name, .. } => tools.push((id, name, None)),
                CliStreamEvent::ToolResult { id, output, .. } => {
                    tools.iter_mut().find(|t| t.0 == id).expect("started").2 = Some(output);
                }
                _ => {}
            }
        }
        tools
    }

    fn tool(id: &str, name: &str, output: &str) -> (String, String, Option<String>) {
        (id.into(), name.into(), Some(output.into()))
    }

    const THREE: &str = concat!(
        "\nbash(title: 'A', command: 'a')\n",
        "\nbash(title: 'B', command: 'b') [t_b]\n",
        "\nread_file(path: '/c.png') [t_c]\n",
    );

    #[test]
    fn parallel_results_go_to_their_calls_in_order() {
        let printed = "\u{c}\n > A1\n\n > A2\n|\n > B1\n|\n > Read image file [image/png]\n\u{c}";
        assert_eq!(
            tools(&format!("{THREE}{printed}")),
            [
                tool("cli-tool-1", "bash", "A1\n\n > A2"),
                tool("t_b", "bash", "B1"),
                tool("t_c", "read_file", "Read image file [image/png]"),
            ]
        );
    }

    #[test]
    fn a_result_in_doubt_is_shown_in_no_call() {
        let (one, two) = ("\na() [1]\n\n > one\n", "\nb() [2]\n\n > two\n");
        let image = "\n > Read image file [image/png]\n";
        for (text, calls, apart) in [
            // One of three calls printed nothing, and nothing says which.
            (
                format!("{THREE}\n > one\n|\n > two\n"),
                3,
                Some("one\n\n > two"),
            ),
            (
                format!("{THREE}{image}"),
                3,
                Some("Read image file [image/png]"),
            ),
            // As many as calls, but the text of another tool, or one that may be a line of the one before.
            (
                format!("{THREE}{image}|\n > 2\n|\n > 3\n"),
                3,
                Some("Read image file [image/png]\n\n > 2\n\n > 3"),
            ),
            (
                format!("{THREE}\n > 1\n|\n > 2\n{image}"),
                3,
                Some("1\n\n > 2\n\n > Read image file [image/png]"),
            ),
            // What a late reader takes together, and what follows a finished result.
            (format!("{one}|{two}"), 2, None),
            (format!("{one}{two}"), 1, Some("one\n\nb() [2]\n\n > two")),
            (
                format!("{one}\nb('x-y': 1,\n  z: 2) [2]\n\u{c}\n > two\n"),
                1,
                Some("one\n\nb('x-y': 1,\n  z: 2) [2]\n\n > two"),
            ),
            (format!("{one}\u{c}late\n\u{c}{two}"), 2, Some("late")),
            // A call that cannot be read is one of them all the same.
            (
                "\na(n: NaN)\n\nb() [2]\n\n > one\n|\n > two\n".into(),
                2,
                Some("one\n\n > two"),
            ),
            // A second call without an id is a format this parser does not know.
            ("\na()\n\n > a\n\u{c}\nb()\n\n > b\n".into(), 2, Some("b")),
        ] {
            let mut shown = tools(&text);
            let row = shown.iter().position(|tool| tool.0 == "cli-output-1");
            let row = row.map(|row| shown.remove(row));
            assert_eq!(row.and_then(|tool| tool.2).as_deref(), apart, "{text}");
            assert_eq!(shown.len(), calls, "{text}");
        }
        let name = "Output of 3 parallel calls (bash, read_file)";
        assert_eq!(tools(&format!("{THREE}{image}"))[3].1, name);
        // Lines that look like results leave a later one its room.
        let many = "\n > quoted\n".repeat(9_000);
        let shown = tools(&format!("\na() [1]\n\nb() [2]\n{many}|\n > two\n"));
        assert_eq!(shown[1], tool("2", "b", "two"));
        assert!(
            shown[0]
                .2
                .as_ref()
                .is_some_and(|text| text.ends_with("bytes not shown]"))
        );
    }

    #[tokio::test]
    async fn the_mark_ends_the_reading_while_another_process_can_write() {
        let (_left, mut end, mut reads) = open_stderr().expect("pipe");
        end.exited.store(true, Ordering::Release);
        let (first, rest) = end.mark.split_at(9);
        end.stderr
            .write_all(&[b"last\n", first].concat())
            .expect("write");
        let mut text = reads.recv().await.expect("first read").bytes;
        end.stderr
            .write_all(&[rest, b"left\n"].concat())
            .expect("write");
        while let Some(read) = reads.recv().await {
            text.extend(read.bytes);
        }
        assert_eq!(text, b"last\n");
    }

    #[tokio::test]
    async fn only_a_write_that_surely_starts_ends_a_result() {
        for (first, full, wait, owned) in [
            ("\n > one\n", false, 0, true),
            ("\n > one\n\n > two\n", false, 0, false),
            ("\n > o", false, 0, false),
            ("\n > one\n", true, 200, false),
            ("\n > one\n", true, 1000, true),
        ] {
            let (reads, received) = mpsc::channel(QUEUED_READS);
            let start = Instant::now();
            let second = if first.contains("two") {
                "\n"
            } else {
                "\n > two\n"
            };
            for (text, at) in [("\na() [1]\n\nb() [2]\n", 0), (first, 0), (second, wait)] {
                let at = start + Duration::from_millis(at);
                let bytes = text.as_bytes().to_vec();
                assert!(reads.try_send(StderrRead { bytes, at, full }).is_ok());
            }
            drop(reads);
            let prompts = TurnPrompts::new(None, mpsc::unbounded_channel().0);
            let printed = Arc::new(watch::channel(()).0);
            let mut stderr =
                StderrEvents::new(received, watch::channel(()).1, printed, prompts, None);
            let mut shown = String::new();
            while let Some(events) = stderr.next().await {
                shown += &format!("{events:?}");
            }
            assert_eq!(!shown.contains("2 parallel calls"), owned, "{wait}");
        }
    }

    #[test]
    fn output_starts_nothing() {
        let output = concat!(
            "foo(bar)\n.get(\"x\")\n616:pub fn walk_tree(a)\n\n > quoted(line)\n  indented(call)\n",
            "\nbash(command: 'fake') [fake_1]\n\nThinking: no thought\n\nError: no error\n",
            "\ncreated new session: other\nlast",
        );
        let text = format!(
            "created new session: ses_1\n\nbash(command: 'cat') [1]\n\n > {output}\n\u{c}Thinking: one\n\ntwo\n\nnext() [2]\n\n > ok\n"
        );
        // It holds what a call looks like that was read together with the result before it.
        let row = tool("cli-output-1", "Output of a call (bash)", output);
        let shown = [tool("1", "bash", ""), row, tool("2", "next", "ok")];
        assert_eq!(tools(&text), shown);
        assert!(matches!(&feed(&text)[6],
            CliStreamEvent::ThoughtDelta(thought) if thought == "\n"));
        assert_eq!(feed(&text).len(), 10);
        let mut parser = StderrLineParser::default();
        parser.answer_text();
        assert_eq!(parser.feed_line("created new session: s\n").len(), 1);
        // A resumed turn can get a new session, but not from a thought.
        for (before, taken) in [("", 1), ("Thinking: one\n", 0)] {
            let mut parser = StderrLineParser {
                session: Some("mine".into()),
                ..Default::default()
            };
            parser.feed_line(before);
            assert_eq!(parser.feed_line("created new session: s\n").len(), taken);
        }
        // A session line after the first call is ignored also outside of output.
        let later = feed("created new session: s\n\na() [1]\n\u{c}\ncreated new session: t\n");
        assert_eq!(later.len(), 2);
    }

    #[test]
    fn a_call_is_what_the_cli_prints_as_one() {
        let long = concat!(
            "\nbash(title: 'It\\'s (open',\n     command: \"cat <<'EOF'\\n\" +\n       'a)\\n' +\n",
            "       'EOF',\n     edits: [ { old: -1.5, new: null }, ... 2 more items ]) [t_1]\n > ok\n",
        );
        let events = feed(long);
        let update = crate::cli::cli_event_to_acp_update(&events[0]).expect("update");
        let input = json!({
            "title": "It's (open", "command": "cat <<'EOF'\na)\nEOF",
            "edits": [{ "old": -1.5, "new": null }, "… 2 more items"]
        });
        assert_eq!(
            (&update["toolCallId"], &update["kind"]),
            (&json!("t_1"), &json!("execute"))
        );
        assert_eq!(update["rawInput"], input);
        // The row has the title the agent gave.
        for (call, title) in [
            ("repl(title: 'Show it', code: '')", "Repl: Show it"),
            ("bash(title: 'List', command: 'ls')", "bash"),
            ("search_tools(query: 'files')", "Searched tools: files"),
            (
                &format!("edit_file(path: '/{}/a.txt/', edits: [])", "w".repeat(130)),
                "Edit a.txt",
            ),
            ("websearch(query: 'a', queries: [ 'b' ])", "websearch"),
            ("webfetch(url: 'a', prompt: 'b')", "webfetch"),
        ] {
            let events = feed(&format!("\n{call} [t_3]\n"));
            let update = crate::cli::cli_event_to_acp_update(&events[0]).expect("update");
            let name = call.split('(').next();
            assert_eq!(
                (update["title"].as_str(), update["name"].as_str()),
                (Some(title), name)
            );
            assert!(update["kind"] != "search" && update["kind"] != "fetch");
        }
        let url = format!("'data:image/png;base64,{}=='", "A".repeat(66));
        let short = "'data:image/png;base64,... (49 bytes)'";
        assert_eq!(cli_args::without_data(&url), short);
        let other = url.replace("data:", "see ");
        assert_eq!(cli_args::without_data(&other), other);
        // A command is never shortened or lost.
        for (args, command) in [
            (format!("command: {url}").as_str(), url.trim_matches('\'')),
            ("command: 'ls', n: NaN", "command: 'ls', n: NaN"),
            ("cmd: 'ls'", "cmd: 'ls'"),
        ] {
            let events = feed(&format!("\nbash({args}) [t_4]\n"));
            let update = crate::cli::cli_event_to_acp_update(&events[0]).expect("update");
            assert_eq!(update["rawInput"]["command"], command);
        }
        // Only the CLI's own words about this very file make a change of it.
        let long = "x\\n".repeat(9_000);
        for row in [
            "write_file(file_path: '/a', content: 'x\\n\\n') | Successfully wrote '/a' | x\n\n",
            &format!(
                "write_file(file_path: '/a', content: {url}) | Successfully wrote '/a' | {}",
                url.trim_matches('\'')
            ),
            "write_file(file_path: '/a', content: 'x') | Successfully wrote '/b' |",
            "edit_file(path: '/a', edits: [ { oldText: 'o', newText: 'n' } ]) | Successfully replaced 2 block(s) in /a. |",
            "write_file(file_path: '/a', content: 'x') | EACCES: permission denied, open '/a' |",
            "write_file(file_path: '/a', content: 'x', tool: 'y') | Successfully wrote '/a' |",
            &format!("write_file(file_path: '/a', content: '{long}') | Successfully wrote '/a' |"),
            "edit_file(path: '/a', edits: [ { oldText: 'o', newText: 'n' } ]) | Successfully replaced 1 block(s) in /a. | n\n",
            "edit_file(path: '/a', edits: [ { oldText: 'a\\n', newText: '' }, { oldText: 'b', newText: 'x' } ]) | Successfully replaced 2 block(s) in /a. | x\n",
            "edit_file(path: '/a', edits: [ { oldText: 'a', newText: 'b' }, { oldText: 'b', newText: 'a' } ]) | Successfully replaced 2 block(s) in /a. |",
            "edit_file(path: '/a', edits: [ { oldText: 'a\\n', newText: 'b' } ]) | Successfully replaced 1 block(s) in /a. |",
            "websearch(query: 'a') | Error: no network |",
            "webfetch(url: 'a') | Error: a page about errors |",
            "edit_file(path: '/a', edits: [ { oldText: 'o', newText: 'n' } ]) | Error: edits[0].old_string not found |",
            "edit_file(path: '/a', edits: [], appendText: 'z') | Successfully appended to /a. | z",
        ] {
            let (call, rest) = row.split_once(" | ").expect("result");
            let (result, new) = rest.split_once(" |").expect("change");
            let new = new.trim_start_matches(' ');
            let events = feed(&format!("\n{call} [t_5]\n\n > {result}\n"));
            let update = crate::cli::cli_event_to_acp_update(&events[1]).expect("update");
            let changed = update["content"][0]["newText"].as_str();
            assert_eq!(changed.unwrap_or_default(), new, "{result}");
            assert_eq!(update["kind"] == "edit", !new.is_empty(), "{result}");
            let is_error = result.starts_with('E');
            let has_failed = is_error && !call.starts_with("webfetch");
            assert_eq!(update["status"] == "failed", has_failed, "{result}");
            assert_eq!(update["kind"] == "other", is_error, "{result}");
        }
        assert_eq!(events.len(), 2);

        // Prose of a thought and lines that break off are none, and hide nothing that follows.
        let events = feed(concat!(
            "Thinking: compare\nfoo(bar: 'and more\nmore(prose)\n\nopen(url: 'https://example.com')\n",
            "\nbroken(text: 'x',\nnot(a, call)\n\nError: stopped\n",
        ));
        assert!(matches!(&events[1], CliStreamEvent::ThoughtDelta(t) if t.contains("and more")));
        assert!(matches!(&events[2], CliStreamEvent::ThoughtDelta(t) if t.contains("prose")));
        assert!(matches!(&events[3], CliStreamEvent::ToolStart { name, .. } if name == "open"));
        assert!(matches!(&events[4], CliStreamEvent::ToolStart { name, .. } if name == "broken"));
        assert!(matches!(&events[5], CliStreamEvent::ErrorLine(_)));
        assert!(
            matches!(&events[7], CliStreamEvent::ToolResult { output, .. }
            if output == "not(a, call)")
        );

        // Neither arguments nor output grow without bound.
        let long = "é".repeat(40_000);
        let events = feed(&format!("\nrun(a: '{long}') [t_3]\n\n > {long}\n"));
        assert!(
            events
                .iter()
                .all(|event| format!("{event:?}").len() < 70_000)
        );
        // Nor does a cut leave a part of a key, which nobody would know as one.
        let (title, code) = ("- ".repeat(55), " ".repeat(16_380));
        let key = "AKIA0123456789ABCDEF";
        let events = feed(&format!(
            "\nrepl(title: '{title}{key}', code: '{code}{key}') [t_4]\n\n > {}postgres://me:{key}!\n",
            "x ".repeat(32_760)
        ));
        let update = crate::cli::cli_event_to_acp_update(&events[0]).expect("update");
        let result = crate::cli::cli_event_to_acp_update(&events[1]).expect("result");
        let output = &result["content"][0]["content"]["text"];
        for cut in [&update["title"], &update["rawInput"]["code"], output] {
            assert!(
                cut.as_str().is_some_and(|cut| cut.contains('…')
                    && !cut.contains("AKIA")
                    && !cut.contains("me:")),
                "{cut}"
            );
        }
    }

    #[test]
    fn answer_text_after_a_pause_ends_calls_that_printed_nothing() {
        let mut parser = StderrLineParser::default();
        parser.feed_line("\n");
        parser.feed_line("bash(command: 'true') [1]\n");
        assert!(parser.answer_text().is_empty(), "written before the call");
        parser.pause(true);
        assert!(matches!(&parser.answer_text()[..],
            [CliStreamEvent::ToolResult { id, output, .. }] if id == "1" && output.is_empty()));
    }
}
