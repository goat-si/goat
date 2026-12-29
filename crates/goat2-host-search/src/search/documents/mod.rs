//! Text of the PDF, DOCX, XLSX and PPTX files threads carry, in the thread search index.
//!
//! - **What is read:** a file attached to a message, and a file under the thread's folder that a
//!   finished message names ([source]).
//! - **Where it is read:** in a short-lived process of its own, `goat2-host --document-text-worker`
//!   ([worker]), which gets the open file as its stdin and never a path. It limits its own memory
//!   and time, and every reader inside it is bounded. The host kills it at a deadline ([helper]).
//! - **Where the text goes:** into the index's message tables, in pieces under the message that
//!   carries the file ([queue]), so every matching rule of the search applies to it.

mod helper;
mod ooxml;
pub(super) mod queue;
pub(super) mod source;
#[cfg(test)]
mod tests;
pub mod worker;
mod xml;

use goat2_host_kit::pdf_text as pdf;
use std::io;

pub use helper::{WorkerCommand, install_self_exec_worker, installed_worker_command};

/// Largest file that is read.
pub const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
/// Most text kept of one file.
pub const MAX_TEXT_BYTES: usize = 256 * 1024;

/// The formats that are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocumentFormat {
    Pdf,
    Docx,
    Xlsx,
    Pptx,
}

impl DocumentFormat {
    pub const ALL: [Self; 4] = [Self::Pdf, Self::Docx, Self::Xlsx, Self::Pptx];

    /// The file extension, also the worker's argument and the stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Docx => "docx",
            Self::Xlsx => "xlsx",
            Self::Pptx => "pptx",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|format| format.as_str().eq_ignore_ascii_case(text))
    }

    /// The format a file name's extension says, else the one its MIME type says.
    pub fn of(name: &str, mime_type: &str) -> Option<Self> {
        let by_name = name
            .rsplit_once('.')
            .and_then(|(_, extension)| Self::parse(extension));
        by_name.or(match mime_type {
            "application/pdf" => Some(Self::Pdf),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
                Some(Self::Docx)
            }
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => Some(Self::Xlsx),
            "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
                Some(Self::Pptx)
            }
            _ => None,
        })
    }
}

/// Why a file gave no text.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
enum ReadError {
    /// Past a limit that a normal file does not reach.
    #[error("over a limit: {0}")]
    Limit(&'static str),
    #[error("the file has a password")]
    Encrypted,
    #[error("unreadable: {0}")]
    Malformed(&'static str),
}

impl From<io::Error> for ReadError {
    /// A limit a reader hit under the zip and buffer layers comes back out as itself.
    fn from(error: io::Error) -> Self {
        match error.downcast::<Self>() {
            Ok(own) => own,
            Err(_) => Self::Malformed("a part cannot be unpacked"),
        }
    }
}

/// The text of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Extracted {
    text: String,
    /// The file holds more than the limits let through.
    truncated: bool,
}

/// Collects text up to [MAX_TEXT_BYTES], without control characters and long runs of blank lines.
#[derive(Default)]
struct TextSink {
    out: String,
    truncated: bool,
}

impl TextSink {
    fn push(&mut self, text: &str) {
        for c in text.chars() {
            if self.truncated {
                return;
            }
            let c = match c {
                '\r' => '\n',
                '\n' | '\t' => c,
                c if c.is_control() => continue,
                c => c,
            };
            if c == '\n' {
                while self.out.ends_with(['\t', ' ']) {
                    self.out.pop();
                }
                if self.out.is_empty() || self.out.ends_with("\n\n") {
                    continue;
                }
            }
            if self.out.len() + c.len_utf8() > MAX_TEXT_BYTES {
                self.truncated = true;
                return;
            }
            self.out.push(c);
        }
    }

    fn full(&self) -> bool {
        self.truncated
    }

    /// Something was left out for another reason than the text limit.
    fn cut(&mut self) {
        self.truncated = true;
    }

    fn finish(self) -> Extracted {
        Extracted {
            text: self.out.trim().to_owned(),
            truncated: self.truncated,
        }
    }
}

/// Reads one whole file (inside the worker process).
fn extract(bytes: &[u8], format: DocumentFormat) -> Result<Extracted, ReadError> {
    if format != DocumentFormat::Pdf {
        return ooxml::extract(bytes, format);
    }
    let read = pdf::extract(bytes, false, MAX_INPUT_BYTES);
    match read.status {
        pdf::PdfStatus::Text => {
            let mut sink = TextSink::default();
            sink.push(&read.text);
            let mut text = sink.finish();
            text.truncated |= read.truncated;
            Ok(text)
        }
        pdf::PdfStatus::NoText => Ok(Extracted {
            text: String::new(),
            truncated: read.truncated,
        }),
        pdf::PdfStatus::Encrypted => Err(ReadError::Encrypted),
        pdf::PdfStatus::Unreadable => Err(ReadError::Malformed("no readable text in the PDF")),
    }
}
