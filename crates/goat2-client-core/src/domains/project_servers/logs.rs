//! The end of a server's output as plain text. The host cuts and redacts it. Here the terminal's control sequences go and the length
//! is bounded once more, so a long line cannot stall a phone.

use std::collections::VecDeque;
use std::iter::Peekable;
use std::str::Chars;

use serde::{Deserialize, Serialize};

use super::{ProjectServersError, read};

/// The most lines that are kept.
pub const LOG_LINES: usize = 500;
/// The most bytes that are kept.
pub const LOG_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectServerLogs {
    pub text: String,
    /// The start was left out here.
    pub is_cut: bool,
}

/// The output of a `project_server_logs` answer.
pub fn project_server_logs(reply_json: &str) -> Result<ProjectServerLogs, ProjectServersError> {
    #[derive(Deserialize)]
    struct Reply {
        logs: String,
    }
    let reply: Reply = read("the reply", reply_json).map_err(ProjectServersError::InvalidReply)?;
    let mut kept = Lines::default();
    let mut line = String::new();
    // After a carriage return the next character starts the line anew, as a progress bar does.
    let mut overwrites = false;
    let mut chars = reply.logs.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => {
                kept.push(std::mem::take(&mut line));
                overwrites = false;
            }
            '\r' => overwrites = true,
            '\u{8}' => {
                line.pop();
            }
            '\u{1b}' => skip_sequence(&mut chars),
            c if c.is_control() && c != '\t' => {}
            c => {
                if std::mem::take(&mut overwrites) {
                    line.clear();
                }
                line.push(c);
            }
        }
    }
    if !line.is_empty() {
        kept.push(line);
    }
    Ok(kept.finish())
}

/// A ring of the last lines.
#[derive(Default)]
struct Lines {
    lines: VecDeque<String>,
    /// With a line break for each line.
    bytes: usize,
    is_cut: bool,
}

impl Lines {
    fn push(&mut self, mut line: String) {
        if line.len() >= LOG_BYTES {
            let mut start = line.len() - (LOG_BYTES - 1);
            while !line.is_char_boundary(start) {
                start += 1;
            }
            line.drain(..start);
            self.is_cut = true;
        }
        self.bytes += line.len() + 1;
        self.lines.push_back(line);
        while self.lines.len() > LOG_LINES || self.bytes > LOG_BYTES {
            let Some(oldest) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= oldest.len() + 1;
            self.is_cut = true;
        }
    }

    fn finish(self) -> ProjectServerLogs {
        ProjectServerLogs {
            text: Vec::from(self.lines).join("\n"),
            is_cut: self.is_cut,
        }
    }
}

/// Skips what follows an escape character. A sequence that does not end stops at the end of its line, so it hides no other line.
fn skip_sequence(chars: &mut Peekable<Chars<'_>>) {
    match chars.next_if(|c| !c.is_control()) {
        // Colors and cursor moves.
        Some('[') => {
            while chars.next_if(|c| (' '..='?').contains(c)).is_some() {}
            chars.next_if(|c| ('@'..='~').contains(c));
        }
        // Titles and links end with a bell or with ESC and a backslash.
        Some(']' | 'P' | 'X' | '^' | '_') => {
            while let Some(c) = chars.next_if(|c| *c != '\n') {
                if c == '\u{7}' {
                    return;
                }
                if c == '\u{1b}' {
                    chars.next_if(|c| *c == '\\');
                    return;
                }
            }
        }
        // Character sets and the like.
        Some(' '..='/') => {
            while chars.next_if(|c| (' '..='/').contains(c)).is_some() {}
            chars.next_if(|c| ('0'..='~').contains(c));
        }
        _ => {}
    }
}
