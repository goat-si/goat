//! End-to-end checks of the repository map: extraction in the six core languages, PageRank focus,
//! the token budget cap, path refusals, cache invariance and the warm-path time bound.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use goat2_repo_map::{
    DefKind, DenyFn, FileTags, RepoMapConfig, RepoMapError, RepoMapRequest, RepoMapper,
    estimate_tokens, extract,
};

fn write(root: &Path, rel: &str, content: &str) -> PathBuf {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    path
}

fn allow() -> DenyFn {
    Arc::new(|_: &Path, _: bool| false)
}

fn mapper() -> RepoMapper {
    RepoMapper::new(RepoMapConfig {
        disk_dir: None,
        ..RepoMapConfig::default()
    })
}

fn request(root: &Path) -> RepoMapRequest {
    RepoMapRequest {
        root: root.to_path_buf(),
        budget_tokens: Some(8192),
        ..RepoMapRequest::default()
    }
}

fn defs(tags: &FileTags) -> Vec<(String, DefKind)> {
    tags.defs.iter().map(|d| (d.name.clone(), d.kind)).collect()
}

fn def<'a>(tags: &'a FileTags, name: &str) -> &'a goat2_repo_map::Def {
    tags.defs
        .iter()
        .find(|d| d.name == name)
        .unwrap_or_else(|| panic!("no definition {name} in {:#?}", tags.defs))
}

fn has_ref(tags: &FileTags, name: &str) -> bool {
    tags.refs.iter().any(|(n, c)| n == name && *c > 0)
}

fn has_member_ref(tags: &FileTags, name: &str) -> bool {
    tags.member_refs.iter().any(|(n, c)| n == name && *c > 0)
}

const RUST: &str = r#"use std::fmt;

/// Runs jobs.
pub struct Engine {
    jobs: usize,
}

impl Engine {
    pub fn start(
        &self,
        mode: Mode,
    ) -> bool {
        let helper = |x: usize| x + 1;
        helper(self.jobs) > 0
    }
}

pub trait Runner {
    fn run(&self);
}

pub enum Mode {
    Fast,
    Slow,
}

pub const MAX_JOBS: usize = 4;

pub type JobId = u64;

fn private_helper() {}

macro_rules! log_job {
    ($x:expr) => {};
}

mod inner {
    pub fn nested() {}
}

#[cfg(test)]
mod tests {
    #[test]
    fn hidden_test() {}
}
"#;

const TS: &str = r#"import { Store } from "./store";

export interface Props {
  title: string;
  render(): string;
}

export class Widget {
  private store: Store;
  render(): string {
    return "w";
  }
}

export function mount(el: string): void {
  const inner = () => 1;
}

export type Id = string;

export const DEFAULT_ID = "secret-default";

export const makeWidget = (props: Props): Widget => {
  return new Widget();
};

enum Color {
  Red,
}

namespace Tools {
  export function tool(): void {}
}
"#;

const TSX: &str = r#"import { Props } from "./app";

export function Panel(props: Props) {
  return <div className="panel">{props.title}</div>;
}

export default class Board extends React.Component<Props> {
  render() {
    return <Panel title="x" />;
  }
}
"#;

const SWIFT: &str = r#"import Foundation

struct Store {
    let name: String
    func load() -> Int {
        return 1
    }
}

class Cache {
    init(size: Int) {}
}

protocol Loader {
    func fetch() -> Data
}

enum Kind {
    case a
}

extension Store: Loader {
    func fetch() -> Data { Data() }
}

let globalLimit = 4242

typealias Handler = (Int) -> Void
"#;

const KOTLIN: &str = r#"package app

class Repo(private val api: Api) {
    fun fetch(): Int = 1

    companion object {
        fun create(): Repo = Repo(Api())
    }
}

object Registry {
    fun register(repo: Repo) {}
}

interface Source {
    fun read(): String
}

enum class Level { LOW, HIGH }

fun topLevel(x: Int): Int {
    return x
}

val API_TOKEN = "kotlin-secret"

typealias Callback = (Int) -> Unit
"#;

const GO: &str = r#"package server

import "net/http"

// Server serves.
type Server struct {
	Addr string
}

type Handler interface {
	Handle(w http.ResponseWriter) error
}

const MaxConns = 10

const internalLimit = 5

func NewServer(addr string) *Server {
	return &Server{Addr: addr}
}

func (s *Server) Serve() error {
	return nil
}

type ID = string
"#;

const PYTHON: &str = r#"import os

MAX_RETRIES = 3
API_SECRET = "py-secret"


class Tool(Base):
    def run(self, x: int) -> int:
        def inner():
            return 1
        return x

    @staticmethod
    async def fetch(url: str) -> str:
        return url


def main() -> None:
    Tool().run(1)


lower_case_var = 1
"#;

#[test]
fn rust_definitions_signatures_and_references() {
    let tags = extract(Path::new("src/engine.rs"), RUST.as_bytes());
    assert_eq!(
        defs(&tags),
        vec![
            ("Engine".into(), DefKind::Struct),
            ("Engine".into(), DefKind::Impl),
            ("start".into(), DefKind::Method),
            ("Runner".into(), DefKind::Trait),
            ("run".into(), DefKind::Method),
            ("Mode".into(), DefKind::Enum),
            ("MAX_JOBS".into(), DefKind::Const),
            ("JobId".into(), DefKind::Type),
            ("private_helper".into(), DefKind::Function),
            ("log_job".into(), DefKind::Macro),
            ("inner".into(), DefKind::Module),
            ("nested".into(), DefKind::Function),
        ]
    );
    let start = def(&tags, "start");
    assert_eq!((start.line, start.end_line), (9, 15));
    assert_eq!(start.signature, "pub fn start(&self, mode: Mode) -> bool");
    assert_eq!(
        tags.defs[start.parent.unwrap() as usize].kind,
        DefKind::Impl
    );
    assert!(!tags.defs[1].graph, "an impl block defines no new symbol");
    assert_eq!(def(&tags, "Engine").signature, "pub struct Engine");
    assert_eq!(
        def(&tags, "MAX_JOBS").signature,
        "pub const MAX_JOBS: usize"
    );
    assert!(has_ref(&tags, "Mode"));
    assert!(
        has_member_ref(&tags, "jobs"),
        "self.jobs is a member access"
    );
    assert!(!has_ref(&tags, "jobs"));
    assert!(
        !has_ref(&tags, "start"),
        "a definition's own name is not a reference"
    );
}

#[test]
fn typescript_and_tsx_definitions() {
    let tags = extract(Path::new("web/app.ts"), TS.as_bytes());
    assert_eq!(
        defs(&tags),
        vec![
            ("Props".into(), DefKind::Interface),
            ("render".into(), DefKind::Method),
            ("Widget".into(), DefKind::Class),
            ("render".into(), DefKind::Method),
            ("mount".into(), DefKind::Function),
            ("Id".into(), DefKind::Type),
            ("DEFAULT_ID".into(), DefKind::Const),
            ("makeWidget".into(), DefKind::Function),
            ("Color".into(), DefKind::Enum),
            ("Tools".into(), DefKind::Module),
            ("tool".into(), DefKind::Function),
        ]
    );
    assert_eq!(
        def(&tags, "mount").signature,
        "export function mount(el: string): void"
    );
    assert_eq!(
        def(&tags, "DEFAULT_ID").signature,
        "export const DEFAULT_ID"
    );
    assert_eq!(
        def(&tags, "makeWidget").signature,
        "export const makeWidget = (props: Props): Widget"
    );
    assert!(has_ref(&tags, "Store"));

    let tsx = extract(Path::new("web/view.tsx"), TSX.as_bytes());
    assert_eq!(
        defs(&tsx),
        vec![
            ("Panel".into(), DefKind::Function),
            ("Board".into(), DefKind::Class),
            ("render".into(), DefKind::Method),
        ]
    );
    assert!(has_ref(&tsx, "Props"));
    assert!(
        has_ref(&tsx, "Panel"),
        "JSX use of a component is a reference"
    );
}

#[test]
fn swift_definitions() {
    let tags = extract(Path::new("ios/Store.swift"), SWIFT.as_bytes());
    assert_eq!(
        defs(&tags),
        vec![
            ("Store".into(), DefKind::Struct),
            ("load".into(), DefKind::Method),
            ("Cache".into(), DefKind::Class),
            ("init".into(), DefKind::Method),
            ("Loader".into(), DefKind::Protocol),
            ("fetch".into(), DefKind::Method),
            ("Kind".into(), DefKind::Enum),
            ("Store".into(), DefKind::Extension),
            ("fetch".into(), DefKind::Method),
            ("globalLimit".into(), DefKind::Variable),
            ("Handler".into(), DefKind::Type),
        ]
    );
    assert_eq!(def(&tags, "load").signature, "func load() -> Int");
    assert_eq!(def(&tags, "globalLimit").signature, "let globalLimit");
    assert!(tags.defs.iter().all(|d| !d.signature.contains("4242")));
    assert!(has_ref(&tags, "Data"));
}

#[test]
fn kotlin_definitions() {
    let tags = extract(Path::new("android/Repo.kt"), KOTLIN.as_bytes());
    assert_eq!(
        defs(&tags),
        vec![
            ("Repo".into(), DefKind::Class),
            ("fetch".into(), DefKind::Method),
            ("Companion".into(), DefKind::Object),
            ("create".into(), DefKind::Method),
            ("Registry".into(), DefKind::Object),
            ("register".into(), DefKind::Method),
            ("Source".into(), DefKind::Interface),
            ("read".into(), DefKind::Method),
            ("Level".into(), DefKind::Enum),
            ("topLevel".into(), DefKind::Function),
            ("API_TOKEN".into(), DefKind::Variable),
            ("Callback".into(), DefKind::Type),
        ]
    );
    assert_eq!(
        def(&tags, "topLevel").signature,
        "fun topLevel(x: Int): Int"
    );
    assert_eq!(def(&tags, "API_TOKEN").signature, "val API_TOKEN");
    assert!(has_ref(&tags, "Api"));
}

#[test]
fn go_definitions() {
    let tags = extract(Path::new("go/server.go"), GO.as_bytes());
    assert_eq!(
        defs(&tags),
        vec![
            ("Server".into(), DefKind::Struct),
            ("Handler".into(), DefKind::Interface),
            ("Handle".into(), DefKind::Method),
            ("MaxConns".into(), DefKind::Const),
            ("NewServer".into(), DefKind::Function),
            ("Serve".into(), DefKind::Method),
            ("ID".into(), DefKind::Type),
        ]
    );
    assert_eq!(def(&tags, "Server").signature, "type Server struct");
    assert_eq!(
        def(&tags, "Serve").signature,
        "func (s *Server) Serve() error"
    );
    assert_eq!(def(&tags, "MaxConns").signature, "const MaxConns");
    assert!(has_ref(&tags, "Server"));
}

#[test]
fn python_definitions() {
    let tags = extract(Path::new("py/tool.py"), PYTHON.as_bytes());
    assert_eq!(
        defs(&tags),
        vec![
            ("MAX_RETRIES".into(), DefKind::Const),
            ("API_SECRET".into(), DefKind::Const),
            ("Tool".into(), DefKind::Class),
            ("run".into(), DefKind::Method),
            ("fetch".into(), DefKind::Method),
            ("main".into(), DefKind::Function),
        ]
    );
    assert_eq!(def(&tags, "Tool").signature, "class Tool(Base)");
    assert_eq!(def(&tags, "run").signature, "def run(self, x: int) -> int");
    assert_eq!(
        def(&tags, "fetch").signature,
        "async def fetch(url: str) -> str"
    );
    assert_eq!(def(&tags, "API_SECRET").signature, "API_SECRET");
    assert!(has_ref(&tags, "Tool"));
    assert!(
        has_member_ref(&tags, "run"),
        "Tool().run is a member access"
    );
}

#[test]
fn markdown_and_keyword_outline_fallback() {
    let md = "# Guide\n\nIntro.\n\n## Setup\n\n~~~sh\n# not a heading\n~~~\n\n### Details\n";
    let tags = extract(Path::new("docs/guide.md"), md.as_bytes());
    assert_eq!(
        defs(&tags),
        vec![
            ("Guide".into(), DefKind::Heading),
            ("Setup".into(), DefKind::Heading),
            ("Details".into(), DefKind::Heading),
        ]
    );
    let java = "public class App {\n    public static void main(String[] args) {}\n}\ninterface Plugin {}\n";
    let tags = extract(Path::new("java/App.java"), java.as_bytes());
    assert_eq!(
        defs(&tags),
        vec![
            ("App".into(), DefKind::Class),
            ("Plugin".into(), DefKind::Interface)
        ]
    );
    assert!(
        extract(Path::new("data/config.json"), b"{}")
            .defs
            .is_empty()
    );
}

fn six_language_repo(root: &Path) {
    write(root, "src/engine.rs", RUST);
    write(root, "web/app.ts", TS);
    write(root, "web/view.tsx", TSX);
    write(root, "ios/Store.swift", SWIFT);
    write(root, "android/Repo.kt", KOTLIN);
    write(root, "go/server.go", GO);
    write(root, "py/tool.py", PYTHON);
}

#[test]
fn the_map_outlines_all_six_languages_without_values() {
    let dir = tempfile::tempdir().unwrap();
    six_language_repo(dir.path());
    let map = mapper().map(&request(dir.path()), &allow()).unwrap();
    for header in [
        "src/engine.rs:",
        "web/app.ts:",
        "web/view.tsx:",
        "ios/Store.swift:",
        "android/Repo.kt:",
        "go/server.go:",
        "py/tool.py:",
    ] {
        assert!(
            map.map.lines().any(|l| l == header),
            "{header} missing:\n{}",
            map.map
        );
    }
    assert!(map.map.contains("pub fn start(&self, mode: Mode) -> bool"));
    assert!(map.map.contains("func (s *Server) Serve() error"));
    for secret in [
        "secret-default",
        "kotlin-secret",
        "py-secret",
        "4242",
        "= 4",
    ] {
        assert!(!map.map.contains(secret), "{secret} leaked:\n{}", map.map);
    }
    assert_eq!(map.scope, ".");
    assert_eq!(map.files_scanned, 7);
    assert_eq!(map.files_with_symbols, 7);
    assert!(!map.truncated);
    assert_eq!(map.tokens, estimate_tokens(&map.map));
    // Members sit under their container, one level deeper.
    let impl_line = map
        .map
        .lines()
        .position(|l| l.trim_start().starts_with("8-16 impl Engine"))
        .unwrap();
    let start_line = map.map.lines().nth(impl_line + 1).unwrap();
    assert_eq!(
        start_line,
        "    9-15 pub fn start(&self, mode: Mode) -> bool"
    );
}

fn rank_repo(root: &Path) {
    write(
        root,
        "src/core.rs",
        "pub struct CoreWidget;\nimpl CoreWidget {\n    pub fn build() -> CoreWidget {\n        CoreWidget\n    }\n}\n",
    );
    for i in 0..6 {
        write(
            root,
            &format!("src/user_{i}.rs"),
            &format!("pub fn use_{i}() -> CoreWidget {{\n    CoreWidget::build()\n}}\n"),
        );
    }
    write(root, "src/rare.rs", "pub struct RareHelper;\n");
    write(root, "src/leaf.rs", "pub fn lonely_function_name() {}\n");
    write(
        root,
        "src/focus_user.rs",
        "pub fn focus_entry() -> RareHelper {\n    RareHelper\n}\n",
    );
}

fn file_order(map: &str) -> Vec<&str> {
    map.lines()
        .filter(|l| !l.starts_with(' '))
        .map(|l| l.trim_end_matches(':'))
        .collect()
}

#[test]
fn pagerank_puts_the_most_used_file_first_and_focus_moves_it() {
    let dir = tempfile::tempdir().unwrap();
    rank_repo(dir.path());
    let m = mapper();
    let plain = m.map(&request(dir.path()), &allow()).unwrap();
    let order = file_order(&plain.map);
    assert_eq!(order[0], "src/core.rs", "{}", plain.map);
    let pos = |order: &[&str], f: &str| order.iter().position(|x| *x == f).unwrap();
    assert!(pos(&order, "src/core.rs") < pos(&order, "src/rare.rs"));

    let mut by_ident = request(dir.path());
    by_ident.focus_idents = vec!["RareHelper".into()];
    let focused = m.map(&by_ident, &allow()).unwrap();
    let order = file_order(&focused.map);
    assert_eq!(order[0], "src/rare.rs", "{}", focused.map);

    // The members of a focus type come with it.
    let mut by_type = request(dir.path());
    by_type.focus_idents = vec!["CoreWidget".into()];
    by_type.budget_tokens = Some(256);
    let typed = m.map(&by_type, &allow()).unwrap();
    assert!(
        typed.map.starts_with(
            "src/core.rs:
  1 pub struct CoreWidget
  2-6 impl CoreWidget
    3-5 pub fn build() -> CoreWidget"
        ),
        "{}",
        typed.map
    );

    let mut by_file = request(dir.path());
    by_file.focus_files = vec!["src/focus_user.rs".into(), "../outside.rs".into()];
    let focused = m.map(&by_file, &allow()).unwrap();
    let order = file_order(&focused.map);
    assert!(
        pos(&order, "src/rare.rs") < pos(&order, "src/core.rs"),
        "{}",
        focused.map
    );
    assert!(pos(&order, "src/focus_user.rs") < pos(&order, "src/core.rs"));
    assert_eq!(
        focused.unmatched_focus_files,
        vec!["../outside.rs".to_string()]
    );
}

#[test]
fn exclude_unranked_drops_files_outside_the_reference_graph() {
    let dir = tempfile::tempdir().unwrap();
    rank_repo(dir.path());
    let m = mapper();
    let all = m.map(&request(dir.path()), &allow()).unwrap();
    assert!(all.map.contains("src/leaf.rs:"), "{}", all.map);
    let mut req = request(dir.path());
    req.exclude_unranked = true;
    let ranked = m.map(&req, &allow()).unwrap();
    assert!(!ranked.map.contains("src/leaf.rs"), "{}", ranked.map);
    assert!(ranked.map.contains("src/core.rs:"));
}

/// A Rust `Option` or `NotFound` is std's, never the Kotlin declaration of the same name.
#[test]
fn names_never_link_across_language_families() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "src/registry.rs",
        "pub struct SessionRegistry;\n",
    );
    for i in 0..12 {
        write(
            dir.path(),
            &format!("src/worker_{i}.rs"),
            &format!(
                "pub fn worker_{i}(kind: std::io::ErrorKind) -> Option<SessionRegistry> {{\n    match kind {{\n        std::io::ErrorKind::NotFound => None,\n        _ => Some(SessionRegistry),\n    }}\n}}\n"
            ),
        );
    }
    write(
        dir.path(),
        "zz/Results.kt",
        "class Option\n\nobject NotFound\n",
    );
    // TypeScript and JavaScript are one family.
    write(
        dir.path(),
        "web/format.ts",
        "export function formatSessionTitle(): void {}\n",
    );
    write(dir.path(), "web/main.js", "formatSessionTitle();\n");
    let mut req = request(dir.path());
    req.exclude_unranked = true;
    let map = mapper().map(&req, &allow()).unwrap();
    let order = file_order(&map.map);
    assert_eq!(order[0], "src/registry.rs", "{}", map.map);
    assert!(!order.contains(&"zz/Results.kt"), "{}", map.map);
    assert!(order.contains(&"web/format.ts"), "{}", map.map);
}

#[test]
fn a_member_links_only_from_files_that_name_its_container() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "src/shape.rs",
        "pub struct Shape;\nimpl Shape {\n    pub fn from_str(_: &str) -> u8 {\n        0\n    }\n}\n",
    );
    // Someone else's `from_str`: this file never names `Shape`.
    write(
        dir.path(),
        "src/stranger.rs",
        "pub fn parse_stranger() -> u8 {\n    serde_json::from_str(\"1\")\n}\n",
    );
    write(
        dir.path(),
        "src/user.rs",
        "pub fn use_shape() -> u8 {\n    Shape::from_str(\"x\")\n}\n",
    );
    let mut req = request(dir.path());
    req.exclude_unranked = true;
    let map = mapper().map(&req, &allow()).unwrap();
    let order = file_order(&map.map);
    assert!(order.contains(&"src/shape.rs"), "{}", map.map);
    assert!(order.contains(&"src/user.rs"), "{}", map.map);
    assert!(!order.contains(&"src/stranger.rs"), "{}", map.map);
}

#[test]
fn a_name_with_several_definers_splits_its_weight() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..4 {
        write(
            dir.path(),
            &format!("src/a_shared_{i}.rs"),
            "pub fn shared_helper_name() {}\n",
        );
    }
    write(
        dir.path(),
        "src/z_only.rs",
        "pub fn unique_helper_name() {}\n",
    );
    write(
        dir.path(),
        "src/user.rs",
        "pub fn caller() {\n    shared_helper_name();\n    unique_helper_name();\n}\n",
    );
    let map = mapper().map(&request(dir.path()), &allow()).unwrap();
    assert_eq!(file_order(&map.map)[0], "src/z_only.rs", "{}", map.map);
}

#[test]
fn kotlin_and_swift_member_accesses_are_member_references() {
    let kotlin = extract(
        Path::new("a.kt"),
        b"fun f() {\n    Type.create()\n    x?.name\n}\n",
    );
    for name in ["create", "name"] {
        assert!(
            has_member_ref(&kotlin, name) && !has_ref(&kotlin, name),
            "{kotlin:?}"
        );
    }
    assert!(has_ref(&kotlin, "Type"));
    let swift = extract(
        Path::new("a.swift"),
        b"func f() {\n    g(x: .shared)\n    let all = [.one]\n    switch s { case .idle: break }\n    for i in 0...count {}\n}\n",
    );
    for name in ["shared", "one", "idle"] {
        assert!(
            has_member_ref(&swift, name) && !has_ref(&swift, name),
            "{swift:?}"
        );
    }
    assert!(
        has_ref(&swift, "count"),
        "the end of a range is not a member"
    );
}

/// Companion functions, none of them used but the one at the end.
fn companion_class(name: &str, used: &str) -> String {
    let unused: String = (0..40)
        .map(|i| format!("        fun unusedHelper{i}(value: String): Int = 0\n"))
        .collect();
    format!(
        "class {name} {{\n    companion object {{\n{unused}        fun {used}(value: String): Int = 1\n    }}\n}}\n"
    )
}

#[test]
fn a_call_on_a_type_reaches_its_companion() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "Terminology.kt",
        &companion_class("Terminology", "forProvider"),
    );
    write(
        dir.path(),
        "Caller.kt",
        "fun caller(): Int = Terminology.forProvider(\"x\")\n",
    );
    let mut req = request(dir.path());
    req.budget_tokens = Some(256);
    let map = mapper().map(&req, &allow()).unwrap();
    assert!(map.map.contains("fun forProvider"), "{}", map.map);
}

#[test]
fn an_unnamed_companion_is_reached_through_its_own_class() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "Alpha.kt",
        &companion_class("Alpha", "buildThing"),
    );
    // Its own companion, and a `buildThing` that is not Alpha's.
    write(
        dir.path(),
        "Beta.kt",
        "class Beta {\n    companion object {\n        fun run(): Int = buildThing()\n    }\n}\n",
    );
    let mut req = request(dir.path());
    req.exclude_unranked = true;
    let map = mapper().map(&req, &allow()).unwrap();
    assert!(!map.map.contains("Alpha.kt"), "{}", map.map);
    write(
        dir.path(),
        "Gamma.kt",
        "fun gamma(): Int = with(Alpha) { buildThing(\"x\") }\n",
    );
    req.budget_tokens = Some(256);
    let map = mapper().map(&req, &allow()).unwrap();
    assert!(map.map.contains("fun buildThing"), "{}", map.map);
}

#[test]
fn kotlin_reaches_java_and_swift_reaches_objective_c() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "a/SessionStore.java",
        "public class SessionStore {}\n",
    );
    write(dir.path(), "b/Use.kt", "fun use(): SessionStore? = null\n");
    write(
        dir.path(),
        "c/bridge.h",
        "struct BridgeHandle { int id; };\n",
    );
    write(
        dir.path(),
        "c/Legacy.m",
        "@interface LegacyBridge : NSObject\n@end\n",
    );
    write(
        dir.path(),
        "d/Use.swift",
        "func use(handle: BridgeHandle, legacy: LegacyBridge) {}\n",
    );
    let mut req = request(dir.path());
    req.exclude_unranked = true;
    let map = mapper().map(&req, &allow()).unwrap();
    let order = file_order(&map.map);
    for file in ["a/SessionStore.java", "c/bridge.h", "c/Legacy.m"] {
        assert!(order.contains(&file), "{file}: {}", map.map);
    }
}

#[test]
fn a_file_used_through_many_definitions_ranks_by_all_of_that_use() {
    let dir = tempfile::tempdir().unwrap();
    let parts = ["zero", "one", "two", "three"];
    let wide: String = parts
        .iter()
        .map(|p| format!("pub fn wide_part_{p}() {{}}\n"))
        .collect();
    write(dir.path(), "src/wide.rs", &wide);
    write(
        dir.path(),
        "src/narrow.rs",
        "pub fn narrow_only_name() {}\n",
    );
    // Four files use one part each, two use the narrow function: no part beats it alone.
    for p in parts {
        write(
            dir.path(),
            &format!("src/w_{p}.rs"),
            &format!("pub fn w_{p}() {{\n    wide_part_{p}();\n}}\n"),
        );
    }
    for i in 0..2 {
        write(
            dir.path(),
            &format!("src/n_{i}.rs"),
            &format!("pub fn n_{i}() {{\n    narrow_only_name();\n}}\n"),
        );
    }
    let map = mapper().map(&request(dir.path()), &allow()).unwrap();
    assert_eq!(file_order(&map.map)[0], "src/wide.rs", "{}", map.map);
}

fn big_repo(root: &Path, files: usize, fns: usize) {
    for f in 0..files {
        let mut src = format!("pub struct Widget{f} {{\n    pub id: u64,\n}}\n\n");
        for k in 0..fns {
            let other = (f + k + 1) % files;
            src.push_str(&format!(
                "pub fn compute_value_{f}_{k}(input: &Widget{other}) -> Widget{f} {{\n    let _ = input.id;\n    Widget{f} {{ id: {k} }}\n}}\n\n"
            ));
        }
        write(root, &format!("crates/c{}/src/file_{f}.rs", f % 7), &src);
    }
}

#[test]
fn the_token_budget_is_a_hard_cap() {
    let dir = tempfile::tempdir().unwrap();
    big_repo(dir.path(), 60, 30);
    let m = mapper();
    let mut last = 0;
    for budget in [256, 300, 512, 1024, 2048, 4096, 8192] {
        let mut req = request(dir.path());
        req.budget_tokens = Some(budget);
        let map = m.map(&req, &allow()).unwrap();
        assert!(map.tokens <= budget, "{} > {budget}", map.tokens);
        assert_eq!(map.tokens, estimate_tokens(&map.map));
        assert_eq!(map.budget_tokens, budget);
        assert!(map.truncated, "60x30 symbols never fit {budget} tokens");
        assert!(
            map.symbols_shown >= last,
            "{budget}: {} < {last}",
            map.symbols_shown
        );
        assert!(
            map.tokens * 10 >= budget * 8,
            "{budget}: only {} tokens used",
            map.tokens
        );
        last = map.symbols_shown;
    }
    let mut default = request(dir.path());
    default.budget_tokens = None;
    assert_eq!(m.map(&default, &allow()).unwrap().budget_tokens, 2048);
    for bad in [0, 255, 8193] {
        let mut req = request(dir.path());
        req.budget_tokens = Some(bad);
        assert!(matches!(
            m.map(&req, &allow()),
            Err(RepoMapError::InvalidRequest(_))
        ));
    }
    let mut capped = request(dir.path());
    capped.max_files = Some(3);
    let map = m.map(&capped, &allow()).unwrap();
    assert_eq!(map.files_shown, 3);
    assert_eq!(file_order(&map.map).len(), 3);
    for bad in [0, 1001] {
        let mut req = request(dir.path());
        req.max_files = Some(bad);
        assert!(matches!(
            m.map(&req, &allow()),
            Err(RepoMapError::InvalidRequest(_))
        ));
    }
}

#[test]
fn sensitive_paths_traversal_and_symlinks_are_refused() {
    let outer = tempfile::tempdir().unwrap();
    let root = outer.path().join("ws");
    write(&root, "src/ok.rs", "pub fn visible_function() {}\n");
    write(&root, "config/settings.py", "API_KEY = \"sk-live-123\"\n");
    write(&root, ".env", "TOKEN=env-secret\n");
    write(
        &root,
        ".git/hooks/hook.py",
        "def git_hook_function():\n    pass\n",
    );
    write(&root, "keys/id_rsa", "-----BEGIN PRIVATE KEY-----\n");
    write(
        &root,
        "src/id_rsa.py",
        "def key_material_function():\n    pass\n",
    );
    write(&root, "certs/server.pem", "-----BEGIN CERTIFICATE-----\n");
    write(&root, "private/hidden.rs", "pub fn denied_by_policy() {}\n");
    let outside = outer.path().join("outside");
    write(&outside, "evil.rs", "pub fn outside_function() {}\n");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("link_out")).unwrap();
        std::os::unix::fs::symlink(outside.join("evil.rs"), root.join("src/evil_link.rs")).unwrap();
    }
    let private = root.join("private").canonicalize().unwrap();
    let deny: DenyFn = Arc::new(move |p: &Path, _| p.starts_with(&private));
    let m = mapper();
    let map = m.map(&request(&root), &deny).unwrap();
    assert!(map.map.contains("visible_function"), "{}", map.map);
    assert!(map.map.contains("API_KEY"));
    for hidden in [
        "sk-live-123",
        "env-secret",
        "git_hook_function",
        "key_material_function",
        "denied_by_policy",
        "outside_function",
        "id_rsa",
        ".pem",
    ] {
        assert!(!map.map.contains(hidden), "{hidden} exposed:\n{}", map.map);
    }

    let refused = |path: &str| {
        let mut req = request(&root);
        req.path = Some(path.into());
        m.map(&req, &deny)
    };
    assert_eq!(refused("..").unwrap_err(), RepoMapError::OutsideRoot);
    assert_eq!(
        refused("src/../../outside").unwrap_err(),
        RepoMapError::OutsideRoot
    );
    assert_eq!(
        refused(outside.to_str().unwrap()).unwrap_err(),
        RepoMapError::OutsideRoot
    );
    #[cfg(unix)]
    assert_eq!(refused("link_out").unwrap_err(), RepoMapError::OutsideRoot);
    assert_eq!(refused(".git").unwrap_err(), RepoMapError::SensitivePath);
    assert_eq!(
        refused(".git/hooks").unwrap_err(),
        RepoMapError::SensitivePath
    );
    assert_eq!(refused(".env").unwrap_err(), RepoMapError::SensitivePath);
    assert_eq!(
        refused("keys/id_rsa").unwrap_err(),
        RepoMapError::SensitivePath
    );
    assert_eq!(refused("private").unwrap_err(), RepoMapError::SensitivePath);
    assert_eq!(refused("missing/dir").unwrap_err(), RepoMapError::NotFound);
    assert!(matches!(
        refused("a\0b"),
        Err(RepoMapError::InvalidRequest(_))
    ));

    let scoped = refused("src").unwrap();
    assert_eq!(scoped.scope, "src");
    assert!(scoped.map.contains("src/ok.rs:"), "{}", scoped.map);
    let one_file = refused(root.join("src/ok.rs").to_str().unwrap()).unwrap();
    assert_eq!(one_file.scope, "src/ok.rs");
    assert_eq!(one_file.files_scanned, 1);
}

#[test]
fn skipped_files_never_reach_the_map() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "src/lib.rs", "pub fn kept_function() {}\n");
    write(root, ".gitignore", "ignored/\n");
    write(root, "ignored/gen.rs", "pub fn ignored_function() {}\n");
    write(
        root,
        "node_modules/pkg/index.ts",
        "export function vendored_function() {}\n",
    );
    write(root, "Cargo.lock", "[[package]]\nname = \"x\"\n");
    let long_line = format!(
        "export function minified_function() {{ return {}; }}\n",
        "1+".repeat(4000)
    );
    write(root, "dist/app.min.js", &long_line);
    write(root, "src/long.ts", &long_line);
    std::fs::write(
        root.join("src/binary.rs"),
        b"pub fn binary_function() {}\0\x01\x02",
    )
    .unwrap();
    let huge = "pub fn huge_function() {}\n".repeat(50_000);
    write(root, "src/huge.rs", &huge);
    let map = mapper().map(&request(root), &allow()).unwrap();
    assert!(map.map.contains("kept_function"), "{}", map.map);
    for skipped in [
        "ignored_function",
        "vendored_function",
        "minified_function",
        "binary_function",
        "huge_function",
        "Cargo.lock",
    ] {
        assert!(!map.map.contains(skipped), "{skipped}:\n{}", map.map);
    }
    assert_eq!(map.files_scanned, 1);
}

fn set_mtime(path: &Path, when: SystemTime) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(when).unwrap();
}

#[test]
fn cache_hits_give_the_same_map_and_changes_are_seen() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    rank_repo(dir.path());
    let files = 10;
    let config = RepoMapConfig {
        disk_dir: Some(cache_dir.path().to_path_buf()),
        ..RepoMapConfig::default()
    };
    let m = RepoMapper::new(config.clone());
    let cold = m.map(&request(dir.path()), &allow()).unwrap();
    assert_eq!((cold.cache.hits, cold.cache.misses), (0, files));
    let warm = m.map(&request(dir.path()), &allow()).unwrap();
    assert_eq!((warm.cache.hits, warm.cache.misses), (files, 0));
    assert_eq!(warm.map, cold.map);

    let changed = write(
        dir.path(),
        "src/leaf.rs",
        "pub fn lonely_function_name() {}\npub fn brand_new_function() {}\n",
    );
    set_mtime(&changed, SystemTime::now() + Duration::from_secs(5));
    let after = m.map(&request(dir.path()), &allow()).unwrap();
    assert_eq!((after.cache.hits, after.cache.misses), (files - 1, 1));
    assert!(after.map.contains("brand_new_function"), "{}", after.map);

    // A fresh mapper (a restarted host) reads the disk cache: nothing is parsed again.
    let restarted = RepoMapper::new(config);
    let again = restarted.map(&request(dir.path()), &allow()).unwrap();
    assert_eq!((again.cache.hits, again.cache.misses), (files, 0));
    assert_eq!(again.map, after.map);
}

#[test]
fn a_warm_map_of_200_files_takes_under_150_ms() {
    let dir = tempfile::tempdir().unwrap();
    big_repo(dir.path(), 200, 8);
    let m = mapper();
    let mut req = request(dir.path());
    req.budget_tokens = Some(2048);
    let cold = m.map(&req, &allow()).unwrap();
    assert_eq!(cold.files_scanned, 200);
    assert_eq!(cold.cache.misses, 200);
    let mut best = Duration::MAX;
    for _ in 0..3 {
        let started = Instant::now();
        let warm = m.map(&req, &allow()).unwrap();
        best = best.min(started.elapsed());
        assert_eq!(warm.cache.misses, 0);
        assert_eq!(warm.map, cold.map);
    }
    assert!(best < Duration::from_millis(150), "warm map took {best:?}");
}

#[test]
fn default_arguments_and_keyword_lines_never_carry_values() {
    let py = extract(
        Path::new("a.py"),
        b"def fetch(token=\"sk-live-py\", retries=3, *, mode: str = 'x'):\n    pass\n",
    );
    assert_eq!(
        def(&py, "fetch").signature,
        "def fetch(token=…, retries=…, *, mode: str = …)"
    );
    let ts = extract(
        Path::new("a.ts"),
        b"export function connect(token = \"sk-live-ts\", port: number = 8080): void {}\n",
    );
    assert_eq!(
        def(&ts, "connect").signature,
        "export function connect(token = …, port: number = …): void"
    );
    let kt = extract(
        Path::new("a.kt"),
        b"fun login(token: String = \"sk-live-kt\") {}\nclass Client(val key: String = \"sk-live-kc\")\n",
    );
    assert_eq!(def(&kt, "login").signature, "fun login(token: String = …)");
    assert_eq!(
        def(&kt, "Client").signature,
        "class Client(val key: String = …)"
    );
    let swift = extract(
        Path::new("a.swift"),
        b"func login(token: String = \"sk-live-sw\") {}\n",
    );
    assert_eq!(
        def(&swift, "login").signature,
        "func login(token: String = …)"
    );
    let sh = extract(
        Path::new("a.sh"),
        b"function load() { echo \"sk-live-sh\"; }\n",
    );
    assert_eq!(def(&sh, "load").signature, "function load");
    for tags in [&py, &ts, &kt, &swift, &sh] {
        assert!(
            tags.defs.iter().all(|d| !d.signature.contains("sk-live")),
            "{tags:?}"
        );
    }
}

#[test]
fn build_output_folders_are_skipped_without_an_ignore_file() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "src/lib.rs", "pub fn kept_function() {}\n");
    for folder in ["target/debug", "dist", "build", "coverage", "out"] {
        write(
            dir.path(),
            &format!("{folder}/gen.rs"),
            "pub fn generated_output_function() {}\n",
        );
    }
    let map = mapper().map(&request(dir.path()), &allow()).unwrap();
    assert!(
        !map.map.contains("generated_output_function"),
        "{}",
        map.map
    );
    assert_eq!(map.files_scanned, 1);
}

#[test]
fn a_scoped_map_never_shrinks_the_disk_cache() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    rank_repo(dir.path());
    write(dir.path(), "docs/guide.md", "# Guide\n");
    let config = RepoMapConfig {
        disk_dir: Some(cache_dir.path().to_path_buf()),
        ..RepoMapConfig::default()
    };
    let m = RepoMapper::new(config.clone());
    let full = m.map(&request(dir.path()), &allow()).unwrap();
    assert_eq!(full.cache.misses, 11);
    // A scoped map that parses again (a changed file) writes the cache for its scope only.
    let changed = write(
        dir.path(),
        "src/leaf.rs",
        "pub fn lonely_function_name() {}\npub fn more() {}\n",
    );
    set_mtime(&changed, SystemTime::now() + Duration::from_secs(5));
    let mut scoped = request(dir.path());
    scoped.path = Some("src".into());
    assert_eq!(m.map(&scoped, &allow()).unwrap().cache.misses, 1);
    // After a restart the whole tree is still warm.
    let restarted = RepoMapper::new(config);
    let again = restarted.map(&request(dir.path()), &allow()).unwrap();
    assert_eq!((again.cache.hits, again.cache.misses), (11, 0));
}
