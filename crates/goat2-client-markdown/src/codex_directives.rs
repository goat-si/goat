// Parity-Pair: packages/goat2-client/src/shared/codexArtifactTemplates.ts
//! Codex Markdown directives as ordinary Markdown: `:codex-file-citation{path="..."}` becomes a file link,
//! `:codex-followup[label]{prompt="..."}` its label, and `::artifact-template{...}` alone on a line a card.
//!
//! A port of `packages/shared/src/codexMarkdownDirectives.ts` (with `codexFileCitations.ts` and
//! `codexArtifactTemplates.ts`): the same input gives the same Markdown. Directives in code, raw HTML and image
//! text, citations inside links, and malformed directives stay as written.
//!
//! These functions take a whole message, before [crate::parse] or [crate::MarkdownStream].

pub(crate) mod syntax;

use crate::block::{Dialect, Kind};
use crate::inline::source::{TextDirective, inline_texts, parse_source, scan};
use crate::span::{Span, Utf16Index};
use std::fmt::Write;
use syntax::{Attributes, directive_tail, js_trim};

const FILE_CITATION: &str = "codex-file-citation";
const FOLLOW_UP: &str = "codex-followup";
const ARTIFACT_TEMPLATE: &str = "artifact-template";

/// A directive that is shown as something other than its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexDirective {
    pub source: Span,
    pub kind: CodexDirectiveKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodexDirectiveKind {
    FileCitation(CodexFileCitation),
    /// A suggested reply. `label`: the source range of its Markdown label.
    FollowUp {
        label: Span,
    },
    ArtifactTemplate(CodexArtifactTemplate),
}

/// A file the agent cites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexFileCitation {
    pub path: String,
    /// The path as a link destination, with `#L<line>` when there is a line.
    pub href: String,
    /// The file name.
    pub label: String,
    pub line_range_start: Option<u64>,
}

impl CodexFileCitation {
    fn from_attributes(attributes: &Attributes) -> Option<Self> {
        let path = js_trim(attributes.get("path")?);
        if path.is_empty() {
            return None;
        }
        let line_range_start = attributes
            .get("line_range_start")
            .and_then(positive_integer);
        let mut href = destination_path(path);
        if let Some(line) = line_range_start {
            let _ = write!(href, "#L{line}");
        }
        let slashed = path.replace('\\', "/");
        let trimmed = slashed.trim_end_matches('/');
        let label = match trimmed.rsplit('/').next() {
            Some(name) if !name.is_empty() => name,
            _ => "File",
        };
        Some(Self {
            path: path.to_string(),
            href,
            label: label.to_string(),
            line_range_start,
        })
    }

    /// The citation as a Markdown link.
    pub fn markdown(&self) -> String {
        let mut out = String::from("[");
        for c in self.label.chars() {
            if matches!(
                c,
                '\\' | '[' | ']' | '*' | '_' | '`' | '~' | '<' | '&' | '|'
            ) {
                out.push('\\');
            }
            out.push(c);
        }
        out.push_str("](<");
        for c in self.href.chars() {
            match c {
                '\\' => out.push_str("%5C"),
                '&' => out.push_str("%26"),
                '<' => out.push_str("%3C"),
                '>' => out.push_str("%3E"),
                '|' => out.push_str("%7C"),
                '\r' => out.push_str("%0D"),
                '\n' => out.push_str("%0A"),
                _ => out.push(c),
            }
        }
        out.push_str(">)");
        out
    }
}

fn destination_path(path: &str) -> String {
    let escaped = path
        .replace('%', "%25")
        .replace('#', "%23")
        .replace('?', "%3F");
    // `//host/share` is a Windows network path; as a URL it would name a web host.
    let is_slash = |c: char| matches!(c, '/' | '\\');
    let is_network = path.strip_prefix("//").is_some_and(|rest| {
        rest.find(is_slash).is_some_and(|host| {
            host > 0
                && rest[host + 1..]
                    .chars()
                    .next()
                    .is_some_and(|c| !is_slash(c))
        })
    });
    if is_network {
        format!("\\\\{}", escaped[2..].replace('/', "\\"))
    } else {
        escaped
    }
}

/// A positive safe integer, read like JavaScript's `Number(value)` (`12.0`, `1e2` and `0x10` count).
fn positive_integer(value: &str) -> Option<u64> {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    let value = js_trim(value);
    let radix = match value.get(..2) {
        Some("0x" | "0X") => Some(16),
        Some("0o" | "0O") => Some(8),
        Some("0b" | "0B") => Some(2),
        _ => None,
    };
    let number = if let Some(radix) = radix {
        let digits = &value[2..];
        if digits.starts_with('+') {
            return None;
        }
        // Anything above 64 bits is not a safe integer either.
        u64::from_str_radix(digits, radix).ok()? as f64
    } else if value
        .bytes()
        .all(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.' | b'e' | b'E'))
    {
        value.parse::<f64>().ok()?
    } else {
        return None;
    };
    (number.fract() == 0.0 && (1.0..=MAX_SAFE_INTEGER).contains(&number)).then_some(number as u64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodexArtifactTemplateKind {
    Document,
    Presentation,
    Spreadsheet,
    Site,
    GoogleDocs,
    GoogleSlides,
    GoogleSheets,
    Image,
    Email,
    Slack,
}

impl CodexArtifactTemplateKind {
    const ALL: [Self; 10] = [
        Self::Document,
        Self::Presentation,
        Self::Spreadsheet,
        Self::Site,
        Self::GoogleDocs,
        Self::GoogleSlides,
        Self::GoogleSheets,
        Self::Image,
        Self::Email,
        Self::Slack,
    ];

    /// The `artifact_kind` attribute.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Presentation => "presentation",
            Self::Spreadsheet => "spreadsheet",
            Self::Site => "site",
            Self::GoogleDocs => "google-docs",
            Self::GoogleSlides => "google-slides",
            Self::GoogleSheets => "google-sheets",
            Self::Image => "image",
            Self::Email => "email",
            Self::Slack => "slack",
        }
    }

    /// What a card says the template is.
    pub fn presentation_label(self) -> &'static str {
        match self {
            Self::Document => "Document template",
            Self::Presentation => "Presentation template",
            Self::Spreadsheet => "Spreadsheet template",
            Self::Site => "Site template",
            Self::GoogleDocs => "Google Doc template",
            Self::GoogleSlides => "Google Slides template",
            Self::GoogleSheets => "Google Sheet template",
            Self::Image => "Image template",
            Self::Email => "Email template",
            Self::Slack => "Slack template",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodexArtifactTemplateGalleryKind {
    Imagegen,
    ProductDesign,
}

impl CodexArtifactTemplateGalleryKind {
    /// The `gallery_kind` attribute.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Imagegen => "imagegen",
            Self::ProductDesign => "product-design",
        }
    }
}

/// A template skill the agent offers as a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexArtifactTemplate {
    pub artifact_kind: CodexArtifactTemplateKind,
    pub display_name: String,
    pub gallery_kind: Option<CodexArtifactTemplateGalleryKind>,
    pub skill_directory: String,
    pub skill_name: String,
}

impl CodexArtifactTemplate {
    fn from_attributes(attributes: &Attributes) -> Option<Self> {
        let kind = attributes.get("artifact_kind")?;
        let artifact_kind = CodexArtifactTemplateKind::ALL
            .into_iter()
            .find(|known| known.as_str() == kind)?;
        let gallery_kind = match attributes.get("gallery_kind") {
            None => None,
            Some("imagegen") => Some(CodexArtifactTemplateGalleryKind::Imagegen),
            Some("product-design") => Some(CodexArtifactTemplateGalleryKind::ProductDesign),
            Some(_) => return None,
        };
        let display_name = js_trim(attributes.get("display_name")?);
        let skill_directory = attributes.get("skill_directory")?;
        let skill_name = attributes.get("skill_name")?;
        if display_name.is_empty()
            || !is_absolute_directory(skill_directory)
            || !skill_name.starts_with("artifact-template-")
        {
            return None;
        }
        Some(Self {
            artifact_kind,
            display_name: display_name.to_string(),
            gallery_kind,
            skill_directory: skill_directory.to_string(),
            skill_name: skill_name.to_string(),
        })
    }
}

/// A POSIX path, a Windows drive path, or a network path with a host and a share.
fn is_absolute_directory(path: &str) -> bool {
    let network = |separator: char| {
        path.strip_prefix(separator)
            .and_then(|rest| rest.strip_prefix(separator))
            .and_then(|rest| rest.split_once(separator))
            .is_some_and(|(host, share)| {
                !host.is_empty() && !share.starts_with(separator) && !share.is_empty()
            })
    };
    let b = path.as_bytes();
    (b.first() == Some(&b'/') && b.get(1) != Some(&b'/'))
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
        || network('/')
        || network('\\')
}

/// True for a line that is one `::artifact-template` directive, well-formed or not. The line starts at its first
/// non-blank character.
pub(crate) fn is_artifact_directive_line(line: &str) -> bool {
    artifact_directive_attributes(line).is_some()
}

fn artifact_directive_attributes(line: &str) -> Option<Attributes> {
    if !line.strip_prefix("::")?.starts_with(ARTIFACT_TEMPLATE) {
        return None;
    }
    let tail = directive_tail(line, 2 + ARTIFACT_TEMPLATE.len(), true)?;
    line[tail.end..]
        .trim_matches([' ', '\t'])
        .is_empty()
        .then_some(tail.attributes)
}

/// Every directive that is shown as something else, in source order.
pub fn find_codex_directives(markdown: &str) -> Vec<CodexDirective> {
    let has = |name: &str| markdown.contains(name);
    if !has(":codex-file-citation") && !has(":codex-followup") && !has("::artifact-template") {
        return Vec::new();
    }
    let mut utf16 = Utf16Index::default();
    utf16.extend(markdown);
    let parser = parse_source(markdown, Dialect::Codex);
    let (texts, definitions) = inline_texts(&parser.nodes, markdown, Dialect::Codex);
    let mut found = Vec::new();
    for text in &texts {
        let content = &text.content;
        let scanned = scan(
            &content.text,
            text.start,
            &definitions,
            &[FILE_CITATION, FOLLOW_UP],
        );
        let span =
            |from: usize, to: usize| utf16.span(content.map_start(from), content.map_end(to));
        found.extend(scanned.directives.iter().filter_map(|directive| {
            Some(CodexDirective {
                source: span(directive.start, directive.tail.end),
                kind: shown_as(directive, &content.text, span)?,
            })
        }));
    }
    for node in &parser.nodes {
        if node.kind == Kind::ArtifactDirective
            && let Some(line) = node.lines.first()
            && let Some(template) = artifact_directive_attributes(&markdown[line.start..line.end])
                .and_then(|attributes| CodexArtifactTemplate::from_attributes(&attributes))
        {
            found.push(CodexDirective {
                source: utf16.span(line.start, line.end),
                kind: CodexDirectiveKind::ArtifactTemplate(template),
            });
        }
    }
    found.sort_by_key(|directive| directive.source.byte_start);
    found
}

fn shown_as(
    directive: &TextDirective,
    text: &str,
    span: impl Fn(usize, usize) -> Span,
) -> Option<CodexDirectiveKind> {
    let attributes = &directive.tail.attributes;
    if directive.name == FILE_CITATION {
        if directive.in_link {
            return None;
        }
        return CodexFileCitation::from_attributes(attributes)
            .map(CodexDirectiveKind::FileCitation);
    }
    let (mut from, to) = directive.tail.label?;
    if !directive.label_shows || js_trim(attributes.get("prompt")?).is_empty() {
        return None;
    }
    // Blanks that end an empty first line are not part of the label, unless they make a hard break.
    let label = &text[from..to];
    let rest = label.trim_start_matches([' ', '\t']);
    let blanks = &label[..label.len() - rest.len()];
    if rest.starts_with(['\n', '\r']) && (blanks.contains('\t') || blanks.len() < 2) {
        from += blanks.len();
    }
    // Neither is the indentation of a blank last line.
    let label = &text[from..to];
    let last_line = label.trim_end_matches([' ', '\t']);
    let to = if last_line.ends_with(['\n', '\r']) {
        from + last_line.len()
    } else {
        to
    };
    Some(CodexDirectiveKind::FollowUp {
        label: span(from, to),
    })
}

fn slice(markdown: &str, span: Span) -> &str {
    &markdown[span.byte_start as usize..span.byte_end as usize]
}

/// `markdown` with every directive replaced; None keeps the source.
fn replaced(markdown: &str, replacement: impl Fn(&CodexDirectiveKind) -> Option<String>) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut copied = 0;
    for directive in find_codex_directives(markdown) {
        let Some(text) = replacement(&directive.kind) else {
            continue;
        };
        out.push_str(&markdown[copied..directive.source.byte_start as usize]);
        out.push_str(&text);
        copied = directive.source.byte_end as usize;
    }
    out.push_str(&markdown[copied..]);
    out
}

/// File citations as links and follow-ups as their labels, for the renderer. Artifact templates stay: split
/// them off with [split_codex_artifact_template_markdown].
pub fn render_codex_inline_directives_as_markdown(markdown: &str) -> String {
    replaced(markdown, |kind| match kind {
        CodexDirectiveKind::FileCitation(citation) => Some(citation.markdown()),
        CodexDirectiveKind::FollowUp { label } => Some(slice(markdown, *label).to_string()),
        CodexDirectiveKind::ArtifactTemplate(_) => None,
    })
}

/// The Markdown to copy: what the chips and cards show in place of every directive.
pub fn render_codex_directives_for_copy(markdown: &str) -> String {
    replaced(markdown, |kind| {
        Some(match kind {
            CodexDirectiveKind::FileCitation(citation) => citation.markdown(),
            CodexDirectiveKind::FollowUp { label } => slice(markdown, *label).to_string(),
            CodexDirectiveKind::ArtifactTemplate(template) => format!(
                "{} ({})",
                template.display_name,
                template.artifact_kind.presentation_label()
            ),
        })
    })
}

/// A stretch of a message: Markdown, or a template card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodexMarkdownSegment {
    Markdown {
        markdown: String,
        source: Span,
    },
    ArtifactTemplate {
        template: CodexArtifactTemplate,
        source: Span,
    },
}

/// Splits a message at its template cards. A message without cards is one segment.
pub fn split_codex_artifact_template_markdown(markdown: &str) -> Vec<CodexMarkdownSegment> {
    let mut utf16 = Utf16Index::default();
    utf16.extend(markdown);
    let text = |from: usize, to: usize| CodexMarkdownSegment::Markdown {
        markdown: markdown[from..to].to_string(),
        source: utf16.span(from, to),
    };
    let mut segments = Vec::new();
    let mut copied = 0;
    for directive in find_codex_directives(markdown) {
        let CodexDirectiveKind::ArtifactTemplate(template) = directive.kind else {
            continue;
        };
        let start = directive.source.byte_start as usize;
        if start > copied {
            segments.push(text(copied, start));
        }
        copied = directive.source.byte_end as usize;
        segments.push(CodexMarkdownSegment::ArtifactTemplate {
            template,
            source: directive.source,
        });
    }
    if copied < markdown.len() || segments.is_empty() {
        segments.push(text(copied, markdown.len()));
    }
    segments
}
