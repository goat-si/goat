use super::*;

#[cfg(any(not(unix), test))]
use std::{
    collections::VecDeque,
    io::Write,
    sync::{Arc, Condvar, Mutex},
};

#[cfg(unix)]
pub(super) fn prepare_stdout() -> io::Result<()> {
    let flags = unsafe { libc::fcntl(1, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(1, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(any(not(unix), test))]
pub(super) struct OutputState {
    pub(super) queue: VecDeque<(u64, Vec<u8>)>,
    pub(super) enqueued_seq: u64,
    pub(super) flushed_seq: u64,
    pub(super) error: Option<io::ErrorKind>,
    pub(super) closed: bool,
}

/// Non-blocking deadline-aware framed writer backed by a dedicated writer thread and bounded
/// queue. Used on Windows (where stdout pipes cannot be `poll()`ed) and unit-tested cross-platform.
#[cfg(any(not(unix), test))]
pub(super) struct ChannelOutput {
    pub(super) state: Arc<(Mutex<OutputState>, Condvar)>,
    pub(super) capacity: usize,
}

#[cfg(any(not(unix), test))]
impl ChannelOutput {
    pub(super) const MAX_PENDING_FRAMES: usize = 16;

    pub(super) fn from_writer<W: Write + Send + 'static>(mut writer: W) -> Self {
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

    pub(super) fn send(&self, data: Vec<u8>, until: Option<Instant>) -> io::Result<()> {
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
pub(super) fn stdout_output() -> &'static ChannelOutput {
    STDOUT_OUTPUT.get_or_init(|| ChannelOutput::from_writer(io::stdout()))
}

#[cfg(not(unix))]
pub(super) fn prepare_stdout() -> io::Result<()> {
    let _ = stdout_output();
    Ok(())
}

pub(super) fn send(value: &Json) -> io::Result<()> {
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

pub(super) fn try_parse_buffered_frame(bytes: &mut Vec<u8>) -> io::Result<Option<Json>> {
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
pub(super) enum ReadChunk {
    Data(Vec<u8>),
    Eof,
    Err(io::Error),
}

/// Non-blocking deadline-aware framed reader backed by a dedicated reader thread and bounded
/// channel. Used on Windows (where stdin cannot be `poll()`ed) and unit-tested cross-platform.
#[cfg(any(not(unix), test))]
pub(super) struct ChannelInput {
    bytes: Vec<u8>,
    rx: std::sync::mpsc::Receiver<ReadChunk>,
}

#[cfg(any(not(unix), test))]
impl ChannelInput {
    pub(super) fn from_receiver(rx: std::sync::mpsc::Receiver<ReadChunk>) -> Self {
        Self {
            bytes: Vec::new(),
            rx,
        }
    }

    pub(super) fn from_reader<R: io::Read + Send + 'static>(mut reader: R) -> Self {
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

    pub(super) fn read(&mut self, until: Option<Instant>) -> io::Result<Option<Json>> {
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
pub(super) struct Input {
    bytes: Vec<u8>,
    #[cfg(test)]
    in_memory: bool,
}

#[cfg(unix)]
impl Input {
    pub(super) fn stdin() -> Self {
        Self {
            bytes: Vec::new(),
            #[cfg(test)]
            in_memory: false,
        }
    }

    pub(super) fn empty() -> Self {
        Self {
            bytes: Vec::new(),
            #[cfg(test)]
            in_memory: true,
        }
    }

    #[cfg(test)]
    pub(super) fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            in_memory: true,
        }
    }

    pub(super) fn read(&mut self, until: Option<Instant>) -> io::Result<Option<Json>> {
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
pub(super) struct Input {
    inner: ChannelInput,
    #[cfg(test)]
    _keep_tx: Option<std::sync::mpsc::SyncSender<ReadChunk>>,
}

#[cfg(not(unix))]
impl Input {
    pub(super) fn stdin() -> Self {
        Self {
            inner: ChannelInput::from_reader(io::stdin()),
            #[cfg(test)]
            _keep_tx: None,
        }
    }

    pub(super) fn empty() -> Self {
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
    pub(super) fn from_bytes(bytes: Vec<u8>) -> Self {
        let mut input = Self::empty();
        input.inner.bytes = bytes;
        input
    }

    pub(super) fn read(&mut self, until: Option<Instant>) -> io::Result<Option<Json>> {
        self.inner.read(until)
    }
}
