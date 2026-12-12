//! Language detection.

/// A supported source language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Rust,
    TypeScript,
    Tsx,
    Swift,
    Kotlin,
    Go,
    Python,
    Markdown,
    Outline,
}
