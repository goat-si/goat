//! One readable line out of an agent's raw error: no escape codes, stack frames or trace headers.

/// Characters of a cleaned failure.
const FAILURE_MAX_CHARS: usize = 160;

/// The line of `raw` that says what went wrong. None when it holds nothing but a stack trace.
pub fn clean_failure(raw: &str) -> Option<String> {
    let text = strip_controls(raw);
    let mut in_trace = false;
    for line in text.lines() {
        let indented = line.starts_with([' ', '\t']);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if is_trace_header(line) {
            in_trace = true;
            continue;
        }
        // The indented lines of a trace are frames and the source they quote.
        if is_frame(line) || (in_trace && indented) {
            continue;
        }
        let line = cut_inline_frames(line);
        let words: Vec<&str> = line.split_whitespace().collect();
        if !words.is_empty() {
            return Some(shorten(&words.join(" ")));
        }
    }
    None
}

fn shorten(text: &str) -> String {
    if text.chars().count() <= FAILURE_MAX_CHARS {
        return text.to_owned();
    }
    let kept: String = text.chars().take(FAILURE_MAX_CHARS - 1).collect();
    format!("{}…", kept.trim_end())
}

/// Without terminal escape sequences and control characters. Line breaks and tabs stay.
fn strip_controls(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // CSI: parameters up to a final byte.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC: up to BEL or ESC \.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => out.push('\n'),
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// A line that announces a trace and says nothing about the error itself.
fn is_trace_header(line: &str) -> bool {
    line.starts_with("Traceback (most recent call last)")
        || line.eq_ignore_ascii_case("stack backtrace:")
        || line.eq_ignore_ascii_case("stack trace:")
        || (line.starts_with("goroutine ") && line.ends_with("]:"))
        || (line.starts_with("thread '") && line.contains("' panicked at "))
        || line.starts_with("note: run with `RUST_BACKTRACE")
}

/// One stack frame of JavaScript, Java, .NET, Python, Rust or Go.
fn is_frame(line: &str) -> bool {
    if let Some(place) = line.strip_prefix("at ") {
        return ends_with_position(place)
            || place.contains("node:internal")
            || (place.ends_with(')') && (place.contains(".java") || place.contains("(<")))
            || (place.contains(") in ") && place.contains(":line "));
    }
    if line.starts_with("File \"") && line.contains("\", line ") {
        return true;
    }
    if line.starts_with("... ") && line.ends_with(" more") {
        return true;
    }
    if line.starts_with("node:internal") || (line.starts_with('/') && line.contains(".go:")) {
        return true;
    }
    // "12: core::panicking::panic"
    line.split_once(": ").is_some_and(|(number, symbol)| {
        !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
            && symbol.contains("::")
            && !symbol.contains(' ')
    })
}

/// Ends with `:<line>` or `:<line>:<column>` after a file or address, maybe in parentheses.
fn ends_with_position(place: &str) -> bool {
    let place = place.strip_suffix(')').unwrap_or(place);
    let Some((file, last)) = place.rsplit_once(':') else {
        return false;
    };
    !last.is_empty()
        && last.bytes().all(|b| b.is_ascii_digit())
        && file.contains(['/', '\\', '.', '(', ':'])
}

/// `line` up to the first stack frame written behind the message on the same line.
fn cut_inline_frames(line: &str) -> &str {
    for (at, _) in line.match_indices(" at ") {
        let frame = &line[at + 1..];
        let end = match frame.find('(') {
            // "at name (file:1:2)", where a name is at most a few words ("async Object.run").
            Some(open) if frame[..open].split_whitespace().count() <= 4 => {
                frame.find(')').map_or(frame.len(), |close| close + 1)
            }
            _ => frame["at ".len()..]
                .find(' ')
                .map_or(frame.len(), |space| space + "at ".len()),
        };
        if is_frame(&frame[..end]) {
            return &line[..at];
        }
    }
    line
}
