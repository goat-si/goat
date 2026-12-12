//! Definitions and references of one file.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// What a definition is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DefKind {
    Function,
    Method,
    Struct,
    Class,
    Enum,
    Union,
    Trait,
    Interface,
    Protocol,
    Impl,
    Extension,
    Module,
    Const,
    Static,
    Type,
    Macro,
    Object,
    Variable,
    Heading,
}

/// One definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Def {
    pub name: String,
    pub kind: DefKind,
    /// 1-based first line.
    pub line: u32,
    /// 1-based last line.
    pub end_line: u32,
    /// The declaration up to its body or value, whitespace folded.
    pub signature: String,
    /// Index of the enclosing definition in the same file (an impl, class, trait, ...).
    pub parent: Option<u32>,
    /// Whether the name defines a symbol other files can reference (impl and extension blocks do not).
    pub graph: bool,
}

/// The tags of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTags {
    pub defs: Vec<Def>,
    /// Identifier references by name, sorted, with their counts.
    pub refs: Vec<(String, u32)>,
}

/// Extracts the tags of `source`, picking the language by `path`'s extension.
pub fn extract(path: &Path, source: &[u8]) -> FileTags {
    let _ = (path, source);
    FileTags::default()
}
