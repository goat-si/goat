//! Redaction of a child's output while it is read, one pipe at a time.
//!
//! A secret can be split over two reads, so a chunk cannot be redacted alone. The redactor keeps what
//! it has not released and cuts only where that cannot matter: at a line end, at least one window
//! before the end of what was read, and only when redacting both sides apart gives the same text as
//! redacting them together. Nothing it returns has skipped the literal secrets or the caller's rules.

/// What replaces a literal secret.
const REPLACEMENT: &[u8] = b"[REDACTED]";
/// Written once in place of everything from a point on that could not be split safely.
const WITHHELD: &[u8] = b"[output withheld: it could not be checked for secrets]\n";
/// Smallest window kept back, longer than any single-line token a rule recognises by its start.
const MIN_WINDOW_BYTES: usize = 4096;
/// Most output held while no safe cut exists.
const MAX_HELD_BYTES: usize = 1024 * 1024;
/// Earlier line ends tried when the last one splits a match.
const CUT_ATTEMPTS: usize = 8;

/// Replaces secrets a pattern recognises in complete text.
pub type RedactText = Box<dyn Fn(&str) -> String + Send>;

/// Streaming redactor of one pipe. `Debug` shows sizes only.
pub struct StreamingPipeRedactor {
    /// Longest first, so a secret that contains another is replaced whole.
    literals: Vec<Vec<u8>>,
    redact_text: RedactText,
    window: usize,
    held: Vec<u8>,
    /// Held size below which looking for a cut again is pointless.
    next_try: usize,
    withheld: bool,
}

impl std::fmt::Debug for StreamingPipeRedactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamingPipeRedactor")
            .field("literals", &self.literals.len())
            .field("window", &self.window)
            .field("held", &self.held.len())
            .finish_non_exhaustive()
    }
}

impl StreamingPipeRedactor {
    /// `literals` are replaced wherever they appear. `window` is raised to the longest of them and to
    /// 4096 bytes; pass more when `redact_text` knows longer secrets.
    pub fn new(
        literals: impl IntoIterator<Item = Vec<u8>>,
        window: usize,
        redact_text: RedactText,
    ) -> Self {
        let mut literals: Vec<Vec<u8>> = literals.into_iter().filter(|l| !l.is_empty()).collect();
        literals.sort_by_key(|literal| std::cmp::Reverse(literal.len()));
        let window = window
            .max(literals.first().map_or(0, Vec::len))
            .max(MIN_WINDOW_BYTES);
        Self {
            literals,
            redact_text,
            window,
            held: Vec::new(),
            next_try: window,
            withheld: false,
        }
    }

    /// Take what was read and return the output that is safe to store or show now.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<u8> {
        if self.withheld {
            return Vec::new();
        }
        append_wiping(&mut self.held, chunk);
        if self.held.len() <= self.next_try {
            return Vec::new();
        }
        if let Some((cut, released)) = self.find_cut() {
            let rest = self.held[cut..].to_vec();
            wipe(&mut self.held);
            self.held = rest;
            self.next_try = self.window.max(self.held.len()) + self.window / 4;
            return released;
        }
        if self.held.len() > MAX_HELD_BYTES {
            wipe(&mut self.held);
            self.held = Vec::new();
            self.withheld = true;
            return WITHHELD.to_vec();
        }
        // Grows with what is held, so the total work stays proportional to the output.
        self.next_try = self.held.len() + (self.held.len() / 4).max(self.window / 4);
        Vec::new()
    }

    /// The end of the stream: return everything still held, redacted.
    pub fn finish(self) -> Vec<u8> {
        self.redact(&self.held)
    }

    fn find_cut(&self) -> Option<(usize, Vec<u8>)> {
        let mut limit = self.held.len().checked_sub(self.window)?;
        // Redacted only once a cut is possible.
        let mut whole = None;
        for _ in 0..CUT_ATTEMPTS {
            let mut cut = self.held[..limit].iter().rposition(|&b| b == b'\n')? + 1;
            if let Some(open) = open_key_block(&self.held[..cut]) {
                cut = open;
            }
            if cut == 0 {
                return None;
            }
            let whole = whole.get_or_insert_with(|| self.redact(&self.held));
            let mut apart = self.redact(&self.held[..cut]);
            let released = apart.len();
            apart.extend(self.redact(&self.held[cut..]));
            if apart == *whole {
                apart.truncate(released);
                return Some((cut, apart));
            }
            limit = cut - 1;
        }
        None
    }

    fn redact(&self, bytes: &[u8]) -> Vec<u8> {
        let mut plain = Vec::with_capacity(bytes.len());
        let mut rest = bytes;
        while let Some((&first, tail)) = rest.split_first() {
            if let Some(literal) = self.literals.iter().find(|l| rest.starts_with(l)) {
                plain.extend_from_slice(REPLACEMENT);
                rest = &rest[literal.len()..];
            } else {
                plain.push(first);
                rest = tail;
            }
        }
        // Bytes that are not text pass through; the rules see the text around them.
        let mut out = Vec::with_capacity(plain.len());
        for part in plain.utf8_chunks() {
            out.extend_from_slice((self.redact_text)(part.valid()).as_bytes());
            out.extend_from_slice(part.invalid());
        }
        wipe(&mut plain);
        out
    }
}

impl Drop for StreamingPipeRedactor {
    fn drop(&mut self) {
        wipe(&mut self.held);
        self.literals.iter_mut().for_each(|literal| wipe(literal));
    }
}

/// The start of the line with a `-----BEGIN` that has no `-----END` yet. Its body can be longer than any
/// window and looks like plain text without the header.
fn open_key_block(bytes: &[u8]) -> Option<usize> {
    let last = |needle: &[u8]| bytes.windows(needle.len()).rposition(|w| w == needle);
    let begin = last(b"-----BEGIN")?;
    if last(b"-----END").is_some_and(|end| end > begin) {
        return None;
    }
    let line = bytes[..begin].iter().rposition(|&b| b == b'\n');
    Some(line.map_or(0, |at| at + 1))
}

/// Append without leaving a copy of the old content behind when the buffer has to move.
fn append_wiping(buffer: &mut Vec<u8>, more: &[u8]) {
    if buffer.capacity() - buffer.len() < more.len() {
        let mut bigger = Vec::with_capacity((buffer.len() + more.len()) * 2);
        bigger.extend_from_slice(buffer);
        wipe(buffer);
        *buffer = bigger;
    }
    buffer.extend_from_slice(more);
}

fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(&mut *bytes);
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
#[path = "stream_redact_tests.rs"]
mod tests;
