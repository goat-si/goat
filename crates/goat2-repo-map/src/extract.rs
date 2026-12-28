//! Definitions and references of one file. Parsed languages walk their tree-sitter tree with the
//! per-language rules below; Markdown and the keyword outline are in [crate::outline].
//!
//! Rules every language shares: a function's body is not searched for definitions (closures, local
//! helpers and nested functions stay out), but every identifier in it still counts as a reference;
//! containers (impl/class/trait/interface/protocol/module/object) put their members under them; a
//! signature runs from the declaration to its body or value and never includes a value.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

use crate::lang::Lang;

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
    /// Whether the name defines a symbol other files can reference (impl and extension blocks and
    /// headings do not).
    pub graph: bool,
}

/// The tags of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTags {
    pub defs: Vec<Def>,
    /// Identifier references by name, sorted, with their counts.
    pub refs: Vec<(String, u32)>,
    /// Member accesses (`x.name`) by name, sorted, with their counts: weaker evidence, since the
    /// receiver's type is unknown (`x.map()` is rarely this repository's `map`).
    #[serde(default)]
    pub member_refs: Vec<(String, u32)>,
}

/// Most definitions kept per file.
const MAX_DEFS: usize = 5_000;
/// Most distinct referenced names kept per file.
const MAX_REFS: usize = 10_000;
/// Longest signature kept, in characters.
const MAX_SIGNATURE_CHARS: usize = 200;

/// Extracts the tags of `source`, picking the language by `path`'s extension (none: no tags).
pub fn extract(path: &Path, source: &[u8]) -> FileTags {
    match Lang::of(path) {
        Some(lang) => extract_lang(lang, source),
        None => FileTags::default(),
    }
}

/// Extracts the tags of `source` in `lang`.
pub(crate) fn extract_lang(lang: Lang, source: &[u8]) -> FileTags {
    match lang {
        Lang::Markdown => crate::outline::markdown(source),
        Lang::Outline => crate::outline::keywords(source),
        _ => parse(lang, source).unwrap_or_default(),
    }
}

thread_local! {
    /// One parser per language and thread, reused across files.
    static PARSERS: RefCell<Vec<(Lang, Parser)>> = const { RefCell::new(Vec::new()) };
}

fn parse(lang: Lang, source: &[u8]) -> Option<FileTags> {
    let grammar = lang.grammar()?;
    let tree = PARSERS.with(|parsers| {
        let mut parsers = parsers.borrow_mut();
        let index = match parsers.iter().position(|(l, _)| *l == lang) {
            Some(index) => index,
            None => {
                let mut parser = Parser::new();
                parser.set_language(&grammar).ok()?;
                parsers.push((lang, parser));
                parsers.len() - 1
            }
        };
        parsers[index].1.parse(source, None)
    })?;
    let mut walker = Walker {
        lang,
        src: source,
        defs: Vec::new(),
        refs: HashMap::new(),
        member_refs: HashMap::new(),
        names: HashSet::new(),
    };
    walker.run(tree.root_node());
    let sorted = |map: HashMap<&str, u32>| {
        let mut list: Vec<(String, u32)> =
            map.into_iter().map(|(n, c)| (n.to_owned(), c)).collect();
        list.sort();
        list
    };
    Some(FileTags {
        defs: walker.defs,
        refs: sorted(walker.refs),
        member_refs: sorted(walker.member_refs),
    })
}

/// A definition found at a node.
struct Spec<'t> {
    kind: DefKind,
    name: Name<'t>,
    signature: String,
    /// Members are listed under it.
    container: bool,
    /// A function-like body: no definitions are listed inside.
    body: bool,
    /// Other files can reference the name.
    graph: bool,
    /// Listed at all (a test module is walked for references only).
    record: bool,
}

enum Name<'t> {
    /// The name is this node's text; the node is not a reference.
    Node(Node<'t>),
    /// The name is this node's text, which still counts as a reference (impl/extension targets).
    Target(Node<'t>),
    Fixed(&'static str),
}

struct Walker<'s> {
    lang: Lang,
    src: &'s [u8],
    defs: Vec<Def>,
    refs: HashMap<&'s str, u32>,
    member_refs: HashMap<&'s str, u32>,
    /// Start bytes of definition names, which are not references.
    names: HashSet<usize>,
}

struct Frame<'t> {
    node: Node<'t>,
    /// The syntax parent, for telling member accesses apart.
    syntax_parent: Option<Node<'t>>,
    parent: Option<u32>,
    in_body: bool,
}

impl<'s> Walker<'s> {
    fn run(&mut self, root: Node<'_>) {
        let identifiers = self.lang.identifier_kinds();
        let mut stack = vec![Frame {
            node: root,
            syntax_parent: None,
            parent: None,
            in_body: false,
        }];
        let mut children = Vec::new();
        while let Some(Frame {
            node,
            syntax_parent,
            parent,
            in_body,
        }) = stack.pop()
        {
            let (mut child_parent, mut child_in_body) = (parent, in_body);
            if !in_body && let Some(spec) = self.classify(node, parent) {
                if spec.body {
                    child_in_body = true;
                }
                if spec.record
                    && let Some(index) = self.push_def(node, parent, spec)
                {
                    child_parent = Some(index);
                }
            }
            if identifiers.contains(&node.kind()) && !self.names.contains(&node.start_byte()) {
                let member = self.is_member(node, syntax_parent);
                self.reference(node, member);
            }
            let mut cursor = node.walk();
            children.clear();
            children.extend(node.children(&mut cursor));
            for child in children.drain(..).rev() {
                stack.push(Frame {
                    node: child,
                    syntax_parent: Some(node),
                    parent: child_parent,
                    in_body: child_in_body,
                });
            }
        }
    }

    /// Whether an identifier is the member name of an access (`x.name`, `.name`), whose target is
    /// unknown. Go's `pkg.Name` is how Go reaches other files, so Go selectors stay plain references.
    fn is_member(&self, node: Node<'_>, parent: Option<Node<'_>>) -> bool {
        match self.lang {
            Lang::Rust => node.kind() == "field_identifier",
            Lang::TypeScript | Lang::Tsx => node.kind() == "property_identifier",
            // `x.name`, `.name` and `case .name`, but not the end of a `...` range.
            Lang::Swift => {
                let before = &self.src[..node.start_byte()];
                node.kind() == "simple_identifier"
                    && before.ends_with(b".")
                    && !before.ends_with(b"..")
            }
            // Every name after the receiver.
            Lang::Kotlin => parent.is_some_and(|p| {
                p.kind() == "navigation_expression" && p.start_byte() != node.start_byte()
            }),
            Lang::Python => parent.is_some_and(|p| {
                p.kind() == "attribute"
                    && p.child_by_field_name("attribute")
                        .is_some_and(|a| a.start_byte() == node.start_byte())
            }),
            Lang::Go | Lang::Markdown | Lang::Outline => false,
        }
    }

    fn reference(&mut self, node: Node<'_>, member: bool) {
        let Ok(text) = std::str::from_utf8(&self.src[node.start_byte()..node.end_byte()]) else {
            return;
        };
        if !is_identifier(text) {
            return;
        }
        let refs = if member {
            &mut self.member_refs
        } else {
            &mut self.refs
        };
        if let Some(count) = refs.get_mut(text) {
            *count += 1;
        } else if refs.len() < MAX_REFS {
            refs.insert(text, 1);
        }
    }

    /// Records `spec`; the index of the new definition when it is a container.
    fn push_def(&mut self, node: Node<'_>, parent: Option<u32>, spec: Spec<'_>) -> Option<u32> {
        if self.defs.len() >= MAX_DEFS {
            return None;
        }
        let name = match spec.name {
            Name::Node(n) => {
                self.names.insert(n.start_byte());
                self.text(n).to_owned()
            }
            Name::Target(n) => base_name(self.text(n)).to_owned(),
            Name::Fixed(name) => name.to_owned(),
        };
        if name.is_empty() || name.len() > 200 || name.contains('\n') {
            return None;
        }
        let start = node.start_position().row;
        let end = node.end_position();
        let end_row = if end.column == 0 && end.row > start {
            end.row - 1
        } else {
            end.row
        };
        let index = u32::try_from(self.defs.len()).ok()?;
        self.defs.push(Def {
            name,
            kind: spec.kind,
            line: u32::try_from(start + 1).unwrap_or(u32::MAX),
            end_line: u32::try_from(end_row + 1).unwrap_or(u32::MAX),
            signature: spec.signature,
            parent,
            graph: spec.graph,
        });
        spec.container.then_some(index)
    }

    fn text(&self, node: Node<'_>) -> &'s str {
        std::str::from_utf8(&self.src[node.start_byte()..node.end_byte()]).unwrap_or("")
    }

    /// Folded source of `node` between two byte offsets, every value in it replaced by `…`: string
    /// literals anywhere, and what follows `=` in a parameter (a default argument; in Swift the
    /// function itself holds its defaults). Signatures never carry a value.
    fn sig(&self, node: Node<'_>, start: usize, end: usize) -> String {
        let end = end.clamp(start, self.src.len());
        let swift_function = self.lang == Lang::Swift
            && matches!(
                node.kind(),
                "function_declaration" | "init_declaration" | "protocol_function_declaration"
            );
        let mut masks: Vec<(usize, usize)> = Vec::new();
        let mut stack = vec![node];
        let mut cursor = node.walk();
        while let Some(parent) = stack.pop() {
            let defaults =
                parent.kind().contains("parameter") || (swift_function && parent.id() == node.id());
            let mut after_equals = false;
            cursor.reset(parent);
            if !cursor.goto_first_child() {
                continue;
            }
            loop {
                let child = cursor.node();
                let default_value = defaults && after_equals;
                after_equals = child.kind() == "=";
                if child.end_byte() > start && child.start_byte() < end {
                    let string = child.is_named()
                        && (child.kind().contains("string") || child.kind() == "char_literal")
                        && parent.kind() != "extern_modifier";
                    if string || default_value {
                        masks.push((child.start_byte().max(start), child.end_byte().min(end)));
                    } else {
                        stack.push(child);
                    }
                }
                if !cursor.goto_next_sibling() {
                    break;
                }
            }
        }
        masks.sort_unstable();
        let mut text = String::new();
        let mut at = start;
        for (from, to) in masks {
            if from < at {
                continue;
            }
            text.push_str(&String::from_utf8_lossy(&self.src[at..from]));
            text.push('…');
            at = to;
        }
        text.push_str(&String::from_utf8_lossy(&self.src[at..end]));
        fold_signature(&text)
    }

    /// The signature of `node` up to its `body` field (the whole node without one).
    fn sig_to_body(&self, node: Node<'_>, start: usize) -> String {
        let end = node
            .child_by_field_name("body")
            .map_or(node.end_byte(), |b| b.start_byte());
        self.sig(node, start, end)
    }

    /// The signature of `node` up to the start of its first child of one of `kinds`.
    fn sig_to_child(&self, node: Node<'_>, start: usize, kinds: &[&str]) -> String {
        let mut cursor = node.walk();
        let end = node
            .children(&mut cursor)
            .find(|c| kinds.contains(&c.kind()))
            .map_or(node.end_byte(), |c| c.start_byte());
        self.sig(node, start, end)
    }

    /// The first source line of `node` from `start`.
    fn sig_first_line(&self, node: Node<'_>, start: usize) -> String {
        let end = self.src[start..node.end_byte().max(start)]
            .iter()
            .position(|b| *b == b'\n')
            .map_or(node.end_byte(), |at| start + at);
        self.sig(node, start, end)
    }

    /// Function or method by where the definition sits.
    fn callable(&self, parent: Option<u32>) -> DefKind {
        match parent.map(|p| self.defs[p as usize].kind) {
            Some(
                DefKind::Impl
                | DefKind::Trait
                | DefKind::Class
                | DefKind::Struct
                | DefKind::Enum
                | DefKind::Interface
                | DefKind::Protocol
                | DefKind::Extension
                | DefKind::Object,
            ) => DefKind::Method,
            _ => DefKind::Function,
        }
    }

    fn classify<'t>(&self, node: Node<'t>, parent: Option<u32>) -> Option<Spec<'t>> {
        match self.lang {
            Lang::Rust => self.rust(node, parent),
            Lang::TypeScript | Lang::Tsx => self.typescript(node, parent),
            Lang::Swift => self.swift(node, parent),
            Lang::Kotlin => self.kotlin(node, parent),
            Lang::Go => self.go(node),
            Lang::Python => self.python(node, parent),
            Lang::Markdown | Lang::Outline => None,
        }
    }

    fn rust<'t>(&self, n: Node<'t>, parent: Option<u32>) -> Option<Spec<'t>> {
        let name = n.child_by_field_name("name");
        let start = n.start_byte();
        Some(match n.kind() {
            "function_item" => {
                let s = def(
                    self.callable(parent),
                    Name::Node(name?),
                    self.sig_to_body(n, start),
                );
                s.body()
            }
            "function_signature_item" => def(
                self.callable(parent),
                Name::Node(name?),
                self.sig(n, start, n.end_byte()),
            ),
            "struct_item" => def(
                DefKind::Struct,
                Name::Node(name?),
                self.sig_to_body(n, start),
            ),
            "enum_item" => def(DefKind::Enum, Name::Node(name?), self.sig_to_body(n, start)),
            "union_item" => def(
                DefKind::Union,
                Name::Node(name?),
                self.sig_to_body(n, start),
            ),
            "trait_item" => def(
                DefKind::Trait,
                Name::Node(name?),
                self.sig_to_body(n, start),
            )
            .container(),
            "impl_item" => {
                let target = n.child_by_field_name("type")?;
                let s = def(
                    DefKind::Impl,
                    Name::Target(target),
                    self.sig_to_body(n, start),
                );
                s.container().local()
            }
            "mod_item" => {
                n.child_by_field_name("body")?;
                let name = name?;
                if matches!(self.text(name), "tests" | "test") {
                    // Unit tests: their references count, their functions are not listed.
                    let mut s = def(DefKind::Module, Name::Node(name), String::new()).body();
                    s.record = false;
                    s
                } else {
                    def(
                        DefKind::Module,
                        Name::Node(name),
                        self.sig_to_body(n, start),
                    )
                    .container()
                }
            }
            "const_item" | "static_item" => {
                let kind = if n.kind() == "const_item" {
                    DefKind::Const
                } else {
                    DefKind::Static
                };
                let end = n
                    .child_by_field_name("value")
                    .map_or(n.end_byte(), |v| v.start_byte());
                def(kind, Name::Node(name?), self.sig(n, start, end))
            }
            "type_item" => def(
                DefKind::Type,
                Name::Node(name?),
                self.sig_first_line(n, start),
            ),
            "macro_definition" => {
                let name = name?;
                def(
                    DefKind::Macro,
                    Name::Node(name),
                    self.sig(n, start, name.end_byte()),
                )
            }
            _ => return None,
        })
    }

    fn typescript<'t>(&self, n: Node<'t>, parent: Option<u32>) -> Option<Spec<'t>> {
        let name = n.child_by_field_name("name");
        // `export` / `export default` belong to the signature.
        let start = match n.parent() {
            Some(p) if p.kind() == "export_statement" => p.start_byte(),
            _ => n.start_byte(),
        };
        Some(match n.kind() {
            "function_declaration" | "generator_function_declaration" => {
                let s = def(
                    self.callable(parent),
                    Name::Node(name?),
                    self.sig_to_body(n, start),
                );
                s.body()
            }
            "function_signature" => def(
                DefKind::Function,
                Name::Node(name?),
                self.sig(n, start, n.end_byte()),
            ),
            "class_declaration" | "abstract_class_declaration" => def(
                DefKind::Class,
                Name::Node(name?),
                self.sig_to_body(n, start),
            )
            .container(),
            "interface_declaration" => {
                let s = def(
                    DefKind::Interface,
                    Name::Node(name?),
                    self.sig_to_body(n, start),
                );
                s.container()
            }
            "enum_declaration" => def(DefKind::Enum, Name::Node(name?), self.sig_to_body(n, start)),
            "type_alias_declaration" => def(
                DefKind::Type,
                Name::Node(name?),
                self.sig_first_line(n, start),
            ),
            "internal_module" | "module" => def(
                DefKind::Module,
                Name::Node(name?),
                self.sig_to_body(n, start),
            )
            .container(),
            "method_definition" => def(
                DefKind::Method,
                Name::Node(name?),
                self.sig_to_body(n, start),
            )
            .body(),
            "method_signature" | "abstract_method_signature" => def(
                DefKind::Method,
                Name::Node(name?),
                self.sig(n, start, n.end_byte()),
            ),
            "variable_declarator" => return self.ts_declarator(n, name?),
            _ => return None,
        })
    }

    /// A module-level `const`/`let`/`var` declarator: a function when its value is one.
    fn ts_declarator<'t>(&self, n: Node<'t>, name: Node<'t>) -> Option<Spec<'t>> {
        if name.kind() != "identifier" {
            return None;
        }
        let decl = n.parent()?;
        if !matches!(decl.kind(), "lexical_declaration" | "variable_declaration") {
            return None;
        }
        let outer = decl.parent()?;
        let exported = outer.kind() == "export_statement";
        let top = if exported { outer.parent()? } else { outer };
        if top.kind() != "program" {
            return None;
        }
        let keyword = decl.child(0).map_or("const", |k| self.text(k)).to_owned();
        let prefix = if exported {
            format!("export {keyword} ")
        } else {
            format!("{keyword} ")
        };
        let value = n.child_by_field_name("value");
        let function = value.filter(|v| {
            matches!(
                v.kind(),
                "arrow_function" | "function_expression" | "function" | "generator_function"
            )
        });
        if let Some(f) = function {
            let end = f
                .child_by_field_name("body")
                .map_or(f.end_byte(), |b| b.start_byte());
            let signature = format!("{prefix}{}", self.sig(n, name.start_byte(), end));
            return Some(
                def(
                    DefKind::Function,
                    Name::Node(name),
                    fold_signature(&signature),
                )
                .body(),
            );
        }
        let end = value.map_or(n.end_byte(), |v| v.start_byte());
        let kind = if keyword == "const" {
            DefKind::Const
        } else {
            DefKind::Variable
        };
        let signature = format!("{prefix}{}", self.sig(n, name.start_byte(), end));
        Some(def(kind, Name::Node(name), fold_signature(&signature)).body())
    }

    fn swift<'t>(&self, n: Node<'t>, parent: Option<u32>) -> Option<Spec<'t>> {
        let name = n.child_by_field_name("name");
        let start = n.start_byte();
        Some(match n.kind() {
            "class_declaration" => {
                let kind = match n.child_by_field_name("declaration_kind").map(|k| k.kind()) {
                    Some("struct") => DefKind::Struct,
                    Some("enum") => DefKind::Enum,
                    Some("extension") => DefKind::Extension,
                    _ => DefKind::Class,
                };
                let signature = self.sig_to_body(n, start);
                if kind == DefKind::Extension {
                    def(kind, Name::Target(name?), signature)
                        .container()
                        .local()
                } else {
                    def(kind, Name::Node(name?), signature).container()
                }
            }
            "protocol_declaration" => def(
                DefKind::Protocol,
                Name::Node(name?),
                self.sig_to_body(n, start),
            )
            .container(),
            "function_declaration" => {
                let s = def(
                    self.callable(parent),
                    Name::Node(name?),
                    self.sig_to_body(n, start),
                );
                s.body()
            }
            "protocol_function_declaration" => def(
                DefKind::Method,
                Name::Node(name?),
                self.sig(n, start, n.end_byte()),
            ),
            "init_declaration" => def(
                DefKind::Method,
                Name::Fixed("init"),
                self.sig_to_body(n, start),
            )
            .body(),
            "typealias_declaration" => def(
                DefKind::Type,
                Name::Node(name?),
                self.sig_first_line(n, start),
            ),
            "property_declaration" if n.parent().is_some_and(|p| p.kind() == "source_file") => {
                let end = n
                    .child_by_field_name("value")
                    .or_else(|| n.child_by_field_name("computed_value"))
                    .map_or(n.end_byte(), |v| v.start_byte());
                def(
                    DefKind::Variable,
                    Name::Node(name?),
                    self.sig(n, start, end),
                )
                .body()
            }
            _ => return None,
        })
    }

    fn kotlin<'t>(&self, n: Node<'t>, parent: Option<u32>) -> Option<Spec<'t>> {
        let name = n.child_by_field_name("name");
        let start = n.start_byte();
        const BODIES: &[&str] = &["class_body", "enum_class_body"];
        Some(match n.kind() {
            "class_declaration" => {
                let signature = self.sig_to_child(n, start, BODIES);
                let words: Vec<&str> = signature
                    .split(|c: char| !c.is_alphanumeric())
                    .take_while(|w| *w != self.text(name.unwrap_or(n)))
                    .collect();
                let kind = if words.contains(&"interface") {
                    DefKind::Interface
                } else if words.contains(&"enum") {
                    DefKind::Enum
                } else {
                    DefKind::Class
                };
                def(kind, Name::Node(name?), signature).container()
            }
            "object_declaration" => {
                let signature = self.sig_to_child(n, start, BODIES);
                def(DefKind::Object, Name::Node(name?), signature).container()
            }
            "companion_object" => {
                let signature = self.sig_to_child(n, start, BODIES);
                let name = name.map_or(Name::Fixed("Companion"), Name::Node);
                def(DefKind::Object, name, signature).container()
            }
            "function_declaration" => {
                let signature = self.sig_to_child(n, start, &["function_body"]);
                def(self.callable(parent), Name::Node(name?), signature).body()
            }
            "type_alias" => {
                let alias = n.child_by_field_name("type")?;
                def(
                    DefKind::Type,
                    Name::Node(alias),
                    self.sig_first_line(n, start),
                )
            }
            "property_declaration" if n.parent().is_some_and(|p| p.kind() == "source_file") => {
                let mut cursor = n.walk();
                let variable = n
                    .children(&mut cursor)
                    .find(|c| c.kind() == "variable_declaration")?;
                let mut inner = variable.walk();
                let ident = variable
                    .children(&mut inner)
                    .find(|c| c.kind() == "identifier")?;
                let signature = self.sig_to_child(n, start, &["=", "property_delegate", "getter"]);
                def(DefKind::Variable, Name::Node(ident), signature).body()
            }
            _ => return None,
        })
    }

    fn go<'t>(&self, n: Node<'t>) -> Option<Spec<'t>> {
        let name = n.child_by_field_name("name");
        let start = n.start_byte();
        Some(match n.kind() {
            "function_declaration" => def(
                DefKind::Function,
                Name::Node(name?),
                self.sig_to_body(n, start),
            )
            .body(),
            "method_declaration" => def(
                DefKind::Method,
                Name::Node(name?),
                self.sig_to_body(n, start),
            )
            .body(),
            "type_spec" | "type_alias" => {
                let kind = match n.child_by_field_name("type").map(|t| t.kind()) {
                    Some("struct_type") if n.kind() == "type_spec" => DefKind::Struct,
                    Some("interface_type") if n.kind() == "type_spec" => DefKind::Interface,
                    _ => DefKind::Type,
                };
                let signature = fold_signature(&format!("type {}", self.sig_first_line(n, start)));
                let s = def(kind, Name::Node(name?), signature);
                if kind == DefKind::Interface {
                    s.container()
                } else {
                    s
                }
            }
            "method_elem" => def(
                DefKind::Method,
                Name::Node(name?),
                self.sig(n, start, n.end_byte()),
            ),
            "const_spec" | "var_spec" => {
                let decl = n.parent()?;
                if decl.parent()?.kind() != "source_file" {
                    return None;
                }
                let name = name?;
                if !self.text(name).starts_with(|c: char| c.is_uppercase()) {
                    return None;
                }
                let (kind, keyword) = if n.kind() == "const_spec" {
                    (DefKind::Const, "const")
                } else {
                    (DefKind::Variable, "var")
                };
                let end = n
                    .child_by_field_name("value")
                    .map_or(n.end_byte(), |v| v.start_byte());
                let signature = fold_signature(&format!("{keyword} {}", self.sig(n, start, end)));
                def(kind, Name::Node(name), signature)
            }
            _ => return None,
        })
    }

    fn python<'t>(&self, n: Node<'t>, parent: Option<u32>) -> Option<Spec<'t>> {
        let name = n.child_by_field_name("name");
        let start = n.start_byte();
        Some(match n.kind() {
            "class_definition" => def(
                DefKind::Class,
                Name::Node(name?),
                self.sig_to_body(n, start),
            )
            .container(),
            "function_definition" => {
                let s = def(
                    self.callable(parent),
                    Name::Node(name?),
                    self.sig_to_body(n, start),
                );
                s.body()
            }
            "assignment" => {
                let statement = n.parent()?;
                if statement.kind() != "expression_statement"
                    || statement.parent()?.kind() != "module"
                {
                    return None;
                }
                let left = n.child_by_field_name("left")?;
                let text = self.text(left);
                if left.kind() != "identifier" || !is_constant_name(text) {
                    return None;
                }
                let end = n
                    .child_by_field_name("type")
                    .map_or(left.end_byte(), |t| t.end_byte());
                def(DefKind::Const, Name::Node(left), self.sig(n, start, end)).body()
            }
            "type_alias_statement" => {
                let left = n.child_by_field_name("left")?;
                def(
                    DefKind::Type,
                    Name::Node(left),
                    self.sig_first_line(n, start),
                )
            }
            _ => return None,
        })
    }
}

fn def<'t>(kind: DefKind, name: Name<'t>, signature: String) -> Spec<'t> {
    Spec {
        kind,
        name,
        signature,
        container: false,
        body: false,
        graph: true,
        record: true,
    }
}

impl Spec<'_> {
    fn container(mut self) -> Self {
        self.container = true;
        self
    }

    fn body(mut self) -> Self {
        self.body = true;
        self
    }

    /// Defines no new symbol (impl and extension blocks).
    fn local(mut self) -> Self {
        self.graph = false;
        self
    }
}

/// The base type name of an impl/extension target: `a::B<T>` -> `B`.
fn base_name(text: &str) -> &str {
    let text = text.split('<').next().unwrap_or(text).trim();
    let text = text.rsplit("::").next().unwrap_or(text);
    text.rsplit('.')
        .next()
        .unwrap_or(text)
        .trim_start_matches(['&', '*'])
}

/// A name worth linking files by: 2-100 characters, starting with a letter or underscore.
fn is_identifier(text: &str) -> bool {
    (2..=100).contains(&text.len())
        && text.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// `MAX_RETRIES`-style module constant names.
fn is_constant_name(text: &str) -> bool {
    text.chars().any(|c| c.is_ascii_uppercase())
        && text
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// Whitespace folded to single spaces (none just inside brackets or before a comma), a trailing
/// comma inside brackets dropped, and trailing `{`, `:`, `=`, `;`, `,` and `=>` removed; at most
/// [MAX_SIGNATURE_CHARS] characters.
pub(crate) fn fold_signature(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(256));
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            let after_open = out.ends_with(['(', '[']);
            let before_close = matches!(ch, ')' | ']' | ',' | ';');
            if !after_open && !before_close {
                out.push(' ');
            }
            pending_space = false;
        }
        if matches!(ch, ')' | ']') && out.ends_with(',') {
            out.pop();
        }
        out.push(ch);
    }
    loop {
        let trimmed = out.trim_end();
        if let Some(rest) = trimmed.strip_suffix("=>") {
            out = rest.to_owned();
        } else if let Some(rest) = trimmed.strip_suffix(['{', ':', '=', ';', ',']) {
            out = rest.to_owned();
        } else {
            out.truncate(trimmed.len());
            break;
        }
    }
    if out.chars().count() > MAX_SIGNATURE_CHARS {
        let cut: String = out.chars().take(MAX_SIGNATURE_CHARS - 1).collect();
        out = format!("{}…", cut.trim_end());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_fold_and_drop_their_tails() {
        assert_eq!(
            fold_signature("pub fn start(\n    &self,\n    mode: Mode,\n) -> bool {"),
            "pub fn start(&self, mode: Mode) -> bool"
        );
        assert_eq!(
            fold_signature("def run(self, x: int) -> int:"),
            "def run(self, x: int) -> int"
        );
        assert_eq!(
            fold_signature("pub const MAX: usize = "),
            "pub const MAX: usize"
        );
        assert_eq!(
            fold_signature("makeWidget = (p: P): W => "),
            "makeWidget = (p: P): W"
        );
        assert_eq!(fold_signature("fn f() -> Vec<u8>"), "fn f() -> Vec<u8>");
        let long = format!("fn {}()", "x".repeat(400));
        let folded = fold_signature(&long);
        assert_eq!(folded.chars().count(), MAX_SIGNATURE_CHARS);
        assert!(folded.ends_with('…'));
    }

    #[test]
    fn base_names_of_impl_targets() {
        assert_eq!(base_name("Engine"), "Engine");
        assert_eq!(base_name("Engine<T>"), "Engine");
        assert_eq!(base_name("crate::a::Engine<T>"), "Engine");
        assert_eq!(base_name("Foundation.Store"), "Store");
    }
}
