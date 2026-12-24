//! A small forward-only XML reader for the parts of an Office file: tags and text, nothing else.
//!
//! It holds one tag or one text run at a time, so a part of any length needs a fixed amount of
//! memory. A document type declaration is refused, so no entity can be defined: only the five
//! built-in names and character numbers are replaced.

use std::io::{BufRead, Read};

use super::ReadError;

/// Longest tag, comment or instruction.
const MAX_TAG_BYTES: usize = 64 * 1024;
/// Longest text between two tags (a spreadsheet cell holds at most 32,767 characters).
const MAX_RUN_BYTES: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// An opening tag: its name without the prefix, its attributes as written, and whether it
    /// closes itself.
    Start {
        name: String,
        attributes: String,
        empty: bool,
    },
    End(String),
    Text(String),
}

pub(super) struct Reader<R> {
    input: R,
    buf: Vec<u8>,
    /// The bytes read so far end with the `<` of the next tag.
    at_tag: bool,
    started: bool,
}

impl<R: BufRead> Reader<R> {
    pub(super) fn new(input: R) -> Self {
        Self {
            input,
            buf: Vec::new(),
            at_tag: false,
            started: false,
        }
    }

    /// The next tag or text; None at the end of the part.
    pub(super) fn next(&mut self) -> Result<Option<Event>, ReadError> {
        loop {
            if !self.at_tag {
                self.buf.clear();
                self.fill(b'<', MAX_RUN_BYTES)?;
                if !self.started {
                    self.started = true;
                    if self.buf.starts_with(&[0xfe, 0xff]) || self.buf.starts_with(&[0xff, 0xfe]) {
                        return Err(ReadError::Malformed("the part is not UTF-8"));
                    }
                    if self.buf.starts_with(&[0xef, 0xbb, 0xbf]) {
                        self.buf.drain(..3);
                    }
                }
                self.at_tag = self.buf.last() == Some(&b'<');
                if self.at_tag {
                    self.buf.pop();
                }
                if !self.buf.is_empty() {
                    return Ok(Some(Event::Text(unescape(&String::from_utf8_lossy(
                        &self.buf,
                    )))));
                }
                if !self.at_tag {
                    return Ok(None);
                }
            }
            self.at_tag = false;
            self.buf.clear();
            if let Some(event) = self.tag()? {
                return Ok(Some(event));
            }
        }
    }

    /// Reads up to and including `end`, or to the end of the part, at most `max` bytes in `buf`.
    fn fill(&mut self, end: u8, max: usize) -> Result<(), ReadError> {
        let room = (max + 1).saturating_sub(self.buf.len());
        self.input
            .by_ref()
            .take(room as u64)
            .read_until(end, &mut self.buf)?;
        if self.buf.len() > max {
            return Err(ReadError::Limit("a tag or text run is too long"));
        }
        Ok(())
    }

    /// The rest of a tag after its `<`; None for a comment or an instruction.
    fn tag(&mut self) -> Result<Option<Event>, ReadError> {
        self.close(|_| true)?;
        if self.buf.starts_with(b"?") {
            self.close(|b| b.ends_with(b"?>"))?;
            return Ok(None);
        }
        if self.buf.starts_with(b"!--") {
            self.close(|b| b.len() >= 6 && b.ends_with(b"-->"))?;
            return Ok(None);
        }
        if self.buf.starts_with(b"![CDATA[") {
            while !self.buf.ends_with(b"]]>") {
                self.more(MAX_RUN_BYTES)?;
            }
            let text = &self.buf[8..self.buf.len() - 3];
            return Ok(Some(Event::Text(
                String::from_utf8_lossy(text).into_owned(),
            )));
        }
        if self.buf.starts_with(b"!") {
            return Err(ReadError::Malformed("the part declares a document type"));
        }
        // A `>` inside a quoted attribute value does not end the tag.
        self.close(quotes_closed)?;
        self.buf.pop();
        let tag = String::from_utf8_lossy(&self.buf);
        if let Some(name) = tag.strip_prefix('/') {
            return Ok(Some(Event::End(local_name(name.trim()))));
        }
        let (body, empty) = match tag.strip_suffix('/') {
            Some(body) => (body, true),
            None => (&*tag, false),
        };
        let split = body.find(char::is_whitespace).unwrap_or(body.len());
        Ok(Some(Event::Start {
            name: local_name(&body[..split]),
            attributes: body[split..].to_owned(),
            empty,
        }))
    }

    /// Reads on to further `>`s until `done` accepts what was read.
    fn close(&mut self, done: impl Fn(&[u8]) -> bool) -> Result<(), ReadError> {
        while !self.buf.ends_with(b">") || !done(&self.buf) {
            self.more(MAX_TAG_BYTES)?;
        }
        Ok(())
    }

    fn more(&mut self, max: usize) -> Result<(), ReadError> {
        let before = self.buf.len();
        self.fill(b'>', max)?;
        if self.buf.len() == before {
            return Err(ReadError::Malformed("the part ends inside a tag"));
        }
        Ok(())
    }
}

fn quotes_closed(tag: &[u8]) -> bool {
    let mut open: Option<u8> = None;
    for &b in tag {
        match open {
            Some(q) if q == b => open = None,
            None if b == b'"' || b == b'\'' => open = Some(b),
            _ => {}
        }
    }
    open.is_none()
}

fn local_name(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_owned()
}

/// The value of attribute `name` (matched without its prefix) in a tag's attributes.
pub(super) fn attribute(attributes: &str, name: &str) -> Option<String> {
    let mut rest = attributes;
    loop {
        let eq = rest.find('=')?;
        let key = rest[..eq].trim();
        let value = rest[eq + 1..].trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let end = value[1..].find(quote)? + 1;
        if key.rsplit(':').next() == Some(name) {
            return Some(unescape(&value[1..end]));
        }
        rest = &value[end + 1..];
    }
}

fn unescape(text: &str) -> String {
    let Some(first) = text.find('&') else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..first]);
    let mut rest = &text[first..];
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // By bytes: the text after a short name may be cut inside a character.
        let decoded = rest
            .bytes()
            .take(12)
            .position(|b| b == b';')
            .and_then(|end| Some((entity(&rest[1..end])?, end + 1)));
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let digits = name.strip_prefix('#')?;
            let code = match digits.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => digits.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(xml: &str) -> Result<Vec<Event>, ReadError> {
        let mut reader = Reader::new(xml.as_bytes());
        let mut out = Vec::new();
        while let Some(event) = reader.next()? {
            out.push(event);
        }
        Ok(out)
    }

    #[test]
    fn tags_text_entities_comments_and_cdata() {
        let got = events(
            "\u{feff}<?xml version=\"1.0\"?><!-- a > b --><w:t xml:space='a>b'>5 &lt; 6 &#48;&#x31; &nope; é</w:t><x/><![CDATA[a<b>c]]>",
        )
        .unwrap();
        assert_eq!(
            got,
            vec![
                Event::Start {
                    name: "t".into(),
                    attributes: " xml:space='a>b'".into(),
                    empty: false
                },
                Event::Text("5 < 6 01 &nope; é".into()),
                Event::End("t".into()),
                Event::Start {
                    name: "x".into(),
                    attributes: String::new(),
                    empty: true
                },
                Event::Text("a<b>c".into()),
            ]
        );
    }

    #[test]
    fn a_document_type_a_cut_tag_and_an_endless_tag_are_refused() {
        assert!(matches!(
            events("<!DOCTYPE a [<!ENTITY b 'c'>]><a>&b;</a>"),
            Err(ReadError::Malformed(_))
        ));
        assert!(matches!(events("<a><b"), Err(ReadError::Malformed(_))));
        assert!(matches!(
            events(&format!("<a {}", "x".repeat(MAX_TAG_BYTES + 10))),
            Err(ReadError::Limit(_))
        ));
        assert!(matches!(
            events(&"x".repeat(MAX_RUN_BYTES + 10)),
            Err(ReadError::Limit(_))
        ));
    }

    #[test]
    fn an_entity_before_wide_characters_is_replaced() {
        for (xml, text) in [
            ("R&amp;D 예산 보고서", "R&D 예산 보고서"),
            ("Tom&apos;s café menu été", "Tom's café menu été"),
            ("&예산보고서;", "&예산보고서;"),
            ("a & 보", "a & 보"),
            ("&", "&"),
        ] {
            assert_eq!(unescape(xml), text);
        }
    }

    #[test]
    fn attributes_are_found_by_local_name() {
        let attrs = " r:id=\"rId1\" name = 'Q&amp;A' t=\"s\"";
        assert_eq!(attribute(attrs, "id").as_deref(), Some("rId1"));
        assert_eq!(attribute(attrs, "name").as_deref(), Some("Q&A"));
        assert_eq!(attribute(attrs, "t").as_deref(), Some("s"));
        assert_eq!(attribute(attrs, "x"), None);
    }
}
