use crate::isolation;
use goat2_screen_cell::{
    CODE_CALLS_PER_CELL, CODE_CONSOLE_BYTES, CODE_PARALLEL_MAX, CODE_PENDING_CALLS,
    CODE_RETURN_BYTES, CodeCellLimits, PROTOCOL_FRAME_BYTES, STACK_BYTES, SYNC_CPU_SLICE,
    SyncSliceDeadline, strip_dangerous_globals,
};
use rquickjs::{
    Array, Context, Ctx, Exception, Function, Persistent, Runtime, Value,
    promise::{PromiseHookType, PromiseState},
};
use serde_json::{Value as Json, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    io,
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(any(not(unix), test))]
use std::{
    collections::VecDeque,
    io::Write,
    sync::{Arc, Condvar, Mutex},
};

const FRAME: usize = PROTOCOL_FRAME_BYTES;
const MAX_BINDINGS: usize = 4096;
const MAX_BINDING_BYTES: usize = 2048;
const MAX_JOURNAL_ENTRIES: usize = 128;
const MAX_JOURNAL_BYTES: usize = 16 * 1024;
const MAX_PARTIAL_BYTES: usize = 16 * 1024;
const MAX_GOAT_CALLS_PER_TOOL: usize = 16;
const MAX_GOAT_TASKS_PER_CELL: usize = 4;
const KV_MAX_KEY_BYTES: usize = 128;
const KV_MAX_VALUE_BYTES: usize = 16 * 1024;
const MAX_NOTIFY_PER_CELL: u32 = 32;
// Send messages intact for host redaction before display truncation.
const MAX_NOTIFY_WIRE_BYTES: usize = 8 * 1024;
const MAX_NOTIFY_WIRE_TOTAL_BYTES: usize = 64 * 1024;
const PRELUDE: &str = include_str!("prelude.js");
const GOAT_PRELUDE: &str = include_str!("goat_prelude.js");
const NOTES: &str = include_str!("notes.js");
/// v1 ScreenCellScope.ts (cells run as async function bodies, top-level bindings kept), trusted
/// context only.
const CELL_SCOPE: &str = include_str!("cell_scope.js");
/// v1 keepDeclarations: the guest's __screenKeep, installed after screen and console.
const KEEP_DECLARATIONS: &str = include_str!("keep_declarations.js");

thread_local! {
    static OUTPUT_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

#[cfg(unix)]
fn prepare_stdout() -> io::Result<()> {
    let flags = unsafe { libc::fcntl(1, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(1, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(any(not(unix), test))]
struct OutputState {
    queue: VecDeque<(u64, Vec<u8>)>,
    enqueued_seq: u64,
    flushed_seq: u64,
    error: Option<io::ErrorKind>,
    closed: bool,
}

/// Non-blocking deadline-aware framed writer backed by a dedicated writer thread and bounded
/// queue. Used on Windows (where stdout pipes cannot be `poll()`ed) and unit-tested cross-platform.
#[cfg(any(not(unix), test))]
struct ChannelOutput {
    state: Arc<(Mutex<OutputState>, Condvar)>,
    capacity: usize,
}

#[cfg(any(not(unix), test))]
impl ChannelOutput {
    const MAX_PENDING_FRAMES: usize = 16;

    fn from_writer<W: Write + Send + 'static>(mut writer: W) -> Self {
        let state = Arc::new((
            Mutex::new(OutputState {
                queue: VecDeque::new(),
                enqueued_seq: 0,
                flushed_seq: 0,
                error: None,
                closed: false,
            }),
            Condvar::new(),
        ));
        let worker_state = Arc::clone(&state);
        std::thread::spawn(move || {
            let (lock, cvar) = &*worker_state;
            loop {
                let item = {
                    let mut guard = match lock.lock() {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    loop {
                        if let Some(item) = guard.queue.pop_front() {
                            cvar.notify_all();
                            break Some(item);
                        }
                        if guard.closed {
                            break None;
                        }
                        guard = match cvar.wait(guard) {
                            Ok(g) => g,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                    }
                };
                let Some((seq, bytes)) = item else {
                    break;
                };
                let write_res = writer.write_all(&bytes).and_then(|()| writer.flush());
                let mut guard = match lock.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                match write_res {
                    Ok(()) => {
                        guard.flushed_seq = seq;
                        cvar.notify_all();
                    }
                    Err(err) => {
                        guard.error = Some(err.kind());
                        guard.closed = true;
                        guard.queue.clear();
                        cvar.notify_all();
                        break;
                    }
                }
            }
        });
        Self {
            state,
            capacity: Self::MAX_PENDING_FRAMES,
        }
    }

    fn send(&self, data: Vec<u8>, until: Option<Instant>) -> io::Result<()> {
        if let Some(end) = until
            && end <= Instant::now()
        {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "output deadline exceeded",
            ));
        }
        let (lock, cvar) = &*self.state;
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let check_status = |state: &OutputState| -> io::Result<()> {
            if let Some(kind) = state.error {
                return Err(io::Error::new(kind, "stdout write failed"));
            }
            if state.closed {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "stdout closed"));
            }
            Ok(())
        };
        check_status(&guard)?;

        while guard.queue.len() >= self.capacity {
            match until {
                Some(end) => {
                    let remaining = end.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "output deadline exceeded",
                        ));
                    }
                    let (next_guard, wait_res) = match cvar.wait_timeout(guard, remaining) {
                        Ok(res) => res,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    guard = next_guard;
                    check_status(&guard)?;
                    if wait_res.timed_out() && guard.queue.len() >= self.capacity {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "output deadline exceeded",
                        ));
                    }
                }
                None => {
                    guard = match cvar.wait(guard) {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    check_status(&guard)?;
                }
            }
        }

        guard.enqueued_seq = guard.enqueued_seq.saturating_add(1);
        let seq = guard.enqueued_seq;
        guard.queue.push_back((seq, data));
        cvar.notify_all();

        while guard.flushed_seq < seq {
            check_status(&guard)?;
            match until {
                Some(end) => {
                    let remaining = end.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "output deadline exceeded",
                        ));
                    }
                    let (next_guard, wait_res) = match cvar.wait_timeout(guard, remaining) {
                        Ok(res) => res,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    guard = next_guard;
                    if guard.flushed_seq >= seq {
                        break;
                    }
                    check_status(&guard)?;
                    if wait_res.timed_out() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "output deadline exceeded",
                        ));
                    }
                }
                None => {
                    guard = match cvar.wait(guard) {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                }
            }
        }
        Ok(())
    }
}

#[cfg(any(not(unix), test))]
impl Drop for ChannelOutput {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.state;
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.closed = true;
        cvar.notify_all();
    }
}

#[cfg(not(unix))]
static STDOUT_OUTPUT: std::sync::OnceLock<ChannelOutput> = std::sync::OnceLock::new();

#[cfg(not(unix))]
fn stdout_output() -> &'static ChannelOutput {
    STDOUT_OUTPUT.get_or_init(|| ChannelOutput::from_writer(io::stdout()))
}

#[cfg(not(unix))]
fn prepare_stdout() -> io::Result<()> {
    let _ = stdout_output();
    Ok(())
}

fn send(value: &Json) -> io::Result<()> {
    let mut data = serde_json::to_vec(value)?;
    if data.len() > FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "output frame too large",
        ));
    }
    data.push(b'\n');
    #[cfg(unix)]
    {
        let mut offset = 0;
        while offset < data.len() {
            let timeout = OUTPUT_DEADLINE.with(|deadline| match deadline.get() {
                Some(end) => {
                    let remaining = end.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        0
                    } else {
                        remaining
                            .as_millis()
                            .saturating_add(1)
                            .min(i32::MAX as u128) as i32
                    }
                }
                None => -1,
            });
            if timeout == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "output deadline exceeded",
                ));
            }
            let mut poll = libc::pollfd {
                fd: 1,
                events: libc::POLLOUT,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut poll, 1, timeout) };
            if ready == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "output deadline exceeded",
                ));
            }
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            let n = unsafe { libc::write(1, data[offset..].as_ptr().cast(), data.len() - offset) };
            if n < 0 {
                let error = io::Error::last_os_error();
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) {
                    continue;
                }
                return Err(error);
            }
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "stdout closed"));
            }
            offset += n as usize;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let deadline = OUTPUT_DEADLINE.with(Cell::get);
        stdout_output().send(data, deadline)
    }
}

fn try_parse_buffered_frame(bytes: &mut Vec<u8>) -> io::Result<Option<Json>> {
    if let Some(index) = bytes.iter().position(|b| *b == b'\n') {
        if index > FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "frame too large",
            ));
        }
        let line: Vec<u8> = bytes.drain(..=index).collect();
        return serde_json::from_slice(&line).map(Some).map_err(Into::into);
    }
    if bytes.len() > FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    Ok(None)
}

#[cfg(any(not(unix), test))]
enum ReadChunk {
    Data(Vec<u8>),
    Eof,
    Err(io::Error),
}

/// Non-blocking deadline-aware framed reader backed by a dedicated reader thread and bounded
/// channel. Used on Windows (where stdin cannot be `poll()`ed) and unit-tested cross-platform.
#[cfg(any(not(unix), test))]
struct ChannelInput {
    bytes: Vec<u8>,
    rx: std::sync::mpsc::Receiver<ReadChunk>,
}

#[cfg(any(not(unix), test))]
impl ChannelInput {
    fn from_receiver(rx: std::sync::mpsc::Receiver<ReadChunk>) -> Self {
        Self {
            bytes: Vec::new(),
            rx,
        }
    }

    fn from_reader<R: io::Read + Send + 'static>(mut reader: R) -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel(16);
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => {
                        let _ = tx.send(ReadChunk::Eof);
                        break;
                    }
                    Ok(n) => {
                        if tx.send(ReadChunk::Data(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        let _ = tx.send(ReadChunk::Err(e));
                        break;
                    }
                }
            }
        });
        Self::from_receiver(rx)
    }

    fn read(&mut self, until: Option<Instant>) -> io::Result<Option<Json>> {
        loop {
            if let Some(frame) = try_parse_buffered_frame(&mut self.bytes)? {
                return Ok(Some(frame));
            }
            let chunk = match until {
                Some(end) => {
                    let remaining = end.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Ok(None);
                    }
                    match self.rx.recv_timeout(remaining) {
                        Ok(chunk) => chunk,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return Ok(None),
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            return Err(io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "input closed",
                            ));
                        }
                    }
                }
                None => match self.rx.recv() {
                    Ok(chunk) => chunk,
                    Err(std::sync::mpsc::RecvError) => {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "input closed"));
                    }
                },
            };
            match chunk {
                ReadChunk::Data(data) => self.bytes.extend_from_slice(&data),
                ReadChunk::Eof => {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "input closed"));
                }
                ReadChunk::Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(unix)]
struct Input {
    bytes: Vec<u8>,
    #[cfg(test)]
    in_memory: bool,
}

#[cfg(unix)]
impl Input {
    fn stdin() -> Self {
        Self {
            bytes: Vec::new(),
            #[cfg(test)]
            in_memory: false,
        }
    }

    fn empty() -> Self {
        Self {
            bytes: Vec::new(),
            #[cfg(test)]
            in_memory: true,
        }
    }

    #[cfg(test)]
    fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            in_memory: true,
        }
    }

    fn read(&mut self, until: Option<Instant>) -> io::Result<Option<Json>> {
        loop {
            if let Some(frame) = try_parse_buffered_frame(&mut self.bytes)? {
                return Ok(Some(frame));
            }
            #[cfg(test)]
            if self.in_memory {
                if let Some(end) = until {
                    let remaining = end.saturating_duration_since(Instant::now());
                    if !remaining.is_zero() {
                        std::thread::sleep(remaining);
                    }
                    return Ok(None);
                }
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "input closed"));
            }
            if let Some(end) = until {
                let remaining = end.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Ok(None);
                }
                let timeout = remaining
                    .as_millis()
                    .saturating_add(1)
                    .min(i32::MAX as u128) as i32;
                let mut poll = libc::pollfd {
                    fd: 0,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let ready = unsafe { libc::poll(&mut poll, 1, timeout) };
                if ready == 0 {
                    return Ok(None);
                }
                if ready < 0 {
                    let e = io::Error::last_os_error();
                    if e.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(e);
                }
            }
            let mut buf = [0u8; 4096];
            let n = {
                let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 {
                    let e = io::Error::last_os_error();
                    if e.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(e);
                }
                n as usize
            };
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "input closed"));
            }
            self.bytes.extend_from_slice(&buf[..n]);
        }
    }
}

#[cfg(not(unix))]
struct Input {
    inner: ChannelInput,
    #[cfg(test)]
    _keep_tx: Option<std::sync::mpsc::SyncSender<ReadChunk>>,
}

#[cfg(not(unix))]
impl Input {
    fn stdin() -> Self {
        Self {
            inner: ChannelInput::from_reader(io::stdin()),
            #[cfg(test)]
            _keep_tx: None,
        }
    }

    fn empty() -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        // Outside tests no one sends: the reader sees a closed channel.
        #[cfg(not(test))]
        drop(tx);
        Self {
            inner: ChannelInput::from_receiver(rx),
            #[cfg(test)]
            _keep_tx: Some(tx),
        }
    }

    #[cfg(test)]
    fn from_bytes(bytes: Vec<u8>) -> Self {
        let mut input = Self::empty();
        input.inner.bytes = bytes;
        input
    }

    fn read(&mut self, until: Option<Instant>) -> io::Result<Option<Json>> {
        self.inner.read(until)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CellMode {
    Screen,
    Code,
}

impl CellMode {
    fn parse(v: Option<&Json>) -> Result<Self, &'static str> {
        match v {
            None => Ok(Self::Screen),
            Some(Json::String(s)) if s == "screen" => Ok(Self::Screen),
            Some(Json::String(s)) if s == "code" => Ok(Self::Code),
            _ => Err("invalid cell mode"),
        }
    }
}

#[derive(Clone)]
struct Limits {
    source: usize,
    heap: usize,
    stack: usize,
    calls: usize,
    pending: usize,
    args: usize,
    output: usize,
    console: usize,
    console_lines: usize,
    wall: u64,
}
const SCREEN_CALLS_PER_CELL_MAX: usize = 64;

impl Limits {
    fn parse(v: &Json, mode: CellMode) -> Result<Self, String> {
        let (max_calls, max_pending, max_output, max_console) = match mode {
            CellMode::Screen => (SCREEN_CALLS_PER_CELL_MAX as u64, 4u64, 65536u64, 16384u64),
            CellMode::Code => (
                CODE_CALLS_PER_CELL as u64,
                CODE_PENDING_CALLS as u64,
                CODE_RETURN_BYTES as u64,
                CODE_CONSOLE_BYTES as u64,
            ),
        };
        let mut out = match mode {
            CellMode::Screen => Self {
                source: 65536,
                heap: 16 * 1024 * 1024,
                stack: STACK_BYTES,
                calls: SCREEN_CALLS_PER_CELL_MAX,
                pending: 4,
                args: 65536,
                output: 65536,
                console: 16384,
                console_lines: 64,
                wall: 30000,
            },
            CellMode::Code => {
                let code = CodeCellLimits::default();
                Self {
                    source: code.source_bytes,
                    heap: code.heap_bytes,
                    stack: code.stack_bytes,
                    calls: code.calls_per_cell,
                    pending: code.pending_calls,
                    args: code.arg_bytes,
                    output: code.return_bytes,
                    console: code.console_bytes,
                    console_lines: code.console_lines,
                    wall: code.cell_wall_ms,
                }
            }
        };
        let map = v.as_object().ok_or("limits must be an object")?;
        for (key, value) in map {
            let max = match key.as_str() {
                "sourceBytes" => out.source as u64,
                "heapBytes" => out.heap as u64,
                "stackBytes" => out.stack as u64,
                "callsPerCell" => max_calls,
                "pendingCalls" => max_pending,
                "argBytes" => out.args as u64,
                "returnBytes" => max_output,
                "consoleBytes" => max_console,
                "cellWallMs" => out.wall,
                // These ceilings belong to host adapters; validate the request here too.
                "treeBytes" => 128 * 1024,
                "imageBytes" => 2 * 1024 * 1024,
                "journalEntries" => 64,
                "activeChildren" => 4,
                _ => return Err(format!("unknown limit {key}")),
            };
            let n = value
                .as_u64()
                .filter(|n| *n > 0 && *n <= max)
                .ok_or_else(|| format!("invalid limit {key}"))?;
            match key.as_str() {
                "sourceBytes" => out.source = n as usize,
                "heapBytes" => out.heap = n as usize,
                "stackBytes" => out.stack = n as usize,
                "callsPerCell" => out.calls = n as usize,
                "pendingCalls" => out.pending = n as usize,
                "argBytes" => out.args = n as usize,
                "returnBytes" => out.output = n as usize,
                "consoleBytes" => out.console = n as usize,
                "cellWallMs" => out.wall = n,
                "treeBytes" | "imageBytes" | "journalEntries" | "activeChildren" => {}
                _ => {}
            }
        }
        Ok(out)
    }
}
const MAX_SLEEP_MS: u64 = 30_000;
const MAX_PENDING_TIMERS: usize = 32;

struct Bridge {
    run: String,
    turn: String,
    cell: String,
    mode: CellMode,
    deadline_ms: u64,
    next_id: u64,
    count: usize,
    tool_counts: BTreeMap<String, usize>,
    task_count: usize,
    aborted: Rc<Cell<bool>>,
    limits: Limits,
    pending: BTreeMap<u64, Pending>,
    timers: BTreeMap<u64, Instant>,
    bindings: BTreeMap<u64, Json>,
    next_binding: u64,
    group: Option<Group>,
    output_failed: bool,
    last_host_error: Option<Json>,
    host_errors: Vec<Json>,
    host_error_bytes: usize,
    host_errors_truncated: bool,
    host_errors_may_have_landed: bool,
    journal: Vec<Json>,
    journal_bytes: usize,
    journal_truncated: bool,
    console: Vec<String>,
    console_bytes: usize,
    console_truncated: bool,
    notify_count: u32,
    notify_bytes: usize,
    notifications_truncated: bool,
}
struct Group {
    expected: Vec<(String, String, Option<u64>)>,
    index: usize,
    place: u64,
}
struct Pending {
    method: String,
    place: u64,
    binding: Option<u64>,
}
fn carries_target(value: &Json) -> bool {
    match value {
        Json::Object(map) => map.contains_key("targetRef") || map.values().any(carries_target),
        Json::Array(items) => items.iter().any(carries_target),
        _ => false,
    }
}
impl Bridge {
    fn pending_places(&self) -> usize {
        self.pending
            .values()
            .map(|p| p.place)
            .collect::<BTreeSet<_>>()
            .len()
    }

    fn arguments(
        &self,
        args: &str,
        binding: Option<u64>,
    ) -> Result<(Json, Option<Json>), &'static str> {
        if args.len() > self.limits.args {
            return Err("screen call limit exceeded");
        }
        let mut data: Json = serde_json::from_str(args).map_err(|_| "invalid screen arguments")?;
        if binding.is_none() && carries_target(&data) {
            return Err("missing screen binding");
        }
        let target = if let Some(key) = binding {
            let target = self
                .bindings
                .get(&key)
                .ok_or("invalid screen binding")?
                .clone();
            data.as_array_mut()
                .and_then(|a| a.first_mut())
                .and_then(Json::as_object_mut)
                .ok_or("invalid screen arguments")?
                .remove("targetRef");
            if carries_target(&data) {
                return Err("nested target reference");
            }
            data.as_array_mut()
                .and_then(|a| a.first_mut())
                .and_then(Json::as_object_mut)
                .ok_or("invalid screen arguments")?
                .insert("targetRef".into(), target.clone());
            Some(target)
        } else {
            None
        };
        if serde_json::to_vec(&data)
            .map_err(|_| "invalid screen arguments")?
            .len()
            > self.limits.args
        {
            return Err("screen call limit exceeded");
        }
        Ok((data, target))
    }

    fn record_journal(&mut self, call_id: u64, method: &str, ok: bool, error: Option<&Json>) {
        if self.journal.len() >= MAX_JOURNAL_ENTRIES {
            self.journal_truncated = true;
            return;
        }
        let mut entry = json!({
            "callId": call_id,
            "method": method,
            "ok": ok,
        });
        if let Some(err) = error {
            if let Some(code) = err.get("code").and_then(Json::as_str) {
                entry["errorCode"] = json!(code);
            }
            if host_error_may_have_landed(err) {
                entry["mayHaveLanded"] = json!(true);
            }
        }
        let size = serde_json::to_vec(&entry).map_or(usize::MAX, |bytes| bytes.len());
        if size <= MAX_JOURNAL_BYTES.saturating_sub(self.journal_bytes) {
            self.journal_bytes += size;
            self.journal.push(entry);
        } else {
            self.journal_truncated = true;
        }
    }

    fn reply_binding(&mut self, pending: &Pending, envelope: &Json) -> Option<u64> {
        let value = &envelope["v"];
        let reference = value.get("targetRef").unwrap_or(value);
        let id = reference.get("id")?.as_str()?;
        let generation = reference.get("generation")?.as_u64()?;
        if id.is_empty()
            || id.len() > 256
            || serde_json::to_vec(reference).ok()?.len() > MAX_BINDING_BYTES
        {
            return None;
        }
        if matches!(
            pending.method.as_str(),
            "select_tab" | "open_tab" | "bind_app" | "launch_app" | "phone_bind"
        ) {
            // Keys are passed as JS numbers and must remain exactly representable.
            if self.bindings.len() >= MAX_BINDINGS || self.next_binding >= (1u64 << 53) - 1 {
                return None;
            }
            self.next_binding += 1;
            let key = self.next_binding;
            self.bindings.insert(key, reference.clone());
            Some(key)
        } else if matches!(
            pending.method.as_str(),
            "observe" | "get_accessibility_tree" | "phone_observe"
        ) {
            let key = pending.binding?;
            let old = self.bindings.get_mut(&key)?;
            if old.get("id").and_then(Json::as_str) == Some(id)
                && ["kind", "environmentId", "runId", "turnId"]
                    .iter()
                    .all(|field| old.get(*field) == reference.get(*field))
                && old
                    .get("generation")
                    .and_then(Json::as_u64)
                    .is_some_and(|n| generation > n)
            {
                *old = reference.clone();
            }
            None
        } else {
            None
        }
    }
}
fn throw_json_error(ctx: &Ctx<'_>, payload: &str) -> rquickjs::Error {
    match rquickjs::String::from_str(ctx.clone(), payload) {
        Ok(s) => ctx.throw(s.into_value()),
        Err(err) => err,
    }
}

fn is_forbidden_goat_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 256 || path.trim() != path {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    lower == "wait"
        || lower.ends_with(".wait")
        || lower.ends_with("_wait")
        || matches!(
            lower.as_str(),
            "surface.call"
                | "goat_call"
                | "code.run"
                | "goat_run"
                | "screen.run"
                | "goat_screen_run"
        )
}

fn is_task_goat_path(path: &str) -> bool {
    matches!(
        path.to_ascii_lowercase().as_str(),
        "task.create" | "goat_task_create" | "thread.start" | "goat_thread_start"
    )
}

fn is_valid_kv_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= KV_MAX_KEY_BYTES && !key.bytes().any(|b| b <= 0x1f || b == 0x7f)
}

struct Engine {
    dispatch: Option<Persistent<Function<'static>>>,
    receipt: Option<Persistent<Function<'static>>>,
    reset_results: Option<Persistent<Function<'static>>>,
    read_results: Option<Persistent<Function<'static>>>,
    /// {plainCell, sloppyProbe, keptCell} from CELL_SCOPE, in the trusted context.
    scope: Option<Persistent<rquickjs::Object<'static>>>,
    bridge: Rc<RefCell<Bridge>>,
    aborted: Rc<Cell<bool>>,
    deadline: Rc<Cell<Option<Instant>>>,
    slice_deadline: Rc<Cell<Option<SyncSliceDeadline>>>,
    slice_tripped: Rc<Cell<bool>>,
    tracked: Rc<RefCell<Vec<Persistent<Value<'static>>>>>,
    overflow: Rc<Cell<bool>>,
    poisoned: bool,
    ctx: Option<Context>,
    trusted: Option<Context>,
    rt: Runtime,
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.rt.set_interrupt_handler(None);
        // Break the cross-realm references before releasing the two contexts.
        self.ctx.as_ref().unwrap().with(|ctx| {
            let _ = ctx.globals().remove("screen");
            let _ = ctx.globals().remove("sleep");
            let _ = ctx.globals().remove("console");
            let _ = ctx.globals().remove("goat");
        });
        self.tracked.borrow_mut().clear();
        self.dispatch.take();
        self.receipt.take();
        self.reset_results.take();
        self.read_results.take();
        self.scope.take();
        self.ctx.take();
        self.trusted.take();
        self.rt.run_gc();
    }
}
impl Engine {
    fn arm_sync_slice(&self, cell_end: Instant) {
        self.slice_deadline
            .set(Some(SyncSliceDeadline::arm(SYNC_CPU_SLICE, cell_end)));
    }

    fn disarm_sync_slice(&self) {
        self.slice_deadline.set(None);
    }

    fn new(next_id: u64) -> rquickjs::Result<Self> {
        let rt = Runtime::new()?;
        rt.set_memory_limit(16 * 1024 * 1024);
        rt.set_max_stack_size(STACK_BYTES);
        let aborted = Rc::new(Cell::new(false));
        let deadline = Rc::new(Cell::new(None::<Instant>));
        let slice_deadline = Rc::new(Cell::new(None::<SyncSliceDeadline>));
        let slice_tripped = Rc::new(Cell::new(false));
        let ab = aborted.clone();
        let d = deadline.clone();
        let sd = slice_deadline.clone();
        let st = slice_tripped.clone();
        rt.set_interrupt_handler(Some(Box::new(move || {
            if ab.get() {
                return true;
            }
            let now = Instant::now();
            if d.get().is_some_and(|t| now >= t) {
                return true;
            }
            if sd.get().is_some_and(|slice| slice.is_expired(now)) {
                st.set(true);
                return true;
            }
            false
        })));
        let tracked = Rc::new(RefCell::new(Vec::new()));
        let tr = tracked.clone();
        let overflow = Rc::new(Cell::new(false));
        let ov = overflow.clone();
        rt.set_promise_hook(Some(Box::new(move |ctx, k, v, _| {
            if k == PromiseHookType::Init {
                let mut p = tr.borrow_mut();
                if p.len() < 8192 {
                    p.push(Persistent::save(&ctx, v));
                } else {
                    ov.set(true);
                }
            }
        })));
        let ctx = Context::full(&rt)?;
        let trusted = Context::full(&rt)?;
        let (guest_object, guest_array, guest_state, guest_promise, guest_error) =
            ctx.with(|ctx| -> rquickjs::Result<_> {
                strip_dangerous_globals(&ctx)?;
                let object: rquickjs::Object = ctx.globals().get("Object")?;
                let array: rquickjs::Object = ctx.globals().get("Array")?;
                let object: Value = object.get("prototype")?;
                let array: Value = array.get("prototype")?;
                let state: Value = ctx.eval("({})")?;
                let promise: Value = ctx.globals().get("Promise")?;
                let error: Value = ctx.globals().get("Error")?;
                Ok((
                    Persistent::save(&ctx, object),
                    Persistent::save(&ctx, array),
                    Persistent::save(&ctx, state),
                    Persistent::save(&ctx, promise),
                    Persistent::save(&ctx, error),
                ))
            })?;
        let bridge = Rc::new(RefCell::new(Bridge {
            run: String::new(),
            turn: String::new(),
            cell: String::new(),
            mode: CellMode::Screen,
            deadline_ms: 0,
            next_id,
            count: 0,
            tool_counts: BTreeMap::new(),
            task_count: 0,
            aborted: aborted.clone(),
            limits: Limits::parse(&json!({}), CellMode::Screen).unwrap(),
            pending: BTreeMap::new(),
            timers: BTreeMap::new(),
            bindings: BTreeMap::new(),
            next_binding: 0,
            group: None,
            output_failed: false,
            last_host_error: None,
            host_errors: Vec::new(),
            host_error_bytes: 0,
            host_errors_truncated: false,
            host_errors_may_have_landed: false,
            journal: Vec::new(),
            journal_bytes: 0,
            journal_truncated: false,
            console: vec![],
            console_bytes: 0,
            console_truncated: false,
            notify_count: 0,
            notify_bytes: 0,
            notifications_truncated: false,
        }));
        let (dispatch, receipt, reset_results, read_results, screen, sleep_fn, console, goat, scope) = trusted.with(|ctx| -> rquickjs::Result<_> {
            strip_dangerous_globals(&ctx)?;
            let b=bridge.clone();
            let host=Function::new(ctx.clone(), move |ctx: Ctx<'_>, method:String, args:Option<String>, binding:Option<u64>| {
                let args=args.unwrap_or_else(||"null".into());
                let mut b=b.borrow_mut();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","message":"Cell aborted by host.","effectStarted":false}"#));
                }
                let grouped = b.group.as_ref().is_some_and(|g| g.expected.get(g.index).is_some_and(|(m,a,k)| m == &method && a == &args && *k == binding));
                if b.group.is_some() && !grouped { b.group = None; return Err(Exception::throw_message(&ctx,"invalid admitted batch")); }
                if b.count>=b.limits.calls || (!grouped && b.pending_places()>=b.limits.pending) || args.len()>b.limits.args { return Err(throw_json_error(&ctx, r#"{"code":"call_limit","message":"The screen cell call limit was reached.","effectStarted":false}"#)); }
                let (data,target)=b.arguments(&args,binding).map_err(|e| Exception::throw_message(&ctx,e))?;
                b.next_id+=1; b.count+=1; let id=b.next_id;
                let mut frame=json!({"t":"call","runId":b.run,"turnId":b.turn,"cellId":b.cell,"callId":id,"method":method,"args":data,"deadlineMs":b.deadline_ms});
                if let Some(target)=target { frame["targetRef"]=target; }
                if send(&frame).is_err() { b.output_failed = true; return Err(Exception::throw_message(&ctx,"host output failed")); }
                let place = if let Some(g) = b.group.as_mut() { g.index += 1; g.place } else { id };
                if b.group.as_ref().is_some_and(|g| g.index == g.expected.len()) { b.group = None; }
                b.pending.insert(id,Pending { method, place, binding });
                Ok(id)
            })?;
            let b=bridge.clone();
            let goat_host=Function::new(ctx.clone(), move |ctx: Ctx<'_>, method:String, path:String, args:Option<String>, parallel:bool, call_line:Option<u32>| {
                let mut b=b.borrow_mut();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","reason":"aborted","message":"Cell aborted by host.","retryable":false,"effectStarted":false}"#));
                }
                let is_kv = matches!(method.as_str(), "goat.store" | "goat.load" | "goat.delete");
                if is_kv {
                    if path != method {
                        return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Invalid goat KV call target.","retryable":false,"effectStarted":false}"#));
                    }
                } else if !matches!(method.as_str(), "goat.call" | "goat.describe" | "goat.task") || is_forbidden_goat_path(&path) {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Invalid goat call target.","retryable":false,"effectStarted":false}"#));
                }
                let args=args.unwrap_or_else(||"[{}]".into());
                if b.count>=b.limits.calls || b.pending_places()>=b.limits.pending || args.len()>b.limits.args {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"call_limit","message":"The code cell call limit was reached.","retryable":false,"effectStarted":false}"#));
                }
                if !is_kv && b.tool_counts.get(&path).copied().unwrap_or(0) >= MAX_GOAT_CALLS_PER_TOOL {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"tool_call_limit","message":"Per-tool call limit (16) reached for this cell.","retryable":false,"effectStarted":false}"#));
                }
                let is_task = !is_kv && (method == "goat.task" || is_task_goat_path(&path));
                let data: Json = serde_json::from_str(&args)
                    .map_err(|_| throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Invalid goat arguments.","retryable":false,"effectStarted":false}"#))?;
                let Some(arg_obj) = data
                    .as_array()
                    .filter(|arr| arr.len() == 1)
                    .and_then(|arr| arr[0].as_object())
                else {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Goat arguments must be a single object.","retryable":false,"effectStarted":false}"#));
                };
                if is_kv {
                    let Some(key) = arg_obj.get("key").and_then(Json::as_str) else {
                        return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"KV key must be a non-empty string up to 128 UTF-8 bytes without control characters.","retryable":false,"effectStarted":false}"#));
                    };
                    if !is_valid_kv_key(key) {
                        return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"KV key must be a non-empty string up to 128 UTF-8 bytes without control characters.","retryable":false,"effectStarted":false}"#));
                    }
                    if method == "goat.store" {
                        let Some(val) = arg_obj.get("value") else {
                            return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"goat.store requires a JSON value.","retryable":false,"effectStarted":false}"#));
                        };
                        if serde_json::to_vec(val).map(|v| v.len()).unwrap_or(usize::MAX) > KV_MAX_VALUE_BYTES {
                            return Err(throw_json_error(&ctx, r#"{"code":"kv_limit","reason":"kv_value_too_large","message":"goat.store value exceeds 16 KiB limit.","retryable":false,"effectStarted":false}"#));
                        }
                    }
                }
                if is_task
                    && arg_obj
                        .get("mode")
                        .and_then(Json::as_str)
                        .is_some_and(|m| m.trim().eq_ignore_ascii_case("wait"))
                {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"wait_forbidden","message":"Wait mode is forbidden in code cells; use async mode and let GOAT wake you.","retryable":false,"effectStarted":false}"#));
                }
                if is_task && b.task_count >= MAX_GOAT_TASKS_PER_CELL {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"task_call_limit","message":"Per-cell task creation limit (4) reached.","retryable":false,"effectStarted":false}"#));
                }
                if serde_json::to_vec(&data).map(|v| v.len()).unwrap_or(usize::MAX) > b.limits.args {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"call_limit","message":"The code cell argument limit was reached.","retryable":false,"effectStarted":false}"#));
                }
                b.next_id += 1;
                b.count += 1;
                if !is_kv {
                    *b.tool_counts.entry(path.clone()).or_insert(0) += 1;
                }
                if is_task {
                    b.task_count += 1;
                }
                let id = b.next_id;
                let mut frame = json!({
                    "t": "call",
                    "runId": b.run,
                    "turnId": b.turn,
                    "cellId": b.cell,
                    "callId": id,
                    "method": method,
                    "path": path,
                    "args": data,
                    "deadlineMs": b.deadline_ms
                });
                if parallel {
                    frame["parallel"] = json!(true);
                }
                if let Some(line) = call_line.filter(|&l| l > 0) {
                    frame["callLine"] = json!(line);
                }
                if send(&frame).is_err() {
                    b.output_failed = true;
                    return Err(Exception::throw_message(&ctx, "host output failed"));
                }
                b.pending.insert(id, Pending { method, place: id, binding: None });
                Ok(id)
            })?;
            let b=bridge.clone();
            let goat_notify=Function::new(ctx.clone(), move |ctx: Ctx<'_>, message: String| {
                let mut b=b.borrow_mut();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","reason":"aborted","message":"Cell aborted by host.","retryable":false,"effectStarted":false}"#));
                }
                if b.mode != CellMode::Code {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"code_mode_only","message":"goat.notify is only available in Code Mode cells.","retryable":false,"effectStarted":false}"#));
                }
                // Never truncate before host redaction: drop oversized messages intact so a
                // secret crossing the 1024-byte display boundary can never be split and leaked.
                if message.len() > MAX_NOTIFY_WIRE_BYTES
                    || b.notify_count >= MAX_NOTIFY_PER_CELL
                    || message.len() > MAX_NOTIFY_WIRE_TOTAL_BYTES.saturating_sub(b.notify_bytes)
                {
                    b.notifications_truncated = true;
                    return Ok(());
                }
                b.notify_count += 1;
                b.notify_bytes += message.len();
                let frame = json!({
                    "t": "notify",
                    "runId": b.run,
                    "turnId": b.turn,
                    "cellId": b.cell,
                    "seq": b.notify_count,
                    "message": message,
                });
                if send(&frame).is_err() {
                    b.output_failed = true;
                    return Err(Exception::throw_message(&ctx, "host output failed"));
                }
                Ok(())
            })?;
            let b=bridge.clone();
            let goat_can_batch=Function::new(ctx.clone(), move |ctx: Ctx<'_>, paths: Vec<String>, arg_lens: Vec<usize>| -> rquickjs::Result<()> {
                let b=b.borrow();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","reason":"aborted","message":"Cell aborted by host.","retryable":false,"effectStarted":false}"#));
                }
                if paths.len() != arg_lens.len() || paths.len() > CODE_PARALLEL_MAX {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Invalid goat.parallel batch.","retryable":false,"effectStarted":false}"#));
                }
                if b.count.saturating_add(paths.len()) > b.limits.calls
                    || b.pending_places().saturating_add(paths.len()) > b.limits.pending
                {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"call_limit","message":"The code cell call limit was reached.","retryable":false,"effectStarted":false}"#));
                }
                let mut batch_tool_counts: BTreeMap<&str, usize> = BTreeMap::new();
                let mut batch_tasks: usize = 0;
                for (path, arg_len) in paths.iter().zip(arg_lens.iter().copied()) {
                    if is_forbidden_goat_path(path) {
                        return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Invalid goat call target.","retryable":false,"effectStarted":false}"#));
                    }
                    if arg_len > b.limits.args {
                        return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"call_limit","message":"The code cell argument limit was reached.","retryable":false,"effectStarted":false}"#));
                    }
                    let existing = b.tool_counts.get(path.as_str()).copied().unwrap_or(0);
                    let added = batch_tool_counts.entry(path.as_str()).or_insert(0);
                    *added += 1;
                    if existing.saturating_add(*added) > MAX_GOAT_CALLS_PER_TOOL {
                        return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"tool_call_limit","message":"Per-tool call limit (16) reached for this cell.","retryable":false,"effectStarted":false}"#));
                    }
                    if is_task_goat_path(path) {
                        batch_tasks += 1;
                        if b.task_count.saturating_add(batch_tasks) > MAX_GOAT_TASKS_PER_CELL {
                            return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"task_call_limit","message":"Per-cell task creation limit (4) reached.","retryable":false,"effectStarted":false}"#));
                        }
                    }
                }
                Ok(())
            })?;
            let b=bridge.clone(); let log=Function::new(ctx.clone(), move |line:String| { let mut b=b.borrow_mut(); if b.console.len()>=b.limits.console_lines || line.len()>b.limits.console.saturating_sub(b.console_bytes) { b.console_truncated=true; } else { b.console_bytes+=line.len(); b.console.push(line); } })?;
            let b=bridge.clone();
            let group=Function::new(ctx.clone(), move |raw:String, binding:Option<u64>| {
                let Ok(Json::Array(entries))=serde_json::from_str::<Json>(&raw) else { return false; };
                let mut b=b.borrow_mut();
                if b.aborted.get() { return false; }
                if entries.len() < 2 || entries.len() > 16 || entries.len() > b.limits.calls.saturating_sub(b.count) || b.pending_places() >= b.limits.pending || b.group.is_some() { return false; }
                let mut expected = Vec::with_capacity(entries.len());
                for entry in entries {
                    let Some(pair) = entry.as_array().filter(|p| p.len() == 2) else { return false; };
                    let (Some(method),Some(args)) = (pair[0].as_str(),pair[1].as_str()) else { return false; };
                    if b.arguments(args,binding).is_err() { return false; }
                    expected.push((method.to_owned(),args.to_owned(),binding));
                }
                let place = b.next_id + 1;
                b.group = Some(Group { expected, index: 0, place });
                true
            })?;
            let bytes = Function::new(ctx.clone(), |text: String| text.len())?;
            let b=bridge.clone();
            let input_fits = Function::new(ctx.clone(), move |args: String| {
                let b = b.borrow();
                args.len() <= b.limits.args && b.limits.calls.saturating_sub(b.count) >= 2
            })?;
            let b=bridge.clone();
            let d_sleep=deadline.clone();
            let native_sleep=Function::new(ctx.clone(), move |ctx: Ctx<'_>, ms: f64| -> rquickjs::Result<u64> {
                let mut b=b.borrow_mut();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","reason":"aborted","message":"Cell aborted by host.","retryable":false,"effectStarted":false}"#));
                }
                if !ms.is_finite() || ms < 0.0 {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"sleep(ms) requires a finite non-negative number of milliseconds; nothing was sent.","retryable":false,"effectStarted":false}"#));
                }
                if b.timers.len() >= MAX_PENDING_TIMERS {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"timer_limit","message":"Too many concurrent sleep timers in one cell.","retryable":false,"effectStarted":false}"#));
                }
                let now = Instant::now();
                let requested_ms = (ms.ceil() as u64).min(MAX_SLEEP_MS);
                let wake_at = match d_sleep.get() {
                    Some(cell_end) => {
                        let remaining = cell_end.saturating_duration_since(now);
                        let cap = remaining.saturating_sub(Duration::from_millis(50));
                        now + Duration::from_millis(requested_ms).min(cap)
                    }
                    None => now + Duration::from_millis(requested_ms),
                };
                b.next_id += 1;
                let id = b.next_id;
                b.timers.insert(id, wake_at);
                Ok(id)
            })?;
            let guest = Array::new(ctx.clone())?; guest.set(0, guest_object.restore(&ctx)?)?; guest.set(1, guest_array.restore(&ctx)?)?; guest.set(2, guest_state.restore(&ctx)?)?; guest.set(3, guest_promise.restore(&ctx)?)?; guest.set(4, guest_error.restore(&ctx)?)?;
            let native_fns = Array::new(ctx.clone())?; native_fns.set(0, host)?; native_fns.set(1, goat_host)?; native_fns.set(2, goat_can_batch)?; native_fns.set(3, goat_notify)?; native_fns.set(4, native_sleep)?;
            let install:Function=ctx.eval(format!("(__natives,__log,__hostGroup,__platform,__bytes,__guest,__inputFits) => {{ const __native = __natives[0], __goatNative = __natives[1], __goatCanBatch = __natives[2], __goatNotify = __natives[3], __nativeSleep = __natives[4]; const __guestObjectPrototype = __guest[0], __guestArrayPrototype = __guest[1], __guestState = __guest[2], __guestPromise = __guest[3], __guestError = __guest[4]; const pending = new Map(); const receipts = new WeakMap(); const partials = new WeakMap(); const __rememberPartial = Function.prototype.call.bind(WeakMap.prototype.set, partials); const __readPartial = Function.prototype.call.bind(WeakMap.prototype.get, partials); const __rememberReceipt = Function.prototype.call.bind(WeakMap.prototype.set, receipts); const __readReceipt = Function.prototype.call.bind(WeakMap.prototype.get, receipts); const __host = (method,args,key) => {{ const id=__native(method,args,key); return new Promise((resolve,reject)=>pending.set(id,[resolve,reject])); }}; const __goatHost = (method,path,args,parallel,callLine) => {{ const id=__goatNative(method,path,args,parallel,callLine); return new Promise((resolve,reject)=>pending.set(id,[resolve,reject])); }}; const __sleep = (ms) => {{ if (typeof ms !== 'number' || !Number.isFinite(ms) || ms < 0) throw new ScreenError('invalid_argument', 'sleep(ms) requires a finite non-negative number of milliseconds; nothing was sent.', true); const id=__nativeSleep(ms); return new Promise((resolve,reject)=>pending.set(id,[() => resolve(undefined),reject])); }}; {NOTES}\n{PRELUDE}\n{GOAT_PRELUDE}\n return [(id,ok,payload,bindingKey) => {{ const pair=pending.get(id); if(pair) {{ pending.delete(id); if (ok) pair[0]({{payload,bindingKey,callId:id}}); else pair[1]({{payload,callId:id}}); }} }}, (error) => {{ const partial = __readPartial(error); return partial === undefined ? __readReceipt(error) : 'partial:' + partial; }}, () => {{ __screenResults.length = 0; }}, () => {{ try {{ return __screenResults.length ? __jsonStringify(__screenResults) : ''; }} catch (_) {{ return ''; }} }}]; }}"))?; let platform = if cfg!(target_os = "macos") { "darwin" } else { std::env::consts::OS }; let functions: Array=install.call((native_fns,log,group,platform,bytes,guest,input_fits))?; let dispatch: Function=functions.get(0)?; let receipt: Function=functions.get(1)?; let reset_results: Function=functions.get(2)?; let read_results: Function=functions.get(3)?;
            let screen: Value = ctx.globals().get("screen")?;
            let sleep_fn: Value = ctx.globals().get("sleep")?;
            let console: Value = ctx.globals().get("console")?;
            let goat: Value = ctx.globals().get("goat")?;
            let scope: rquickjs::Object = ctx.eval(CELL_SCOPE)?;
            ctx.eval::<(), _>(include_str!("freeze_intrinsics.js"))?;
            Ok((Persistent::save(&ctx,dispatch), Persistent::save(&ctx,receipt), Persistent::save(&ctx,reset_results), Persistent::save(&ctx,read_results), Persistent::save(&ctx,screen), Persistent::save(&ctx,sleep_fn), Persistent::save(&ctx,console), Persistent::save(&ctx,goat), Persistent::save(&ctx,scope)))
        })?;
        ctx.with(|ctx| -> rquickjs::Result<()> {
            ctx.globals().set("screen", screen.restore(&ctx)?)?;
            ctx.globals().set("sleep", sleep_fn.restore(&ctx)?)?;
            ctx.globals().set("console", console.restore(&ctx)?)?;
            ctx.globals().set("goat", goat.restore(&ctx)?)?;
            // After screen, sleep, console and goat, so all count as the runtime's own names.
            ctx.eval::<(), _>(KEEP_DECLARATIONS)?;
            Ok(())
        })?;
        Ok(Self {
            ctx: Some(ctx),
            trusted: Some(trusted),
            rt,
            bridge,
            aborted,
            deadline,
            slice_deadline,
            slice_tripped,
            tracked,
            overflow,
            dispatch: Some(dispatch),
            receipt: Some(receipt),
            reset_results: Some(reset_results),
            read_results: Some(read_results),
            scope: Some(scope),
            poisoned: false,
        })
    }
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}
fn failure(cell: &str, status: &str, message: &str) -> Json {
    json!({"t":"result","cellId":cell,"status":status,"error":{"name":"Error","message":message},"unawaitedCallIds":[],"console":[],"consoleTruncated":false,"valueTruncated":false})
}

fn deadline_message(end: Instant, slice_tripped: &Cell<bool>) -> Option<&'static str> {
    if expired(end) {
        Some("Cell deadline exceeded.")
    } else if slice_tripped.get() {
        Some("Synchronous CPU slice exceeded.")
    } else {
        None
    }
}

fn read_property_string(ctx: &Ctx<'_>, object: &rquickjs::Object<'_>, key: &str) -> Option<String> {
    match object.get::<_, String>(key) {
        Ok(value) => Some(value),
        Err(error) => {
            if matches!(error, rquickjs::Error::Exception) {
                let _ = ctx.catch();
            }
            None
        }
    }
}

fn js_error(
    ctx: &Ctx<'_>,
    err: rquickjs::Error,
    end: Instant,
    slice_tripped: &Cell<bool>,
    receipt: &Persistent<Function<'static>>,
) -> (&'static str, String, Option<(Json, bool)>) {
    let thrown = if matches!(err, rquickjs::Error::Exception) {
        Some(ctx.catch())
    } else {
        None
    };
    if let Some(message) = deadline_message(end, slice_tripped) {
        return ("deadline", message.into(), None);
    }
    if matches!(err, rquickjs::Error::Allocation) {
        return (
            "resource_exhausted",
            "QuickJS allocation failed.".into(),
            None,
        );
    }
    let mut name = String::new();
    let mut candidate = None;
    let message = if let Some(v) = thrown {
        candidate = receipt
            .clone()
            .restore(ctx)
            .ok()
            .and_then(|get| match get.call::<_, Option<String>>((v.clone(),)) {
                Ok(found) => found,
                Err(error) => {
                    if matches!(error, rquickjs::Error::Exception) {
                        let _ = ctx.catch();
                    }
                    None
                }
            })
            .filter(|s| s.len() <= 65536)
            .and_then(|s| {
                let (partial, data) = s
                    .strip_prefix("partial:")
                    .map_or((false, s.as_str()), |data| (true, data));
                serde_json::from_str(data)
                    .ok()
                    .map(|value| (value, partial))
            });
        if let Some(message) = deadline_message(end, slice_tripped) {
            return ("deadline", message.into(), None);
        }
        name = v
            .as_object()
            .and_then(|o| read_property_string(ctx, o, "name"))
            .unwrap_or_default();
        if let Some(message) = deadline_message(end, slice_tripped) {
            return ("deadline", message.into(), None);
        }
        v.as_object()
            .and_then(|o| read_property_string(ctx, o, "message"))
            .or_else(|| v.as_string().and_then(|s| s.to_string().ok()))
            .unwrap_or_else(|| "Guest exception".into())
    } else {
        err.to_string()
    };
    if let Some(message) = deadline_message(end, slice_tripped) {
        return ("deadline", message.into(), None);
    }
    let status = if (name == "InternalError"
        && (message.contains("out of memory") || message.contains("stack overflow")))
        || (name == "RangeError" && message == "Maximum call stack size exceeded")
    {
        "resource_exhausted"
    } else {
        "failed"
    };
    (status, message.chars().take(1024).collect(), candidate)
}
fn expired(end: Instant) -> bool {
    Instant::now() >= end
}

fn valid_id(value: &Json) -> bool {
    value
        .as_str()
        .is_some_and(|id| !id.is_empty() && id.len() <= 256)
}

fn host_error_may_have_landed(error: &Json) -> bool {
    if !error["code"].is_string() || error["effectStarted"] != false {
        return true;
    }
    match error.get("safety") {
        None => false,
        Some(Json::Object(safety)) => {
            !matches!(safety.get("possibleCommit"), None | Some(Json::Bool(false)))
        }
        Some(_) => true,
    }
}

fn cell_deadline(
    absolute_ms: u64,
    wall_ms: u64,
    rebuild: impl FnOnce() -> io::Result<()>,
    mut clock: impl FnMut() -> (u64, Instant),
) -> io::Result<Option<Instant>> {
    if clock().0 >= absolute_ms {
        return Ok(None);
    }
    rebuild()?;
    let (now, instant) = clock();
    let remaining = absolute_ms.saturating_sub(now).min(wall_ms);
    Ok((remaining > 0).then(|| instant + Duration::from_millis(remaining)))
}

/// A cell's sources from the lifted v1 scope: the kept form (with its saver) and the plain
/// async function it falls back to, as v1 ScreenRunChild.ts startCell builds them.
struct CellSources {
    kept: String,
    plain: String,
}

fn cell_sources(engine: &Engine, source: &str, id: &str) -> Option<CellSources> {
    let suffix: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
    let call = |name: &str, args: (String, Option<(String, bool)>)| -> Option<String> {
        engine.trusted.as_ref()?.with(|ctx| {
            let scope = engine.scope.as_ref()?.clone().restore(&ctx).ok()?;
            let function: Function = scope.get(name).ok()?;
            let text: rquickjs::Result<String> = match args.1 {
                None => function.call((args.0,)),
                Some((suffix, strict)) => function.call((args.0, suffix, strict)),
            };
            text.map_err(|_| {
                let _ = ctx.catch();
            })
            .ok()
        })
    };
    let probe = call("sloppyProbe", (source.to_owned(), None))?;
    // Only a sloppy body compiles with a with statement appended (v1 compiles the probe).
    let strict = engine.ctx.as_ref()?.with(|ctx| {
        let compiled = ctx.eval_with_options::<Value, _>(probe, sloppy()).is_ok();
        if !compiled {
            let _ = ctx.catch();
        }
        !compiled
    });
    Some(CellSources {
        kept: call("keptCell", (source.to_owned(), Some((suffix, strict))))?,
        plain: call("plainCell", (source.to_owned(), None))?,
    })
}

/// Cells compile sloppy, as v1's quickjs-emscripten evalCode does (rquickjs forces strict by
/// default); a cell may still opt in with 'use strict', which the probe detects.
fn sloppy() -> rquickjs::context::EvalOptions {
    let mut options = rquickjs::context::EvalOptions::default();
    options.strict = false;
    options
}

/// Runs the saver that publishes the cell's top-level bindings, after the cell's own outcome is
/// read (v1 ScreenRunChild.ts: "Saving publishes the cell's bindings as globals, so it waits until
/// the cell's own result and error are read"). A pending exception from `outcome` is taken first
/// and thrown again afterwards, so the saver (whose reads may meet an uninitialized binding)
/// cannot clear it; the saver's own failure is cleared and dropped.
fn save_after<'js, T>(
    ctx: &rquickjs::Ctx<'js>,
    saver: Option<Function<'js>>,
    outcome: rquickjs::Result<T>,
) -> rquickjs::Result<T> {
    let Some(save) = saver else {
        return outcome;
    };
    let thrown = matches!(outcome, Err(rquickjs::Error::Exception)).then(|| ctx.catch());
    if save.call::<_, ()>(()).is_err() {
        let _ = ctx.catch();
    }
    match thrown {
        Some(thrown) => Err(ctx.throw(thrown)),
        None => outcome,
    }
}

/// Starts the cell: the kept form when it compiles (its run, and the saver for its bindings),
/// else the cell as written, keeping nothing (v1 startCell). The plain form is only a fallback for
/// a kept form that does not compile; once the kept form evaluated, nothing runs a second time.
fn start_cell<'js>(
    ctx: &rquickjs::Ctx<'js>,
    cell: &CellSources,
) -> rquickjs::Result<(rquickjs::Promise<'js>, Option<Function<'js>>)> {
    match ctx.eval_with_options::<Value, _>(cell.kept.as_str(), sloppy()) {
        Ok(pair) => {
            let Some(pair) = pair.into_array() else {
                return Err(rquickjs::Error::new_from_js("value", "cell"));
            };
            let run: Function = pair.get(0)?;
            let save: Function = pair.get(1)?;
            match run.call::<_, rquickjs::Promise>(()) {
                Ok(promise) => Ok((promise, Some(save))),
                // Thrown before its first await: keep what it declared, then fail as thrown.
                Err(error) => save_after(ctx, Some(save), Err(error)),
            }
        }
        Err(rquickjs::Error::Exception) => {
            let thrown = ctx.catch();
            let syntax = thrown
                .as_object()
                .and_then(|error| {
                    error
                        .get::<_, Option<rquickjs::String>>("name")
                        .ok()
                        .flatten()
                })
                .and_then(|name| name.to_string().ok())
                .is_some_and(|name| name == "SyntaxError");
            if !syntax {
                return Err(ctx.throw(thrown));
            }
            let function: Function = ctx.eval_with_options(cell.plain.as_str(), sloppy())?;
            Ok((function.call(())?, None))
        }
        Err(error) => Err(error),
    }
}

fn reset_partial_results(engine: &Engine) {
    if let (Some(trusted), Some(reset_fn)) =
        (engine.trusted.as_ref(), engine.reset_results.as_ref())
    {
        trusted.with(|ctx| {
            if let Ok(func) = reset_fn.clone().restore(&ctx)
                && let Err(err) = func.call::<_, ()>(())
                && matches!(err, rquickjs::Error::Exception)
            {
                let _ = ctx.catch();
            }
        });
    }
}

fn read_partial_results(engine: &Engine) -> Option<Vec<Json>> {
    let read_fn = engine.read_results.as_ref()?;
    let raw = engine.trusted.as_ref()?.with(|ctx| {
        let func = read_fn.clone().restore(&ctx).ok()?;
        match func.call::<_, String>(()) {
            Ok(text) => Some(text),
            Err(err) => {
                if matches!(err, rquickjs::Error::Exception) {
                    let _ = ctx.catch();
                }
                None
            }
        }
    })?;
    if raw.is_empty() {
        return None;
    }
    let items: Vec<Json> = serde_json::from_str(&raw).ok()?;
    if items.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    let mut bytes = 2usize; // `[]`
    for item in items {
        let item_bytes = serde_json::to_vec(&item).map_or(usize::MAX, |v| v.len());
        let comma = usize::from(!out.is_empty());
        if bytes.saturating_add(comma).saturating_add(item_bytes) > MAX_PARTIAL_BYTES {
            break;
        }
        bytes += comma + item_bytes;
        out.push(item);
    }
    (!out.is_empty()).then_some(out)
}

fn evaluate(
    engine: &mut Engine,
    input: &mut Input,
    frame: &Json,
    limits: Limits,
    end: Instant,
) -> Json {
    let id = frame["cellId"].as_str().unwrap_or("");
    let source = frame["code"].as_str().unwrap_or("");
    if engine.poisoned {
        let mut out = failure(id, "failed", "Reset is required before another cell.");
        out["poisoned"] = json!(true);
        return out;
    }
    if source.len() > limits.source {
        return failure(id, "failed", "Source limit exceeded.");
    }
    if expired(end) {
        return failure(id, "deadline", "Cell deadline expired before execution.");
    }
    reset_partial_results(engine);
    engine.rt.set_memory_limit(limits.heap);
    engine.rt.set_max_stack_size(limits.stack);
    engine.deadline.set(Some(end));
    engine.slice_tripped.set(false);
    engine.arm_sync_slice(end);
    OUTPUT_DEADLINE.with(|deadline| deadline.set(Some(end)));
    engine.tracked.borrow_mut().clear();
    engine.overflow.set(false);
    {
        let mut b = engine.bridge.borrow_mut();
        b.run = frame["runId"].as_str().unwrap_or("").into();
        b.turn = frame["turnId"].as_str().unwrap_or("").into();
        b.cell = id.into();
        b.mode = CellMode::parse(frame.get("mode")).unwrap_or(CellMode::Screen);
        b.deadline_ms = frame["deadlineMs"]
            .as_u64()
            .unwrap_or(0)
            .min(now_ms().saturating_add(limits.wall));
        b.count = 0;
        b.tool_counts.clear();
        b.task_count = 0;
        b.group = None;
        b.last_host_error = None;
        b.host_errors.clear();
        b.host_error_bytes = 0;
        b.host_errors_truncated = false;
        b.host_errors_may_have_landed = false;
        b.journal.clear();
        b.journal_bytes = 0;
        b.journal_truncated = false;
        b.limits = limits.clone();
        b.console.clear();
        b.console_bytes = 0;
        b.console_truncated = false;
        b.notify_count = 0;
        b.notify_bytes = 0;
        b.notifications_truncated = false;
        b.timers.clear();
    }
    // GOAT v1 runs every cell as an async function body (ScreenCellScope.ts plainCell, called by
    // ScreenRunChild.ts startCell @ 916b5ccc1b2): return gives the cell's value, await works, and
    // the cell's top-level declarations are kept for later cells (keptCell + __screenKeep).
    let Some(cell) = cell_sources(engine, source, id) else {
        let exceeded = deadline_message(end, &engine.slice_tripped);
        engine.deadline.set(None);
        engine.disarm_sync_slice();
        engine.slice_tripped.set(false);
        OUTPUT_DEADLINE.with(|deadline| deadline.set(None));
        if let Some(message) = exceeded {
            return failure(id, "deadline", message);
        }
        return failure(id, "failed", "The cell could not be prepared.");
    };
    engine.arm_sync_slice(end);
    let mut thrown_receipt = None;
    let mut aborted_info: Option<(String, Option<u64>)> = None;
    let mut result = engine.ctx.as_ref().unwrap().with(|ctx| {
        let mut work = || -> rquickjs::Result<Option<Json>> {
            let (mut promise, mut saver) = start_cell(&ctx, &cell)?;
            loop {
                ctx.drain_jobs().map_err(|e| match e.into_value(&ctx) {
                    Ok(v) => ctx.throw(v),
                    Err(e) => e,
                })?;
                if let Some(settled) = promise.result::<Value>() {
                    // The cell settled (returned or threw): read its error or dump its value
                    // first, then keep its top-level bindings, as v1 does; a cell ended by its
                    // deadline or a reset keeps nothing.
                    let value = match settled {
                        Ok(value) => value,
                        Err(error) => {
                            if deadline_message(end, &engine.slice_tripped).is_some() {
                                return Err(error);
                            }
                            return save_after(&ctx, saver.take(), Err(error));
                        }
                    };
                    if let Some(p) = value.as_promise() {
                        promise = p.clone();
                        continue;
                    }
                    let dumped = (|| {
                        ctx.drain_jobs().map_err(|e| match e.into_value(&ctx) {
                            Ok(v) => ctx.throw(v),
                            Err(e) => e,
                        })?;
                        let Some(output) = ctx.json_stringify(value)? else {
                            return Ok(None);
                        };
                        ctx.drain_jobs().map_err(|e| match e.into_value(&ctx) {
                            Ok(v) => ctx.throw(v),
                            Err(e) => e,
                        })?;
                        output.to_string().map(Some)
                    })();
                    let Some(text) = (if deadline_message(end, &engine.slice_tripped).is_some() {
                        dumped
                    } else {
                        save_after(&ctx, saver.take(), dumped)
                    })?
                    else {
                        return Ok(None);
                    };
                    if text.len() > limits.output {
                        return Err(rquickjs::Error::new_from_js_message(
                            "value",
                            "JSON",
                            "output limit exceeded",
                        ));
                    }
                    return serde_json::from_str(&text)
                        .map(Some)
                        .map_err(|_| rquickjs::Error::Unknown);
                }
                if expired(end) {
                    return Err(rquickjs::Error::WouldBlock);
                }
                let due_timers: Vec<u64> = {
                    let now = Instant::now();
                    let mut b = engine.bridge.borrow_mut();
                    let ready: Vec<u64> = b
                        .timers
                        .iter()
                        .filter(|(_, wake)| **wake <= now)
                        .map(|(tid, _)| *tid)
                        .collect();
                    for tid in &ready {
                        b.timers.remove(tid);
                    }
                    ready
                };
                if !due_timers.is_empty() {
                    for tid in due_timers {
                        engine
                            .dispatch
                            .as_ref()
                            .unwrap()
                            .clone()
                            .restore(&ctx)?
                            .call::<_, ()>((tid, true, "", Option::<u64>::None))?;
                    }
                    continue;
                }
                let (has_pending, next_timer) = {
                    let b = engine.bridge.borrow();
                    (!b.pending.is_empty(), b.timers.values().copied().min())
                };
                if !has_pending && next_timer.is_none() {
                    return Err(rquickjs::Error::WouldBlock);
                }
                let wait_until = next_timer.map_or(end, |t| t.min(end));
                engine.disarm_sync_slice();
                let reply_read = input.read(Some(wait_until));
                engine.arm_sync_slice(end);
                let Some(reply) = reply_read.map_err(|_| rquickjs::Error::Unknown)? else {
                    if !expired(end) && !engine.bridge.borrow().timers.is_empty() {
                        continue;
                    }
                    return Err(rquickjs::Error::WouldBlock);
                };
                if reply["t"] == "abort" {
                    let Some(abort_cell) = reply["cellId"].as_str() else {
                        return Err(rquickjs::Error::new_from_js_message(
                            "frame",
                            "abort",
                            "invalid cellId",
                        ));
                    };
                    if abort_cell != id {
                        continue;
                    }
                    // Triple uncatchable abort: mark sticky abort flag, never dispatch into JS,
                    // drop saver without running save_after(), and exit immediately.
                    engine.aborted.set(true);
                    let abort_reason = reply
                        .get("reason")
                        .and_then(Json::as_str)
                        .unwrap_or("aborted")
                        .to_owned();
                    let abort_call_id = reply.get("callId").and_then(Json::as_u64);
                    if let Some(error) = reply.get("error") {
                        let mut b = engine.bridge.borrow_mut();
                        if let Some(cid) = abort_call_id
                            && let Some(pending) = b.pending.remove(&cid)
                        {
                            b.record_journal(cid, &pending.method, false, Some(error));
                        }
                        b.host_errors_may_have_landed |= host_error_may_have_landed(error);
                        let size = serde_json::to_vec(error).map_or(usize::MAX, |v| v.len());
                        if size <= (16 * 1024usize).saturating_sub(b.host_error_bytes) {
                            b.host_error_bytes += size;
                            b.host_errors.push(error.clone());
                        } else {
                            b.host_errors_truncated = true;
                        }
                        b.last_host_error = Some(error.clone());
                    } else if matches!(abort_reason.as_str(), "taint_abort" | "unknown_outcome") {
                        engine.bridge.borrow_mut().host_errors_may_have_landed = true;
                    }
                    aborted_info = Some((abort_reason, abort_call_id));
                    return Ok(None);
                }
                if reply["t"] != "reply" {
                    return Err(rquickjs::Error::new_from_js_message(
                        "frame",
                        "reply",
                        "unexpected input frame",
                    ));
                }
                let Some(reply_cell) = reply["cellId"].as_str() else {
                    return Err(rquickjs::Error::new_from_js_message(
                        "frame",
                        "reply",
                        "invalid cellId",
                    ));
                };
                if reply_cell != id {
                    continue;
                }
                let Some(call_id) = reply["callId"].as_u64() else {
                    return Err(rquickjs::Error::new_from_js_message(
                        "frame",
                        "reply",
                        "invalid callId",
                    ));
                };
                if !engine.bridge.borrow().pending.contains_key(&call_id) {
                    continue;
                }
                if reply.get("result").is_some() == reply.get("error").is_some() {
                    return Err(rquickjs::Error::new_from_js_message(
                        "frame",
                        "reply",
                        "reply must contain exactly one result or error",
                    ));
                }
                let reply_payload = reply.get("result").or_else(|| reply.get("error")).unwrap();
                if serde_json::to_vec(reply_payload)
                    .map_err(|_| rquickjs::Error::Unknown)?
                    .len()
                    > limits.output
                {
                    let method_name = engine
                        .bridge
                        .borrow()
                        .pending
                        .get(&call_id)
                        .map(|p| p.method.clone());
                    let mut bridge = engine.bridge.borrow_mut();
                    if reply.get("error").is_some() {
                        bridge.host_errors_truncated = true;
                        bridge.host_errors_may_have_landed = true;
                    }
                    if let Some(method_name) = method_name {
                        bridge.record_journal(
                            call_id,
                            &method_name,
                            false,
                            Some(&json!({"code": "reply_too_large", "effectStarted": true})),
                        );
                    }
                    return Err(rquickjs::Error::new_from_js_message(
                        "reply",
                        "JSON",
                        "host reply limit exceeded",
                    ));
                }
                let pair = engine.bridge.borrow_mut().pending.remove(&call_id);
                let Some(pending) = pair else {
                    continue;
                };
                if let Some(error) = reply.get("error") {
                    let may_have_landed = host_error_may_have_landed(error);
                    {
                        let mut b = engine.bridge.borrow_mut();
                        b.record_journal(call_id, &pending.method, false, Some(error));
                        b.host_errors_may_have_landed |= may_have_landed;
                        let size = serde_json::to_vec(error)
                            .map_err(|_| rquickjs::Error::Unknown)?
                            .len();
                        if size <= (16 * 1024usize).saturating_sub(b.host_error_bytes) {
                            b.host_error_bytes += size;
                            b.host_errors.push(error.clone());
                        } else {
                            b.host_errors_truncated = true;
                        }
                        b.last_host_error = Some(error.clone());
                    }
                    if pending.method.starts_with("phone_") && may_have_landed {
                        engine.aborted.set(true);
                        aborted_info = Some(("taint_abort".to_owned(), Some(call_id)));
                        return Ok(None);
                    }
                    engine
                        .dispatch
                        .as_ref()
                        .unwrap()
                        .clone()
                        .restore(&ctx)?
                        .call::<_, ()>((call_id, false, error.to_string(), None::<u64>))?;
                } else {
                    let value = &reply["result"];
                    let envelope = if value.as_object().is_some_and(|o| o.contains_key("v")) {
                        value.clone()
                    } else {
                        json!({"v":value})
                    };
                    let binding = {
                        let mut b = engine.bridge.borrow_mut();
                        b.record_journal(call_id, &pending.method, true, None);
                        b.reply_binding(&pending, &envelope)
                    };
                    engine
                        .dispatch
                        .as_ref()
                        .unwrap()
                        .clone()
                        .restore(&ctx)?
                        .call::<_, ()>((call_id, true, envelope.to_string(), binding))?;
                }
            }
        };
        match work() {
            Ok(value) => {
                let mut result = json!({"t":"result","cellId":id,"status":"completed"});
                if let Some(value) = value {
                    result["value"] = value;
                }
                result
            }
            Err(error) => {
                if error.to_string().contains("output limit exceeded") {
                    let mut result =
                        failure(id, "output_limit", "Return value exceeded its limit.");
                    result["valueTruncated"] = json!(true);
                    result
                } else {
                    let (status, message, candidate) = js_error(
                        &ctx,
                        error,
                        end,
                        &engine.slice_tripped,
                        engine.receipt.as_ref().unwrap(),
                    );
                    thrown_receipt = candidate;
                    failure(id, status, &message)
                }
            }
        }
    });
    if let Some((reason, call_id)) = aborted_info {
        engine.poisoned = true;
        engine.deadline.set(None);
        engine.disarm_sync_slice();
        engine.slice_tripped.set(false);
        OUTPUT_DEADLINE.with(|deadline| deadline.set(None));
        engine.tracked.borrow_mut().clear();
        // Temporarily clear `aborted` under a short bounded deadline so reading the trusted
        // `__screenResults` array is not immediately interrupted by the abort flag, then restore.
        engine.aborted.set(false);
        engine
            .deadline
            .set(Some(Instant::now() + Duration::from_millis(200)));
        let partial = read_partial_results(engine);
        engine.deadline.set(None);
        engine.aborted.set(true);
        let mut b = engine.bridge.borrow_mut();
        let unawaited: Vec<u64> = b.pending.keys().copied().collect();
        let abort_error = if reason == "taint_abort" {
            b.last_host_error.clone().unwrap_or_else(
                || json!({"name": "AbortError", "message": "Cell aborted by host."}),
            )
        } else {
            json!({"name": "AbortError", "message": "Cell aborted by host."})
        };
        let mut aborted_result = json!({
            "t": "result",
            "cellId": id,
            "status": "aborted",
            "abortReason": reason,
            "abortCallId": call_id,
            "poisoned": true,
            "error": abort_error,
            "unawaitedCallIds": unawaited,
            "console": b.console,
            "consoleTruncated": b.console_truncated,
            "valueTruncated": false,
            "hostErrors": b.host_errors,
            "hostErrorsTruncated": b.host_errors_truncated,
            "hostErrorsMayHaveLanded": b.host_errors_may_have_landed,
        });
        if b.notifications_truncated {
            aborted_result["notificationsTruncated"] = json!(true);
        }
        if let Some(partial) = partial {
            aborted_result["partial"] = json!(partial);
        }
        if !b.journal.is_empty() {
            aborted_result["journal"] = json!(b.journal);
        }
        if b.journal_truncated {
            aborted_result["journalTruncated"] = json!(true);
        }
        b.pending.clear();
        b.timers.clear();
        return aborted_result;
    }
    let suspended = engine.ctx.as_ref().unwrap().with(|ctx| {
        std::mem::take(&mut *engine.tracked.borrow_mut())
            .into_iter()
            .skip(1)
            .any(|p| {
                p.restore(&ctx)
                    .ok()
                    .and_then(|v| v.as_promise().map(|p| p.state() == PromiseState::Pending))
                    .unwrap_or(true)
            })
    });
    if let Some(message) = deadline_message(end, &engine.slice_tripped) {
        result = failure(id, "deadline", message);
    }
    engine.deadline.set(None);
    engine.disarm_sync_slice();
    engine.slice_tripped.set(false);
    OUTPUT_DEADLINE.with(|deadline| deadline.set(None));
    let mut b = engine.bridge.borrow_mut();
    let unawaited: Vec<u64> = b.pending.keys().copied().collect();
    if !unawaited.is_empty()
        && (result["status"] == "completed" || result["status"] == "output_limit")
    {
        result["status"] = json!("failed");
        result["error"] = json!({"name":"Error","message":"Host calls remain unawaited."});
    }
    if (suspended || engine.overflow.get())
        && (result["status"] == "completed" || result["status"] == "output_limit")
    {
        result["status"] = json!("failed");
        result["error"] = json!({"name":"Error","message":if engine.overflow.get() {
            "Promise tracking limit reached; reset is required."
        } else {
            "A promise remains suspended; reset is required."
        }});
    }
    engine.poisoned = engine.aborted.get()
        || suspended
        || !unawaited.is_empty()
        || engine.overflow.get()
        || engine.rt.is_job_pending();
    if engine.poisoned {
        result["poisoned"] = json!(true);
    }
    result["unawaitedCallIds"] = json!(unawaited);
    result["console"] = json!(b.console);
    result["consoleTruncated"] = json!(b.console_truncated);
    if result.get("valueTruncated").is_none() {
        result["valueTruncated"] = json!(false);
    }
    if b.console_truncated && result["status"] == "completed" {
        result["status"] = json!("output_limit");
    }
    if result["status"] == "failed"
        && unawaited.is_empty()
        && let Some((receipt, partial)) = thrown_receipt
        && (partial || Some(&receipt) == b.last_host_error.as_ref())
    {
        result["error"] = receipt;
    }
    result["hostErrors"] = json!(b.host_errors);
    result["hostErrorsTruncated"] = json!(b.host_errors_truncated);
    result["hostErrorsMayHaveLanded"] = json!(b.host_errors_may_have_landed);
    if b.notifications_truncated {
        result["notificationsTruncated"] = json!(true);
    }
    if !b.journal.is_empty() {
        result["journal"] = json!(b.journal);
    }
    if b.journal_truncated {
        result["journalTruncated"] = json!(true);
    }
    b.pending.clear();
    b.timers.clear();
    drop(b);
    if result["status"] != "completed"
        && let Some(partial) = read_partial_results(engine)
    {
        result["partial"] = json!(partial);
    }
    result
}

pub fn run() -> io::Result<()> {
    prepare_stdout()?;
    send(&json!({"t":"hello","version":1}))?;
    let mut input = Input::stdin();
    let boot = input
        .read(None)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing boot"))?;
    if boot["t"] != "boot" || boot["version"] != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported boot",
        ));
    }
    let mut engine = Engine::new(0).map_err(io::Error::other)?;
    if let Err(error) = isolation::apply() {
        let _ = send(
            &json!({"t":"fatal","version":1,"message":format!("Screen child isolation failed: {}.", error.to_string().split(':').next().unwrap_or("unknown step"))}),
        );
        return Err(error);
    }
    send(&json!({"t":"ready","version":1}))?;
    loop {
        let frame = match input.read(None) {
            Ok(Some(v)) => v,
            Ok(None) => continue,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => {
                let _ = send(&json!({"t":"error","message":"Invalid input frame."}));
                return Err(e);
            }
        };
        if frame["t"] == "reply" {
            if !valid_id(&frame["cellId"])
                || frame["callId"].as_u64().is_none()
                || frame.get("result").is_some() == frame.get("error").is_some()
            {
                send(&json!({"t":"error","message":"Invalid reply frame."}))?;
            }
            continue;
        }
        if frame["t"] == "abort" {
            if !valid_id(&frame["cellId"]) {
                send(&json!({"t":"error","message":"Invalid abort frame."}))?;
            }
            continue;
        }
        if frame["t"] != "cell" {
            send(&json!({"t":"error","message":"Expected a cell."}))?;
            continue;
        }
        let Some(id) = frame["cellId"].as_str() else {
            send(&json!({"t":"error","message":"Missing cellId."}))?;
            continue;
        };
        if !valid_id(&frame["cellId"]) {
            send(&json!({"t":"error","message":"Invalid cellId."}))?;
            continue;
        }
        if !valid_id(&frame["runId"])
            || !valid_id(&frame["turnId"])
            || frame["code"].as_str().is_none()
            || frame["deadlineMs"].as_u64().is_none()
            || frame.get("reset").is_some_and(|v| !v.is_boolean())
        {
            send(&failure(id, "failed", "Invalid cell frame."))?;
            continue;
        }
        let mode = match CellMode::parse(frame.get("mode")) {
            Ok(mode) => mode,
            Err(e) => {
                send(&failure(id, "failed", e))?;
                continue;
            }
        };
        let limits = match Limits::parse(frame.get("limits").unwrap_or(&json!({})), mode) {
            Ok(v) => v,
            Err(e) => {
                send(&failure(id, "failed", &e))?;
                continue;
            }
        };
        let end = cell_deadline(
            frame["deadlineMs"].as_u64().unwrap(),
            limits.wall,
            || {
                if frame["reset"] == true {
                    let next = engine.bridge.borrow().next_id;
                    engine = Engine::new(next).map_err(io::Error::other)?;
                }
                Ok(())
            },
            || (now_ms(), Instant::now()),
        )?;
        let Some(end) = end else {
            send(&failure(
                id,
                "deadline",
                "Cell deadline expired before execution.",
            ))?;
            continue;
        };
        let result = evaluate(&mut engine, &mut input, &frame, limits, end);
        if engine.bridge.borrow().output_failed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "host call output failed",
            ));
        }
        // Give the parent a bounded interval to read the result even when the
        // execution deadline has just expired. Never block the child forever.
        OUTPUT_DEADLINE
            .with(|deadline| deadline.set(Some(end.max(Instant::now() + Duration::from_secs(1)))));
        let sent = send(&result);
        OUTPUT_DEADLINE.with(|deadline| deadline.set(None));
        sent?;
    }
}

/// Runs built-in sandbox hardening checks (256 KiB stack overflow rejection, 60ms synchronous CPU
/// slice interrupt, and absence of `WebAssembly`/`Atomics`/`SharedArrayBuffer` across both realms).
pub fn selftest() -> io::Result<()> {
    let mut engine = Engine::new(0).map_err(io::Error::other)?;
    let mut input = Input::empty();
    let limits = Limits::parse(&json!({}), CellMode::Screen).map_err(io::Error::other)?;
    if limits.stack != STACK_BYTES {
        return Err(io::Error::other(format!(
            "selftest: expected default stack cap {STACK_BYTES}, got {}",
            limits.stack
        )));
    }
    if Limits::parse(&json!({"stackBytes": STACK_BYTES + 1}), CellMode::Screen).is_ok() {
        return Err(io::Error::other(
            "selftest: stackBytes limit above 256 KiB was not rejected",
        ));
    }

    // 1. Stack overflow rejection and post-overflow recovery.
    let overflow_frame = json!({
        "cellId": "selftest-stack",
        "code": "function recurse() { return recurse(); } return recurse()",
        "deadlineMs": now_ms().saturating_add(5_000),
    });
    let overflow = evaluate(
        &mut engine,
        &mut input,
        &overflow_frame,
        limits.clone(),
        Instant::now() + Duration::from_secs(5),
    );
    if overflow["status"] != "resource_exhausted" {
        return Err(io::Error::other(format!(
            "selftest: stack overflow was not rejected as resource_exhausted: {overflow}"
        )));
    }
    let recovery_frame = json!({
        "cellId": "selftest-stack-recovery",
        "code": "return 1 + 1",
        "deadlineMs": now_ms().saturating_add(5_000),
    });
    let recovery = evaluate(
        &mut engine,
        &mut input,
        &recovery_frame,
        limits.clone(),
        Instant::now() + Duration::from_secs(5),
    );
    if recovery["status"] != "completed" || recovery["value"] != 2 {
        return Err(io::Error::other(format!(
            "selftest: runtime did not recover after stack overflow: {recovery}"
        )));
    }

    // 2. Infinite-loop 60ms synchronous CPU slice interrupt (including uncatchable try/catch).
    for (id, code) in [
        ("selftest-loop", "while (true) {}"),
        (
            "selftest-loop-uncatchable",
            "try { while (true) {} } catch (_) { return 'escaped'; }",
        ),
    ] {
        let start = Instant::now();
        let frame = json!({
            "cellId": id,
            "code": code,
            "deadlineMs": now_ms().saturating_add(5_000),
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits.clone(),
            Instant::now() + Duration::from_secs(5),
        );
        let elapsed = start.elapsed();
        if out["status"] != "deadline" || elapsed >= Duration::from_secs(2) {
            return Err(io::Error::other(format!(
                "selftest: {id} did not abort via 60ms CPU slice (elapsed {elapsed:?}): {out}"
            )));
        }
    }

    // 3. Absence of WebAssembly, Atomics, and SharedArrayBuffer in both guest and trusted realms.
    let globals_frame = json!({
        "cellId": "selftest-globals",
        "code": r#"
            const names = ['WebAssembly', 'Atomics', 'SharedArrayBuffer'];
            const check = (g) => names.every((name) =>
                !(name in g)
                && typeof g[name] === 'undefined'
                && !Object.getOwnPropertyNames(g).includes(name)
                && Object.getOwnPropertyDescriptor(g, name) === undefined
            );
            const trustedGlobal = await screen.tab.constructor('return globalThis')();
            return { guest: check(globalThis), trusted: check(trustedGlobal) };
        "#,
        "deadlineMs": now_ms().saturating_add(5_000),
    });
    let globals = evaluate(
        &mut engine,
        &mut input,
        &globals_frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    if globals["status"] != "completed"
        || globals["value"] != json!({"guest": true, "trusted": true})
    {
        return Err(io::Error::other(format!(
            "selftest: dangerous globals remained accessible: {globals}"
        )));
    }

    let report = json!({
        "t": "selftest",
        "ok": true,
        "stackBytes": STACK_BYTES,
        "syncCpuSliceMs": SYNC_CPU_SLICE.as_millis() as u64,
        "checks": {
            "stackOverflow": "pass",
            "cpuSliceInterrupt": "pass",
            "dangerousGlobalsRemoved": "pass",
        }
    });
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_rebuild_precedes_cell_budget_and_host_expiry() {
        let time = Cell::new(1000);
        let start = Instant::now();
        let end = cell_deadline(
            10_000,
            500,
            || {
                time.set(2000);
                Ok(())
            },
            || (time.get(), start + Duration::from_millis(time.get() - 1000)),
        )
        .unwrap();
        assert_eq!(end, Some(start + Duration::from_millis(1500)));
        time.set(1000);
        let end = cell_deadline(
            1500,
            500,
            || {
                time.set(2000);
                Ok(())
            },
            || (time.get(), start + Duration::from_millis(time.get() - 1000)),
        )
        .unwrap();
        assert!(end.is_none());
    }

    #[test]
    fn app_notes_match_name_and_bundle_on_macos() {
        let rt = Runtime::new().unwrap();
        let ctx = Context::full(&rt).unwrap();
        ctx.with(|ctx| {
            let note: Function = ctx
                .eval(format!(
                    "((__platform, name) => {{ {NOTES} return __note('app', name); }})"
                ))
                .unwrap();
            let name: String = note.call(("darwin", "Finder")).unwrap();
            let bundle: String = note.call(("darwin", "com.apple.finder")).unwrap();
            assert_eq!(name, bundle);
            assert!(name.contains("Finder"));
            let linux: Option<String> = note.call(("linux", "Finder")).unwrap();
            assert!(linux.is_none());
        });
    }

    #[test]
    fn evaluation_retains_state_and_distinguishes_null() {
        let mut engine = Engine::new(0).unwrap();
        let mut input = Input::empty();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let frame = json!({"cellId":"a", "code":"screen.state.n = 2; return null", "deadlineMs":now_ms()+5000});
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits.clone(),
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "completed", "{out}");
        assert_eq!(out["value"], Json::Null);
        let frame =
            json!({"cellId":"b", "code":"return screen.state.n", "deadlineMs":now_ms()+5000});
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["value"], 2, "{out}");
    }
    /// G30 (v1 parity): a cell is an async function body (v1 ScreenCellScope.ts plainCell,
    /// ScreenRunChild.ts startCell @ 916b5ccc1b2): return gives its value, a cell without return
    /// gives none, top-level await works, and top-level declarations reach later cells (keptCell).
    #[test]
    fn cells_run_as_async_function_bodies_and_keep_their_declarations() {
        let mut engine = Engine::new(0).unwrap();
        let mut input = Input::empty();
        let mut run = |id: &str, code: &str| {
            let frame = json!({"cellId":id, "code":code, "deadlineMs":now_ms()+5000});
            evaluate(
                &mut engine,
                &mut input,
                &frame,
                Limits::parse(&json!({}), CellMode::Screen).unwrap(),
                Instant::now() + Duration::from_secs(5),
            )
        };
        let out = run("a", "return 1");
        assert_eq!(
            (out["status"].clone(), out["value"].clone()),
            (json!("completed"), json!(1)),
            "{out}"
        );
        let out = run("b", "1 + 1");
        assert_eq!(out["status"], "completed", "{out}");
        assert!(out.get("value").is_none(), "no return, no value: {out}");
        let out = run(
            "c",
            "const v = await Promise.resolve(7); let w = 1; function twice(n) { return n * 2 } class K {}; return v",
        );
        assert_eq!(out["value"], 7, "{out}");
        let out = run("d", "w = 20; return twice(v) + w + (typeof K)");
        assert_eq!(
            out["value"], "34function",
            "kept bindings, writable let: {out}"
        );
        let out = run("e", "return w");
        assert_eq!(out["value"], 20, "a later cell sees the write: {out}");
        let out = run("f", "'use strict'; const z = 3; return z + v");
        assert_eq!(out["value"], 10, "a strict body runs and keeps: {out}");
        let out = run("g", "screen.state.n = 5; throw new Error('boom')");
        assert_eq!(out["status"], "failed", "{out}");
        assert!(out.to_string().contains("boom"), "{out}");
        // Review P1 (G30 r1): a declaration still uninitialized when the cell fails must not
        // erase the cell's own error while its bindings are saved.
        let out = run("g2", "throw new Error('early'); const later = 1");
        assert!(out.to_string().contains("early"), "{out}");
        let out = run(
            "g3",
            "const r = await Promise.reject(new Error('rejected')); return r",
        );
        assert!(out.to_string().contains("rejected"), "{out}");
        // Review P2: cells compile sloppy as in v1, so an undeclared assignment works.
        let out = run("g4", "undeclared = 4; return undeclared");
        assert_eq!(out["value"], 4, "{out}");
        let out = run(
            "g5",
            "'use strict'; try { undeclared2 = 1; return 'sloppy' } catch { return 'strict' }",
        );
        assert_eq!(out["value"], "strict", "{out}");
        let out = run("h", "return screen.state.n");
        assert_eq!(
            out["value"], 5,
            "screen.state persists across a failed cell: {out}"
        );
        let out = run("i", "return screen");
        assert_eq!(
            out["status"], "completed",
            "the runtime's own names are never kept over: {out}"
        );
    }

    #[test]
    fn host_promise_ignores_stale_replies_and_resolves() {
        let mut engine = Engine::new(0).unwrap();
        let mut input = Input::from_bytes(b"{\"t\":\"reply\",\"cellId\":\"old\",\"callId\":1,\"result\":[1]}\n{\"t\":\"reply\",\"cellId\":\"a\",\"callId\":1,\"result\":[2]}\n".to_vec());
        let frame = json!({"cellId":"a", "code":"return await screen.listTabs()", "deadlineMs":now_ms()+5000});
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            Limits::parse(&json!({}), CellMode::Screen).unwrap(),
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "completed", "{out}");
        assert_eq!(out["value"], json!([2]), "{out}");
    }
    #[test]
    fn reset_drops_a_suspended_context() {
        let mut engine = Engine::new(0).unwrap();
        let mut input = Input::empty();
        let frame = json!({"cellId":"a", "code":"new Promise(() => {}); return 1", "deadlineMs":now_ms()+5000});
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            Limits::parse(&json!({}), CellMode::Screen).unwrap(),
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "failed", "{out}");
        engine = Engine::new(1).unwrap();
        let frame = json!({"cellId":"b", "code":"return 2", "deadlineMs":now_ms()+5000});
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            Limits::parse(&json!({}), CellMode::Screen).unwrap(),
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["value"], 2, "{out}");
    }

    #[test]
    fn channel_input_timeout_framing_eof_and_oversized() {
        // 1. Timeout returns Ok(None) cleanly without busy-looping.
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let mut input = ChannelInput::from_receiver(rx);
        let start = Instant::now();
        let res = input
            .read(Some(Instant::now() + Duration::from_millis(25)))
            .unwrap();
        assert!(res.is_none());
        assert!(start.elapsed() >= Duration::from_millis(15));

        // 2. Split chunks and multi-frame chunks decode cleanly.
        tx.send(ReadChunk::Data(b"{\"t\":\"one\"".to_vec()))
            .unwrap();
        tx.send(ReadChunk::Data(
            b",\"n\":1}\n{\"t\":\"two\",\"n\":2}\n".to_vec(),
        ))
        .unwrap();
        assert_eq!(
            input
                .read(Some(Instant::now() + Duration::from_secs(1)))
                .unwrap(),
            Some(json!({"t": "one", "n": 1}))
        );
        assert_eq!(
            input
                .read(Some(Instant::now() + Duration::from_secs(1)))
                .unwrap(),
            Some(json!({"t": "two", "n": 2}))
        );

        // 3. EOF returns UnexpectedEof.
        tx.send(ReadChunk::Eof).unwrap();
        let err = input.read(None).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);

        // 4. Oversized frame returns InvalidData.
        let oversized = vec![b'a'; FRAME + 2];
        let mut reader_input = ChannelInput::from_reader(std::io::Cursor::new(oversized));
        let err = reader_input.read(None).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        // 5. from_reader decodes framed lines then reports UnexpectedEof at EOF.
        let mut cursor_input =
            ChannelInput::from_reader(std::io::Cursor::new(b"{\"ok\":true}\n".to_vec()));
        assert_eq!(cursor_input.read(None).unwrap(), Some(json!({"ok": true})));
        let err = cursor_input.read(None).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn code_mode_limits_keep_screen_defaults_and_allow_code_ceilings() {
        use goat2_screen_cell::CODE_CONSOLE_LINES;

        let screen = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        assert_eq!(screen.calls, 64);
        assert_eq!(screen.pending, 4);
        assert_eq!(screen.output, 65536);
        assert_eq!(screen.console, 16384);
        assert_eq!(screen.console_lines, 64);
        assert!(Limits::parse(&json!({"callsPerCell": 64}), CellMode::Screen).is_ok());
        assert!(Limits::parse(&json!({"callsPerCell": 65}), CellMode::Screen).is_err());
        assert!(Limits::parse(&json!({"pendingCalls": 5}), CellMode::Screen).is_err());
        assert!(Limits::parse(&json!({"returnBytes": 65537}), CellMode::Screen).is_err());
        assert!(Limits::parse(&json!({"consoleBytes": 16385}), CellMode::Screen).is_err());

        let code = Limits::parse(&json!({}), CellMode::Code).unwrap();
        assert_eq!(code.calls, CODE_CALLS_PER_CELL);
        assert_eq!(code.pending, CODE_PENDING_CALLS);
        assert_eq!(code.output, CODE_RETURN_BYTES);
        assert_eq!(code.console, CODE_CONSOLE_BYTES);
        assert_eq!(code.console_lines, CODE_CONSOLE_LINES);
        assert_eq!(
            (
                code.calls,
                code.pending,
                code.output,
                code.console,
                code.console_lines
            ),
            (128, 32, 524288, 65536, 256)
        );
        let code_high = Limits::parse(
            &json!({
                "callsPerCell": 128,
                "pendingCalls": 32,
                "returnBytes": 524288,
                "consoleBytes": 65536,
            }),
            CellMode::Code,
        )
        .unwrap();
        assert_eq!(code_high.calls, 128);
        assert_eq!(code_high.pending, 32);
        assert_eq!(code_high.output, 524288);
        assert_eq!(code_high.console, 65536);
        let code_lowered = Limits::parse(
            &json!({
                "callsPerCell": 64,
                "pendingCalls": 8,
                "returnBytes": 131072,
                "consoleBytes": 32768,
            }),
            CellMode::Code,
        )
        .unwrap();
        assert_eq!(code_lowered.calls, 64);
        assert_eq!(code_lowered.pending, 8);
        assert_eq!(code_lowered.output, 131072);
        assert_eq!(code_lowered.console, 32768);
        assert!(Limits::parse(&json!({"callsPerCell": 129}), CellMode::Code).is_err());
        assert!(Limits::parse(&json!({"pendingCalls": 33}), CellMode::Code).is_err());
        assert!(Limits::parse(&json!({"returnBytes": 524289}), CellMode::Code).is_err());
        assert!(Limits::parse(&json!({"consoleBytes": 65537}), CellMode::Code).is_err());
    }

    #[test]
    fn forbidden_wait_and_task_goat_paths_match_both_dot_and_underscore_names() {
        for path in [
            "wait",
            "thread.wait",
            "operation.wait",
            "goat_thread_wait",
            "goat_operation_wait",
            "GOAT_THREAD_WAIT",
            "custom_wait",
            "surface.call",
            "goat_call",
            "goat_run",
            "goat_screen_run",
        ] {
            assert!(
                is_forbidden_goat_path(path),
                "expected {path} to be forbidden"
            );
        }
        for path in ["thread.list", "task.create", "goat_task_create", "waitlist"] {
            assert!(
                !is_forbidden_goat_path(path),
                "expected {path} to be allowed"
            );
        }
        for path in [
            "task.create",
            "goat_task_create",
            "thread.start",
            "goat_thread_start",
            "GOAT_TASK_CREATE",
            "Thread.Start",
        ] {
            assert!(is_task_goat_path(path), "expected {path} to be a task path");
        }
        assert!(!is_task_goat_path("thread.read"));
        assert!(!is_task_goat_path("task.list"));
    }

    #[test]
    fn kv_key_validation_enforces_utf8_bounds() {
        assert!(is_valid_kv_key("a"));
        assert!(is_valid_kv_key(&"k".repeat(KV_MAX_KEY_BYTES)));
        assert!(is_valid_kv_key(&"é".repeat(KV_MAX_KEY_BYTES / 2)));
        assert!(!is_valid_kv_key(""));
        assert!(!is_valid_kv_key(&"k".repeat(KV_MAX_KEY_BYTES + 1)));
        assert!(!is_valid_kv_key(&"é".repeat(KV_MAX_KEY_BYTES / 2 + 1)));
        assert!(!is_valid_kv_key("bad\0key"));
        assert!(!is_valid_kv_key("bad\nkey"));
        assert!(!is_valid_kv_key("bad\x1fkey"));
        assert!(!is_valid_kv_key("bad\x7fkey"));
    }

    struct SharedBufferWriter {
        buf: Arc<Mutex<Vec<u8>>>,
        flushes: Arc<Mutex<usize>>,
    }

    impl Write for SharedBufferWriter {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.buf.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            *self.flushes.lock().unwrap() += 1;
            Ok(())
        }
    }

    struct GateWriter {
        gate: Arc<(Mutex<(bool, bool)>, Condvar)>,
        written: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for GateWriter {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            let (lock, cvar) = &*self.gate;
            let mut guard = lock.lock().unwrap();
            guard.0 = true; // entered write
            cvar.notify_all();
            while !guard.1 {
                guard = cvar.wait(guard).unwrap();
            }
            drop(guard);
            self.written.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct BrokenPipeWriter;

    impl Write for BrokenPipeWriter {
        fn write(&mut self, _data: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn channel_output_writes_in_order_and_flushes() {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let flushes = Arc::new(Mutex::new(0usize));
        let output = ChannelOutput::from_writer(SharedBufferWriter {
            buf: Arc::clone(&buf),
            flushes: Arc::clone(&flushes),
        });
        for i in 0..5 {
            let line = format!("{{\"seq\":{i}}}\n").into_bytes();
            output
                .send(line, Some(Instant::now() + Duration::from_secs(2)))
                .unwrap();
        }
        let written = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
        assert_eq!(
            written,
            "{\"seq\":0}\n{\"seq\":1}\n{\"seq\":2}\n{\"seq\":3}\n{\"seq\":4}\n"
        );
        assert_eq!(*flushes.lock().unwrap(), 5);
    }

    #[test]
    fn channel_output_respects_deadline_when_writer_blocks() {
        let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let written = Arc::new(Mutex::new(Vec::new()));
        let output = ChannelOutput::from_writer(GateWriter {
            gate: Arc::clone(&gate),
            written: Arc::clone(&written),
        });
        let start = Instant::now();
        let err = output
            .send(
                b"blocked\n".to_vec(),
                Some(Instant::now() + Duration::from_millis(30)),
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= Duration::from_millis(20));

        // Release gate so background writer exits cleanly when dropped.
        let (lock, cvar) = &*gate;
        lock.lock().unwrap().1 = true;
        cvar.notify_all();
    }

    #[test]
    fn channel_output_expired_deadline_fails_immediately_without_enqueuing() {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let flushes = Arc::new(Mutex::new(0usize));
        let output = ChannelOutput::from_writer(SharedBufferWriter {
            buf: Arc::clone(&buf),
            flushes: Arc::clone(&flushes),
        });
        let err = output
            .send(
                b"late\n".to_vec(),
                Some(
                    Instant::now()
                        .checked_sub(Duration::from_millis(1))
                        .unwrap_or_else(Instant::now),
                ),
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert_eq!(output.state.0.lock().unwrap().enqueued_seq, 0);
        assert!(buf.lock().unwrap().is_empty());
    }

    #[test]
    fn channel_output_propagates_broken_pipe() {
        let output = ChannelOutput::from_writer(BrokenPipeWriter);
        let err1 = output
            .send(
                b"first\n".to_vec(),
                Some(Instant::now() + Duration::from_secs(2)),
            )
            .unwrap_err();
        assert_eq!(err1.kind(), io::ErrorKind::BrokenPipe);

        let err2 = output
            .send(
                b"second\n".to_vec(),
                Some(Instant::now() + Duration::from_secs(2)),
            )
            .unwrap_err();
        assert_eq!(err2.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn channel_output_bounded_queue_prevents_unbounded_growth() {
        let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let written = Arc::new(Mutex::new(Vec::new()));
        let output = ChannelOutput::from_writer(GateWriter {
            gate: Arc::clone(&gate),
            written: Arc::clone(&written),
        });

        // First frame enters the blocked writer thread.
        let err = output
            .send(
                b"f0\n".to_vec(),
                Some(Instant::now() + Duration::from_millis(25)),
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        {
            let (lock, cvar) = &*gate;
            let mut guard = lock.lock().unwrap();
            while !guard.0 {
                guard = cvar.wait(guard).unwrap();
            }
        }

        // Fill the bounded queue up to MAX_PENDING_FRAMES.
        for i in 0..ChannelOutput::MAX_PENDING_FRAMES {
            let err = output
                .send(
                    format!("q{i}\n").into_bytes(),
                    Some(Instant::now() + Duration::from_millis(5)),
                )
                .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        }
        {
            let guard = output.state.0.lock().unwrap();
            assert_eq!(guard.queue.len(), ChannelOutput::MAX_PENDING_FRAMES);
            assert_eq!(
                guard.enqueued_seq,
                (ChannelOutput::MAX_PENDING_FRAMES + 1) as u64
            );
        }

        // Next frame must time out waiting for queue space without growing the queue.
        let err = output
            .send(
                b"overflow\n".to_vec(),
                Some(Instant::now() + Duration::from_millis(25)),
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        {
            let guard = output.state.0.lock().unwrap();
            assert_eq!(guard.queue.len(), ChannelOutput::MAX_PENDING_FRAMES);
            assert_eq!(
                guard.enqueued_seq,
                (ChannelOutput::MAX_PENDING_FRAMES + 1) as u64
            );
        }

        // Unblock writer and confirm queued frames flush and subsequent sends succeed.
        {
            let (lock, cvar) = &*gate;
            lock.lock().unwrap().1 = true;
            cvar.notify_all();
        }
        output
            .send(
                b"final\n".to_vec(),
                Some(Instant::now() + Duration::from_secs(2)),
            )
            .unwrap();
        let all = String::from_utf8(written.lock().unwrap().clone()).unwrap();
        assert!(all.starts_with("f0\nq0\n"), "{all}");
        assert!(all.ends_with("final\n"), "{all}");
        assert!(!all.contains("overflow"), "{all}");
    }

    #[test]
    fn partial_results_reset_per_cell_and_emit_journal_with_error_receipts() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();

        // Cell 1: open tab, observe (recorded in __screenResults), then throw in guest code.
        let tab_ref = json!({
            "kind": "tab",
            "environmentId": "env",
            "runId": "r1",
            "turnId": "t1",
            "id": "target-1",
            "generation": 1
        });
        let replies_c1 = format!(
            "{}\n{}\n",
            json!({"t":"reply","cellId":"c1","callId":1,"result":{"v":{"targetRef":tab_ref}}}),
            json!({"t":"reply","cellId":"c1","callId":2,"result":{"v":{"targetRef":tab_ref,"observationId":"obs1","mode":"full","indexedText":"[1] button \"Go\"","elements":[{"index":1,"role":"button","name":"Go","ref":{"targetId":"target-1","observationId":"obs1","backendNodeId":1}}]}}}),
        );
        let mut input1 = Input::from_bytes(replies_c1.into_bytes());
        let frame1 = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c1",
            "code": "const t = await screen.openTab({url:'http://localhost:3000'}); await t.observe(); throw new Error('guest boom');",
            "deadlineMs": now_ms() + 5000
        });
        let out1 = evaluate(
            &mut engine,
            &mut input1,
            &frame1,
            limits.clone(),
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out1["status"], "failed", "{out1}");
        let partial1 = out1["partial"]
            .as_array()
            .expect("partial emitted on failure");
        assert_eq!(partial1.len(), 1, "{out1}");
        assert_eq!(partial1[0]["call"], "observe");
        let journal1 = out1["journal"].as_array().expect("journal emitted");
        assert_eq!(journal1.len(), 2, "{out1}");
        assert_eq!(
            journal1[0],
            json!({"callId": 1, "method": "open_tab", "ok": true})
        );
        assert_eq!(
            journal1[1],
            json!({"callId": 2, "method": "observe", "ok": true})
        );

        // Cell 2: succeeds cleanly — partial is NOT emitted and prior __screenResults are cleared.
        let mut input2 = Input::empty();
        let frame2 = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c2",
            "code": "return 'ok';",
            "deadlineMs": now_ms() + 5000
        });
        let out2 = evaluate(
            &mut engine,
            &mut input2,
            &frame2,
            limits.clone(),
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out2["status"], "completed", "{out2}");
        assert!(out2.get("partial").is_none(), "{out2}");
        assert!(out2.get("journal").is_none(), "{out2}");

        // Cell 3: fails with no calls — confirms __screenResults from cell 1 did NOT leak.
        let mut input3 = Input::empty();
        let frame3 = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c3",
            "code": "throw new Error('fresh failure');",
            "deadlineMs": now_ms() + 5000
        });
        let out3 = evaluate(
            &mut engine,
            &mut input3,
            &frame3,
            limits.clone(),
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out3["status"], "failed", "{out3}");
        assert!(
            out3.get("partial").is_none(),
            "stale __screenResults leaked: {out3}"
        );

        // Cell 4: host error with effectStarted: true is recorded in journal with errorCode + mayHaveLanded.
        let replies_c4 = format!(
            "{}\n",
            json!({"t":"reply","cellId":"c4","callId":3,"error":{"code":"unknown_outcome","message":"may have landed","effectStarted":true,"safety":{"possibleCommit":true}}}),
        );
        let mut input4 = Input::from_bytes(replies_c4.into_bytes());
        let frame4 = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c4",
            "code": "await screen.listTabs();",
            "deadlineMs": now_ms() + 5000
        });
        let out4 = evaluate(
            &mut engine,
            &mut input4,
            &frame4,
            limits,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out4["status"], "failed", "{out4}");
        assert_eq!(out4["hostErrorsMayHaveLanded"], true, "{out4}");
        assert_eq!(
            out4["journal"],
            json!([{"callId": 3, "method": "list_tabs", "ok": false, "errorCode": "unknown_outcome", "mayHaveLanded": true}]),
            "{out4}"
        );
    }

    #[test]
    fn aborted_cell_preserves_partial_receipts_and_poisoned() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let tab_ref = json!({
            "kind": "tab",
            "environmentId": "env",
            "runId": "r1",
            "turnId": "t1",
            "id": "target-1",
            "generation": 1
        });
        let replies = format!(
            "{}\n{}\n{}\n",
            json!({"t":"reply","cellId":"c-abort","callId":1,"result":{"v":{"targetRef":tab_ref}}}),
            json!({"t":"reply","cellId":"c-abort","callId":2,"result":{"v":{"targetRef":tab_ref,"observationId":"obs1","mode":"full","indexedText":"[1] button \"Go\"","elements":[{"index":1,"role":"button","name":"Go","ref":{"targetId":"target-1","observationId":"obs1","backendNodeId":1}}]}}}),
            json!({"t":"abort","cellId":"c-abort","callId":3,"reason":"needs_human"}),
        );
        let mut input = Input::from_bytes(replies.into_bytes());
        let frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-abort",
            "code": "const t = await screen.openTab({url:'http://localhost:3000'}); await t.observe(); await t.click('#go'); return 'never';",
            "deadlineMs": now_ms() + 5000
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "aborted", "{out}");
        assert_eq!(out["poisoned"], true, "{out}");
        assert_eq!(out["abortReason"], "needs_human", "{out}");
        assert_eq!(out["abortCallId"], 3, "{out}");
        assert!(engine.aborted.get(), "aborted flag must remain restored");
        let partial = out["partial"]
            .as_array()
            .expect("aborted cell must preserve partial receipts");
        assert_eq!(partial.len(), 1, "{out}");
        assert_eq!(partial[0]["call"], "observe");
        assert_eq!(
            out["journal"],
            json!([
                {"callId": 1, "method": "open_tab", "ok": true},
                {"callId": 2, "method": "observe", "ok": true}
            ]),
            "{out}"
        );
    }

    #[test]
    fn sleep_resolves_within_budget_clamps_to_deadline_and_rejects_invalid_args() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let mut input = Input::empty();

        // 1. Bounded sleep resolves cleanly via both global sleep() and screen.sleep().
        let frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-sleep-ok",
            "code": "await sleep(10); await screen.sleep(5); return { slept: true };",
            "deadlineMs": now_ms() + 2000
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits.clone(),
            Instant::now() + Duration::from_secs(2),
        );
        assert_eq!(out["status"], "completed", "{out}");
        assert_eq!(out["value"], json!({"slept": true}), "{out}");

        // 2. Sleep longer than remaining cell deadline clamps cleanly within the cell budget.
        let started = Instant::now();
        let clamp_frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-sleep-clamp",
            "code": "await sleep(30000); return 'clamped';",
            "deadlineMs": now_ms() + 150
        });
        let out_clamp = evaluate(
            &mut engine,
            &mut input,
            &clamp_frame,
            limits.clone(),
            started + Duration::from_millis(150),
        );
        assert_eq!(out_clamp["status"], "completed", "{out_clamp}");
        assert_eq!(out_clamp["value"], json!("clamped"), "{out_clamp}");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "clamped sleep must finish well within remaining cell deadline"
        );

        // 3. Invalid arguments (negative, NaN, non-number) fail closed with invalid_argument.
        let bad_frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-sleep-bad",
            "code": "const codes = []; for (const arg of [-1, Number.NaN, '10']) { try { await sleep(arg); } catch (e) { codes.push(e.code); } } return codes;",
            "deadlineMs": now_ms() + 2000
        });
        let out_bad = evaluate(
            &mut engine,
            &mut input,
            &bad_frame,
            limits,
            Instant::now() + Duration::from_secs(2),
        );
        assert_eq!(out_bad["status"], "completed", "{out_bad}");
        assert_eq!(
            out_bad["value"],
            json!(["invalid_argument", "invalid_argument", "invalid_argument"]),
            "{out_bad}"
        );
        assert!(engine.bridge.borrow().timers.is_empty());
    }

    #[test]
    fn host_abort_wakes_active_sleep_immediately_and_clears_timers() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let abort_frame = format!(
            "{}\n",
            json!({"t": "abort", "cellId": "c-sleep-abort", "reason": "user_stopped"})
        );
        let mut input = Input::from_bytes(abort_frame.into_bytes());
        let frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-sleep-abort",
            "code": "await sleep(30000); return 'never';",
            "deadlineMs": now_ms() + 30000
        });
        let started = Instant::now();
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits,
            started + Duration::from_secs(30),
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "host abort must wake active sleep immediately, took {:?}",
            started.elapsed()
        );
        assert_eq!(out["status"], "aborted", "{out}");
        assert_eq!(out["poisoned"], true, "{out}");
        assert_eq!(out["abortReason"], "user_stopped", "{out}");
        assert!(engine.bridge.borrow().timers.is_empty());
    }

    #[test]
    fn bd_210_screen_tab_accepts_list_tabs_entry_and_rejects_unknown_keys() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let tab_ref = json!({
            "kind": "tab",
            "environmentId": "env",
            "runId": "r1",
            "turnId": "t1",
            "id": "popup-daum-1",
            "generation": 1
        });
        let replies = format!(
            "{}\n{}\n",
            json!({"t":"reply","cellId":"c-popup","callId":1,"result":{"v":{"tabs":[{
                "tabId":"popup-daum-1",
                "url":"https://postcode.map.daum.net/search",
                "title":"Daum Postcode",
                "loading":false,
                "canGoBack":false,
                "canGoForward":false,
                "controller":"agent",
                "navPhase":"loaded",
                "surfaceGeneration":1,
                "kept":false,
                "isPopup":true,
                "openerTabId":"opener-1",
                "adopted":false,
                "hidden":true
            }]}}}),
            json!({"t":"reply","cellId":"c-popup","callId":2,"result":{"v":{"targetRef":tab_ref,"url":"https://postcode.map.daum.net/search","title":"Daum Postcode"}}}),
        );
        let mut input = Input::from_bytes(replies.into_bytes());
        let frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-popup",
            "code": "const { tabs } = await screen.listTabs(); const popup = tabs.find(t => t.isPopup); const tab = await screen.tab(popup); let bogusCode = null; try { await screen.tab({ tabId: 'x', bogusKey: 1 }); } catch (e) { bogusCode = e.code; } return { bound: Boolean(tab), bogusCode };",
            "deadlineMs": now_ms() + 5000
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "completed", "{out}");
        assert_eq!(
            out["value"],
            json!({"bound": true, "bogusCode": "invalid_argument"}),
            "{out}"
        );
    }

    #[test]
    fn screen_phone_surface_is_frozen_updates_generation_and_rejects_copied_handles() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let phone_ref_g1 = json!({
            "kind": "phone",
            "environmentId": "env",
            "runId": "r1",
            "turnId": "t1",
            "id": "phone-1",
            "generation": 1
        });
        let phone_ref_g2 = json!({
            "kind": "phone",
            "environmentId": "env",
            "runId": "r1",
            "turnId": "t1",
            "id": "phone-1",
            "generation": 2
        });
        let replies = format!(
            "{}\n{}\n{}\n",
            json!({"t":"reply","cellId":"c-phone","callId":1,"result":{"v":{"deviceId":"mock-ios-01","targetRef":phone_ref_g1}}}),
            json!({"t":"reply","cellId":"c-phone","callId":2,"result":{"v":{"deviceId":"mock-ios-01","snapshotId":"snap-1","targetRef":phone_ref_g2,"elements":[{"elementRef":{"snapshotId":"snap-1","refId":"@e1"},"role":"button","label":"Continue"}]}}}),
            json!({"t":"reply","cellId":"c-phone","callId":3,"result":{"v":{"verdict":"confirmed","refId":"@e1"}}}),
        );
        let mut input = Input::from_bytes(replies.into_bytes());
        let frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-phone",
            "code": r#"
                const phone = await screen.phone('mock-ios-01');
                const frozen = Object.isFrozen(phone);
                const genBefore = phone.generation;
                const obs = await phone.observe();
                const genAfter = phone.generation;
                const realHandle = obs.ref(1);
                const copiedHandle = { ...realHandle };
                let copyErr = null;
                try { await phone.tap(copiedHandle); } catch (e) { copyErr = { code: e.code, nothingSent: e.nothingSent }; }
                let forgedRefErr = null;
                try { await screen.phone_tap({ targetRef: { ...phone.targetRef }, ref: '@e1' }); } catch (e) { forgedRefErr = { code: e.code, nothingSent: e.nothingSent }; }
                const tapRes = await phone.tap(realHandle);
                return { frozen, kind: phone.kind, deviceId: phone.deviceId, genBefore, genAfter, copyErr, forgedRefErr, tapRes };
            "#,
            "deadlineMs": now_ms() + 5000
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "completed", "{out}");
        assert_eq!(
            out["value"],
            json!({
                "frozen": true,
                "kind": "phone",
                "deviceId": "mock-ios-01",
                "genBefore": 1,
                "genAfter": 2,
                "copyErr": { "code": "stale_reference", "nothingSent": true },
                "forgedRefErr": { "code": "stale_reference", "nothingSent": true },
                "tapRes": { "verdict": "confirmed", "refId": "@e1" }
            }),
            "{out}"
        );
    }

    #[test]
    fn screen_phone_unknown_effect_triggers_taint_abort_piercing_try_catch() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let phone_ref = json!({
            "kind": "phone",
            "environmentId": "env",
            "runId": "r1",
            "turnId": "t1",
            "id": "phone-1",
            "generation": 1
        });
        let replies = format!(
            "{}\n{}\n",
            json!({"t":"reply","cellId":"c-phone-taint","callId":1,"result":{"v":{"deviceId":"mock-ios-01","targetRef":phone_ref}}}),
            json!({"t":"reply","cellId":"c-phone-taint","callId":2,"error":{"code":"unknown_outcome","message":"wire dropped","effectStarted":true,"safety":{"possibleCommit":true}}}),
        );
        let mut input = Input::from_bytes(replies.into_bytes());
        let frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-phone-taint",
            "code": r#"
                const phone = await screen.phone();
                let caught = false;
                try {
                    await phone.tap('@e1');
                } catch (e) {
                    caught = true;
                }
                return { caught };
            "#,
            "deadlineMs": now_ms() + 5000
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "aborted", "{out}");
        assert_eq!(out["abortReason"], "taint_abort", "{out}");
        assert_eq!(out["abortCallId"], 2, "{out}");
        assert_eq!(out["poisoned"], true, "{out}");
        assert_eq!(out["hostErrorsMayHaveLanded"], true, "{out}");
        assert!(
            out.get("value").is_none(),
            "guest catch must not return: {out}"
        );
    }

    #[test]
    fn screen_phone_claim_control_rejects_any_arguments_including_preempt_and_owner() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let phone_ref = json!({
            "kind": "phone",
            "environmentId": "env",
            "runId": "r1",
            "turnId": "t1",
            "id": "phone-1",
            "generation": 1
        });
        let replies = format!(
            "{}\n{}\n",
            json!({"t":"reply","cellId":"c-phone-claim","callId":1,"result":{"v":{"deviceId":"mock-ios-01","targetRef":phone_ref}}}),
            json!({"t":"reply","cellId":"c-phone-claim","callId":2,"result":{"v":{"deviceId":"mock-ios-01","owner":"screen-cell:t1","controlEpoch":2}}}),
        );
        let mut input = Input::from_bytes(replies.into_bytes());
        let frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-phone-claim",
            "code": r#"
                const phone = await screen.phone();
                let preemptErr = null;
                try { await phone.claimControl({ preempt: true }); }
                catch (e) { preemptErr = { code: e.code, nothingSent: e.nothingSent }; }
                let ownerErr = null;
                try { await phone.claimControl({ owner: 'spoof' }); }
                catch (e) { ownerErr = { code: e.code, nothingSent: e.nothingSent }; }
                let emptyObjErr = null;
                try { await phone.claimControl({}); }
                catch (e) { emptyObjErr = { code: e.code, nothingSent: e.nothingSent }; }
                let extraArgErr = null;
                try { await phone.claimControl(undefined, { preempt: true }); }
                catch (e) { extraArgErr = { code: e.code, nothingSent: e.nothingSent }; }
                const lease = await phone.claimControl();
                return { preemptErr, ownerErr, emptyObjErr, extraArgErr, epoch: lease.controlEpoch };
            "#,
            "deadlineMs": now_ms() + 5000
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "completed", "{out}");
        assert_eq!(
            out["value"],
            json!({
                "preemptErr": { "code": "invalid_argument", "nothingSent": true },
                "ownerErr": { "code": "invalid_argument", "nothingSent": true },
                "emptyObjErr": { "code": "invalid_argument", "nothingSent": true },
                "extraArgErr": { "code": "invalid_argument", "nothingSent": true },
                "epoch": 2,
            }),
            "{out}"
        );
    }

    #[test]
    fn screen_phone_tap_and_type_accept_element_ref_and_estop_supports_all_option() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let phone_ref = json!({
            "kind": "phone",
            "environmentId": "env",
            "runId": "r1",
            "turnId": "t1",
            "id": "phone-1",
            "generation": 1
        });
        let replies = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n",
            json!({"t":"reply","cellId":"c-dx","callId":1,"result":{"v":{"deviceId":"sim-1","targetRef":phone_ref}}}),
            json!({"t":"reply","cellId":"c-dx","callId":2,"result":{"v":{"deviceId":"sim-1","snapshotId":"snap-1","elements":[{"elementRef":{"snapshotId":"snap-1","refId":"@e6"},"role":"button","label":"General"}]}}}),
            json!({"t":"reply","cellId":"c-dx","callId":3,"result":{"v":{"verdict":"confirmed","refId":"@e6"}}}),
            json!({"t":"reply","cellId":"c-dx","callId":4,"result":{"v":{"verdict":"confirmed","refId":"@e6","textLength":5}}}),
            json!({"t":"reply","cellId":"c-dx","callId":5,"result":{"v":{"stoppedDevices":1,"scope":"device","privacyCurtainActive":true}}}),
            json!({"t":"reply","cellId":"c-dx","callId":6,"result":{"v":{"stoppedDevices":2,"privacyCurtainActive":true}}}),
        );
        let mut input = Input::from_bytes(replies.into_bytes());
        let frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-dx",
            "code": r#"
                const phone = await screen.phone('sim-1');
                const obs = await phone.observe();
                const el = obs.elements[0];
                const tapElRef = await phone.tap(el.elementRef);
                const typeElRef = await phone.type(el.elementRef, 'hello');
                let conflictErr = null;
                try { await phone.tap({ ref: '@e1', refId: '@e6' }); }
                catch (e) { conflictErr = { code: e.code, nothingSent: e.nothingSent }; }
                const estopDev = await phone.emergencyStop();
                const estopAll = await phone.emergencyStop({ all: true });
                return { tapElRef, typeElRef, conflictErr, estopDev, estopAll };
            "#,
            "deadlineMs": now_ms() + 5000
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "completed", "{out}");
        assert_eq!(out["value"]["tapElRef"]["refId"], json!("@e6"));
        assert_eq!(out["value"]["typeElRef"]["refId"], json!("@e6"));
        assert_eq!(
            out["value"]["conflictErr"],
            json!({ "code": "invalid_argument", "nothingSent": true })
        );
        assert_eq!(out["value"]["estopDev"]["stoppedDevices"], json!(1));
        assert_eq!(out["value"]["estopAll"]["stoppedDevices"], json!(2));
    }

    #[test]
    fn screen_phone_wait_press_key_and_release_hid_send_their_wire_methods_and_check_args() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let phone_ref = json!({
            "kind": "phone",
            "environmentId": "env",
            "runId": "r1",
            "turnId": "t1",
            "id": "phone-1",
            "generation": 1
        });
        let mut replies = String::new();
        replies.push_str(&format!("{}\n", json!({"t":"reply","cellId":"c-pw","callId":1,"result":{"v":{"deviceId":"sim-1","targetRef":phone_ref}}})));
        for call_id in 2..=6 {
            replies.push_str(&format!(
                "{}\n",
                json!({"t":"reply","cellId":"c-pw","callId":call_id,"result":{"v":{"ok":true}}})
            ));
        }
        let mut input = Input::from_bytes(replies.into_bytes());
        let frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-pw",
            "code": r#"
                const phone = await screen.phone('sim-1');
                const bad = [];
                for (const call of [
                    () => phone.waitFor(''),
                    () => phone.waitFor('ok', { timeoutMs: 0 }),
                    () => phone.waitGone('ok', { timeoutMs: 60001 }),
                    () => phone.waitGone('ok', { retries: 2 }),
                    () => phone.waitStable({ stableMs: 10 }),
                    () => phone.pressKey(''),
                    () => phone.pressKey('enter', 'extra'),
                    () => phone.releaseHid({ all: true }),
                ]) {
                    try { await call(); bad.push('accepted'); }
                    catch (e) { bad.push(e.code + ':' + e.nothingSent); }
                }
                await phone.waitFor('Continue', { timeoutMs: 2000 });
                await phone.waitGone('Loading');
                await phone.waitStable({ stableMs: 100, timeoutMs: 1000 });
                await phone.pressKey('enter');
                await phone.releaseHid();
                throw new Error(JSON.stringify({ bad, caps: phone.capabilities }));
            "#,
            "deadlineMs": now_ms() + 5000
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "failed", "{out}");
        let methods: Vec<&str> = out["journal"]
            .as_array()
            .expect("journal")
            .iter()
            .filter_map(|entry| entry["method"].as_str())
            .collect();
        assert_eq!(
            methods,
            vec![
                "phone_bind",
                "phone_wait_for",
                "phone_wait_gone",
                "phone_wait_stable",
                "phone_press_key",
                "phone_release_hid"
            ],
            "{out}"
        );
        let text = out.to_string();
        assert_eq!(text.matches("invalid_argument:true").count(), 8, "{out}");
        assert!(!text.contains("accepted"), "{out}");
        for cap in [
            "pressKey",
            "waitFor",
            "waitGone",
            "waitStable",
            "releaseHid",
        ] {
            assert!(text.contains(cap), "capabilities lists {cap}: {out}");
        }
    }

    #[test]
    fn screen_phone_wait_auth_sends_its_wire_method_and_checks_args() {
        let mut engine = Engine::new(0).unwrap();
        let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
        let phone_ref = json!({
            "kind": "phone",
            "environmentId": "env",
            "runId": "r1",
            "turnId": "t1",
            "id": "phone-1",
            "generation": 1
        });
        let replies = [
            json!({"t":"reply","cellId":"c-wa","callId":1,"result":{"v":{"deviceId":"sim-1","targetRef":phone_ref}}}),
            json!({"t":"reply","cellId":"c-wa","callId":2,"result":{"v":{"authenticated":true}}}),
        ]
        .iter()
        .map(|reply| format!("{reply}\n"))
        .collect::<String>();
        let mut input = Input::from_bytes(replies.into_bytes());
        let frame = json!({
            "runId": "r1",
            "turnId": "t1",
            "cellId": "c-wa",
            "code": r#"
                const phone = await screen.phone('sim-1');
                const bad = [];
                for (const call of [
                    () => phone.waitAuth(),
                    () => phone.waitAuth('   '),
                    () => phone.waitAuth('line\nbreak'),
                    () => phone.waitAuth('x'.repeat(201)),
                    () => phone.waitAuth('Unlock', { timeoutMs: 999 }),
                    () => phone.waitAuth('Unlock', { timeoutMs: 120001 }),
                    () => phone.waitAuth('Unlock', { resumeToken: 'wrt_x' }),
                ]) {
                    try { await call(); bad.push('accepted'); }
                    catch (e) { bad.push(e.code + ':' + e.nothingSent); }
                }
                const done = await phone.waitAuth(' Unlock with Face ID ', { timeoutMs: 30000 });
                return { bad, done, caps: phone.capabilities };
            "#,
            "deadlineMs": now_ms() + 5000
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(out["status"], "completed", "{out}");
        let methods: Vec<&str> = out["journal"]
            .as_array()
            .expect("journal")
            .iter()
            .filter_map(|entry| entry["method"].as_str())
            .collect();
        assert_eq!(methods, vec!["phone_bind", "phone_wait_auth"], "{out}");
        assert_eq!(
            out["value"]["bad"],
            json!(vec!["invalid_argument:true"; 7]),
            "{out}"
        );
        assert_eq!(out["value"]["done"]["authenticated"], json!(true));
        assert!(
            out["value"]["caps"]
                .as_array()
                .is_some_and(|caps| caps.contains(&json!("waitAuth"))),
            "{out}"
        );
    }
}
