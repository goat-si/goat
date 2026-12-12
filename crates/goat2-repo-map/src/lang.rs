//! Language detection by file name and the tree-sitter grammar of each parsed language.

use std::path::Path;

/// A source language the map reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Rust,
    TypeScript,
    /// TSX, and JavaScript/JSX (the TSX grammar parses both).
    Tsx,
    Swift,
    Kotlin,
    Go,
    Python,
    /// Markdown headings.
    Markdown,
    /// A keyword outline for other code (Java, C/C++, C#, Ruby, PHP, Scala, Dart, Lua, shell, ...).
    Outline,
}

impl Lang {
    /// The language of `path`, or `None` when the map does not read it.
    pub fn of(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
        Some(match ext.as_str() {
            "rs" => Self::Rust,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" | "js" | "jsx" | "mjs" | "cjs" => Self::Tsx,
            "swift" => Self::Swift,
            "kt" | "kts" => Self::Kotlin,
            "go" => Self::Go,
            "py" | "pyi" => Self::Python,
            "md" | "markdown" | "mdx" => Self::Markdown,
            "java" | "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "cs" | "rb" | "php"
            | "scala" | "dart" | "lua" | "sh" | "bash" | "zsh" | "ex" | "exs" | "zig" | "m"
            | "mm" | "proto" | "groovy" => Self::Outline,
            _ => return None,
        })
    }

    /// The tree-sitter grammar, for the parsed languages.
    pub(crate) fn grammar(self) -> Option<tree_sitter::Language> {
        Some(match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::Swift => tree_sitter_swift::LANGUAGE.into(),
            Self::Kotlin => tree_sitter_kotlin_ng::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Markdown | Self::Outline => return None,
        })
    }

    /// Node kinds whose text is an identifier use (a reference when it is not a definition's name).
    pub(crate) fn identifier_kinds(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &["identifier", "type_identifier", "field_identifier"],
            Self::TypeScript | Self::Tsx => &[
                "identifier",
                "type_identifier",
                "property_identifier",
                "shorthand_property_identifier",
            ],
            Self::Swift => &["simple_identifier", "type_identifier"],
            Self::Kotlin => &["identifier"],
            Self::Go => &["identifier", "type_identifier", "field_identifier"],
            Self::Python => &["identifier"],
            Self::Markdown | Self::Outline => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_by_extension() {
        for (name, lang) in [
            ("a.rs", Some(Lang::Rust)),
            ("a.d.ts", Some(Lang::TypeScript)),
            ("A.TSX", Some(Lang::Tsx)),
            ("a.mjs", Some(Lang::Tsx)),
            ("a.swift", Some(Lang::Swift)),
            ("build.gradle.kts", Some(Lang::Kotlin)),
            ("a.go", Some(Lang::Go)),
            ("a.pyi", Some(Lang::Python)),
            ("README.md", Some(Lang::Markdown)),
            ("App.java", Some(Lang::Outline)),
            ("Cargo.lock", None),
            ("data.json", None),
            ("Makefile", None),
        ] {
            assert_eq!(Lang::of(Path::new(name)), lang, "{name}");
        }
    }

    #[test]
    fn every_grammar_loads() {
        for lang in [
            Lang::Rust,
            Lang::TypeScript,
            Lang::Tsx,
            Lang::Swift,
            Lang::Kotlin,
            Lang::Go,
            Lang::Python,
        ] {
            let mut parser = tree_sitter::Parser::new();
            parser.set_language(&lang.grammar().unwrap()).unwrap();
        }
    }
}
