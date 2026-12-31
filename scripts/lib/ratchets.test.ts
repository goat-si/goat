// discipline-allow: test-bloat-ratio These fixtures exercise the new classifier and pinned Git tree reader.
import '../../packages/shared/src/testing/gitEnv.setup.ts';
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  RATCHET_DESCRIPTIONS, RATCHET_IDS, analyzeRustSource, analyzePlaceholderSource, analyzeSource,
  evaluateRatchets, formatRatchetReport, staleAllowlistFindings, stalePlaceholderWaitStateFindings,
  type RatchetConfig, type RatchetId, type RatchetFinding,
} from './ratchets.ts';
import {
  ANDROID_GLYPH_EXCLUDED_FILES,
  IOS_GLYPH_EXCLUDED_FILES,
  NATIVE_MOBILE_DESCRIPTIONS,
  NATIVE_MOBILE_MAX_FILE_LINES,
  NATIVE_MOBILE_RATCHET_IDS,
  analyzeNativeMobileSource,
} from './ratchet-native-mobile.ts';
import {
  TEST_BLOAT_DESCRIPTIONS, TEST_BLOAT_RATCHET_IDS, checkDownwardOnlyCeilings, loadBaseRatchetConfig,
  countCommentLines, inlineTestLines, isAuthoredCodeFile, isAuthoredTestFile, measureTestBloatRatchets,
} from './ratchet-test-bloat.ts';
import { execFileSync } from 'node:child_process';
import { homedir } from 'node:os';
import { rustModuleDeclarations, rustTestOnlyFiles } from './ratchet-source.ts';
import { SPAWN_GUARD_ALLOWLIST } from './spawn-guard-allowlist.ts';
import { windowsSpawnFindings } from './ratchet-windows-spawns.ts';
import { windowsReadonlySyncFindings, windowsSplitPathsFindings } from './ratchet-windows-sync.ts';
import * as NodeCrypto from 'node:crypto';
import * as NodeFS from 'node:fs';
import * as NodePath from 'node:path';
import {
  PROMPT_CONTRACT_SCHEMAS,
  PROMPT_REGISTRY_FILE,
  canonicalJson,
  listedContractSchema,
  measurePromptBudget,
  productionPart,
  promptBudgetFindings,
  rustItem,
  rustStringLiteralBytes,
} from './ratchets-prompt-budget.ts';

const repoRoot = NodePath.resolve(import.meta.dirname, '../..');

test('use-render-phase-calls counts useRenderPhase calls in production web code only', () => {
  const lines = (file: string, source: string) => analyzeSource(file, source).filter(x => x.ratchet === 'use-render-phase-calls').map(x => x.line);
  const source = 'export function useA() {\n  const a = useRenderPhase(() => 1);\n  useRenderPhase(() => {});\n  return a;\n}\n';
  assert.deepEqual(lines('apps/web/src/a/useA.ts', source), [2, 3]);
  assert.deepEqual(lines('apps/web/src/a/useA.test.ts', source), []);
  assert.deepEqual(lines('apps/web/src/lib/renderPhase.ts', 'export function useRenderPhase<T>(run: () => T): T {\n  return run();\n}\n'), []);
});

test('rust-production-unwrap-expect counts unwrap and expect calls in production code only', () => {
  const lines = (file: string, source: string) => analyzeRustSource(file, source).filter(x => x.ratchet === 'rust-production-unwrap-expect').map(x => x.line);
  const source = [
    'fn a(x: Option<u8>) -> u8 { x.unwrap() }',
    'fn b(x: Result<u8, E>) -> u8 { x.expect("msg") }',
    'fn c(x: Option<u8>) -> u8 {',
    '    x',
    '        .unwrap ()',
    '}',
    'fn d(x: Option<u8>) -> u8 { x.unwrap_or(1) + x.unwrap_or_else(|| 2) + x.unwrap_or_default() }',
    'fn e(r: Result<u8, E>) -> E { r.expect_err("e") }',
    '// x.unwrap() in a line comment',
    '/* x.expect("a") /* nested */ x.unwrap() */',
    'const S: &str = "foo.unwrap()";',
    'const R: &str = r#"bar.expect("x")"#;',
    "const C: char = '.'; fn f(x: Option<u8>) { let _ = x.unwrap(); }",
    '#[cfg(test)]',
    'mod tests {',
    '    #[test] fn t() { Some(1).unwrap(); Ok::<u8, ()>(1).expect("t"); }',
    '}',
    '#[cfg(test)]',
    'impl Foo { fn helper(&self) { self.x.unwrap(); } }',
    'fn g(v: Vec<u8>) {',
    '    #[cfg(test)]',
    '    { v.first().unwrap(); }',
    '    #[cfg(test)]',
    '    let _ = v.last().expect("t");',
    '    v.get(0).expect("prod");',
    '}',
    '#[cfg(not(test))]',
    'fn h(x: Option<u8>) { x.unwrap(); }',
    '#[cfg(test)]',
    'static T: HashMap<u8, u8> = build().unwrap();',
    'fn i(x: Option<u8>) { x.unwrap(); }',
    'fn j(x: u8, y: Option<u8>) -> u8 {',
    '    match x {',
    '        #[cfg(test)]',
    '        0 if x<y.unwrap_or(0) => 1,',
    '        _ => y.unwrap(),',
    '    }',
    '}',
  ].join('\n');
  assert.deepEqual(lines('crates/a/src/lib.rs', source), [1, 2, 5, 13, 25, 28, 31, 36]);
  assert.deepEqual(lines('crates/a/src/bin/tool.rs', 'fn main() { run().unwrap(); }'), [1]);
  for (const file of ['crates/a/src/foo_tests.rs', 'crates/a/src/tests.rs', 'crates/a/src/tests/it.rs', 'crates/a/tests/it.rs', 'crates/a/build.rs', 'crates/a/benches/b.rs']) {
    assert.deepEqual(lines(file, 'fn main() { run().unwrap(); }'), [], file);
  }
});

test('rust-production-unwrap-expect treats cfg(all(test, ...)) with nested predicates as test code', () => {
  const lines = (source: string) => analyzeRustSource('crates/a/src/lib.rs', source).filter(x => x.ratchet === 'rust-production-unwrap-expect').map(x => x.line);
  const source = [
    '#[cfg(all(test, not(windows)))]',
    'mod tests {',
    '    fn helper(x: Option<u8>) -> u8 { x.unwrap() }',
    '}',
    '#[cfg(all(unix, any(test, feature = "test-support")))]',
    'fn fixture(x: Option<u8>) -> u8 { x.expect("fixture") }',
    '#[cfg(all(not(test), unix))]',
    'fn real(x: Option<u8>) -> u8 { x.unwrap() }',
    '#[cfg(all(unix, not(windows)))]',
    'fn also_real(x: Option<u8>) -> u8 { x.unwrap() }',
  ].join('\n');
  assert.deepEqual(lines(source), [6, 8, 10]);
});

test('rust-production-unwrap-expect leaves out files loaded only by a #[cfg(test)] mod declaration', () => {
  const modules = new Map([
    ['crates/a/src/lib.rs', [
      '#[cfg(test)]',
      'mod test_support;',
      '#[cfg(test)]',
      '#[path = "fakes/fake.rs"]',
      'mod fake;',
      'mod prod;',
      '// #[cfg(test)] mod commented;',
      'const S: &str = "#[cfg(test)] mod quoted;";',
      '#[cfg(test)]',
      'mod tests {',
      '    mod inline_child;',
      '}',
    ].join('\n')],
    ['crates/a/src/test_support.rs', 'mod nested;\n'],
    ['crates/a/src/engine.rs', '#[cfg(test)] pub(crate) mod kit;\npub mod live;\n'],
    ['crates/a/src/net/mod.rs', '#[cfg(all(test, unix))]\nmod harness;\n#[cfg(not(test))]\nmod real;\n'],
    ['crates/a/src/forge_tests.rs', '#[path = "forge_regressions.rs"]\nmod regressions;\n#[path = "shared.rs"]\nmod shared;\n'],
    ['crates/a/src/prod.rs', '#[path = "shared.rs"]\npub mod shared;\n#[cfg(all(any(test, feature = "test-support"), unix))]\npub mod fake_core;\n'],
    // Loaded by an inline module of a production file, so it stays production although a test declaration names it too.
    ['crates/a/src/lib2.rs', '#[cfg(test)]\n#[path = "shared2.rs"]\nmod shared2;\n'],
    ['crates/a/src/prod2.rs', 'mod inner {\n    #[path = "../shared2.rs"]\n    mod shared2;\n}\n'],
    // A src/bin file is a crate root: its modules sit beside it.
    ['crates/a/src/bin/tool.rs', '#[cfg(test)]\nmod helper;\n'],
  ]);
  const declarations = new Map([...modules].map(([file, text]) => [file, rustModuleDeclarations(file, text)]));
  assert.deepEqual([...rustTestOnlyFiles(declarations)].sort(), [
    'crates/a/src/bin/helper.rs', 'crates/a/src/bin/helper/mod.rs',
    'crates/a/src/engine/kit.rs', 'crates/a/src/engine/kit/mod.rs',
    'crates/a/src/fakes/fake.rs',
    'crates/a/src/forge_regressions.rs',
    'crates/a/src/net/harness.rs', 'crates/a/src/net/harness/mod.rs',
    'crates/a/src/test_support.rs', 'crates/a/src/test_support/mod.rs',
    'crates/a/src/test_support/nested.rs', 'crates/a/src/test_support/nested/mod.rs',
  ]);
});

test('Windows split_paths ratchet sends PATH splits through path_env', () => {
  const check = (file: string, source: string) => windowsSplitPathsFindings(file, source).map(x => x.line);
  assert.deepEqual(check('crates/a/src/lib.rs', 'fn a(p: &OsStr) { for d in std::env::split_paths(p) {} }\nfn b(p: &OsStr) { goat2_engine_api::path_env::split_paths(p); }\n#[cfg(unix)]\nfn c(p: &OsStr) { std::env::split_paths(p); }\n// std::env::split_paths in a comment\nfn d(p: Option<&str>) { p.map(std::env::split_paths); }'), [1, 6]);
  assert.deepEqual(check('crates/goat2-engine-api/src/path_env.rs', 'fn s(p: &OsStr) { std::env::split_paths(p); }'), []);
  assert.deepEqual(check('crates/a/src/lib.rs', 'use std::env;\nfn a(p: &OsStr) { env::split_paths(p); }\nuse std::env::{self, split_paths};\nfn b(p: &OsStr) { crate::path_env::split_paths(p); goat2_engine_api::path_env::split_paths(p); }'), [2, 3]);
  assert.deepEqual(check('crates/a/tests/it.rs', 'fn s(p: &OsStr) { std::env::split_paths(p); }'), []);
});

test('Windows read-only sync ratchet flags folder syncs outside Unix-only code', () => {
  const check = (file: string, source: string) => windowsReadonlySyncFindings(file, source).map(x => x.line);
  assert.deepEqual(check('crates/a/src/lib.rs', [
    'fn bad(dir: &Path) -> io::Result<()> {',
    '    std::fs::File::open(dir)?.sync_all()',
    '}',
    'fn chained(dir: &Path) -> io::Result<()> { File::open(dir).and_then(|d| d.sync_all()) }',
    'fn gated(dir: &Path) -> io::Result<()> {',
    '    #[cfg(unix)]',
    '    std::fs::File::open(dir)?.sync_all()?;',
    '    Ok(())',
    '}',
    'fn best_effort(dir: &Path) { if let Ok(folder) = std::fs::File::open(dir) { let _ = folder.sync_all(); } }',
    'fn written(p: &Path) -> io::Result<()> { let f = File::create(p)?; f.sync_all() }',
    'fn ignored(dir: &Path) { let _ = std::fs::File::open(dir).and_then(|d| d.sync_all()); }',
    'fn propagated(dir: &Path) -> io::Result<()> { let _ = File::open(dir)?.sync_all()?; Ok(()) }',
    'fn dropped(dir: &Path) { File::open(dir).and_then(|f| f.sync_all()).ok(); }',
    'fn bound(dir: &Path) { let r = File::open(dir).and_then(|f| f.sync_all()); log(r); }',
    '#[cfg(test)] mod t { fn t(d: &Path) { File::open(d).unwrap().sync_all().unwrap(); } }',
  ].join('\n')), [2, 4, 13, 15]);
  assert.deepEqual(check('crates/a/src/unix.rs', '#![cfg(unix)]\nfn f(d: &Path) { File::open(d).unwrap().sync_all().unwrap(); }'), []);
  assert.deepEqual(check('crates/a/tests/it.rs', 'fn f(d: &Path) { File::open(d).unwrap().sync_all().unwrap(); }'), []);
});

test('Windows child process ratchet detects missing hide settings in each language', () => {
  const check = (file: string, source: string) => windowsSpawnFindings(file, source).map(x => x.line);
  assert.deepEqual(check('crates/a/src/lib.rs', 'fn good() { let mut c = Command::new("x"); c.no_console_window(); }\nfn bad() { Command::new("x"); }\n#[cfg(test)] mod t { fn t() { Command::new("x"); } }'), [2]);
  assert.deepEqual(check('apps/desktop/src/a.ts', 'import { spawn as run } from "node:child_process";\nrun("x", [], { windowsHide: true });\nrun("x");'), [3]);
  assert.deepEqual(check('pen/internal/cli/a.go', 'package cli\nfunc good() { c := exec.Command("x"); hideWindow(c) }\nfunc bad() { exec.Command("x") }'), [3]);
  assert.deepEqual(check('pen/internal/cli/a_linux.go', 'package cli\nfunc f() { exec.Command("x") }'), []);
});

test('Windows scan excludes Unix cfg items, test fixtures and recognizes Go function literals', () => {
  const check = (file: string, source: string) => windowsSpawnFindings(file, source).map(x => x.line);
  assert.deepEqual(check('crates/a/src/lib.rs', '#[cfg(unix)]\nmod unix { fn f() { Command::new("x"); } }\n#[cfg(any(unix, windows))]\nfn both() { Command::new("x"); }'), [4]);
  assert.deepEqual(check('crates/a/src/unix.rs', '#![cfg(target_os = "linux")]\nfn f() { Command::new("x"); }'), []);
  assert.deepEqual(check('pen/internal/cli/a.go', 'package cli\nvar run = func() { c := exec.Command("x"); hideWindow(c) }\nvar bad = func() { exec.Command("x") }'), [3]);
  assert.deepEqual(check('pen/internal/cli/a.go', '//go:build !windows\npackage cli\nfunc f() { exec.Command("x") }'), []);
  assert.deepEqual(check('apps/desktop/src/test-fixtures/x.js', 'import {spawn} from "node:child_process"; spawn("x");'), []);
});

test('Windows scan binds hide settings to each child and respects cfg blocks and platform branches', () => {
  const check = (file: string, source: string) => windowsSpawnFindings(file, source).map(x => x.line);
  assert.deepEqual(check('crates/a/src/lib.rs', 'fn f() {\nlet mut a = Command::new("a"); a.no_console_window();\nlet b = Command::new("b");\n#[cfg(unix)] { Command::new("unix"); }\n#[cfg(not(windows))] let x = { Command::new("unix"); };\n}'), [3]);
  assert.deepEqual(check('pen/internal/cli/a.go', 'package p\nfunc f() {\na := exec.Command("a"); hideWindow(a)\nb := exec.Command("b"); _ = b\n}'), [4]);
  assert.deepEqual(check('apps/a/src/a.js', 'const { spawn: run } = require("node:child_process");\nconst opts = {windowsHide: true};\nrun("good", [], opts);\nrun("bad");\nif (process.platform !== "win32") { run("unix"); }\nprocess.platform === "win32" ? run("win", [], {windowsHide:true}) : run("unix");'), [4]);
  assert.deepEqual(check('apps/a/src/a.js', 'const cp = require("child_process");\nlet opts = {windowsHide: true};\nopts = {};\ncp.spawn("bad", [], opts);\ncp.spawn("bad", [], {windowsHide: true, ...opts});'), [4, 5]);
  assert.deepEqual(check('apps/a/src/a.js', 'const cp = require("child_process");\ncp.exec("bad", () => {}, {windowsHide:true});\ncp.spawn("bad", [], () => {}, {windowsHide:true});'), [2, 3]);
  assert.deepEqual(check('crates/a/src/lib.rs', 'fn f() {\nlet mut c = Command::new("x");\nc.arg("x").creation_flags(CREATE_NO_WINDOW);\nlet mut d = Command::new("y"); d.no_console_window_with(5);\n}'), []);
  assert.deepEqual(check('crates/a/src/lib.rs', 'fn f() {\nlet mut c = Command::new("x");\nc.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);\n}'), [3]);
  assert.deepEqual(check('crates/a/src/lib.rs', 'fn f() {\nlet mut c = Command::new("x");\nc = Command::new("y");\nc.no_console_window();\n}'), [2]);
  assert.deepEqual(check('crates/goat2-host-core/src/sandbox.rs', 'fn prepare_sandboxed_std_command() {\nCommand::new(program).no_console_window();\nCommand::new("other");\n}'), [3]);
  assert.deepEqual(check('pen/internal/cli/up.go', 'package p\nfunc spawnDetached() {\nstartDetachedCmd(func() { exec.Command(exe, "up", "--foreground") });\nexec.Command("other")\n}'), [4]);
});

test('Rust size boundary and test paths', () => {
  assert.equal(analyzeRustSource('crates/a/src/lib.rs', 'x\n'.repeat(1000)).length, 0);
  assert.equal(analyzeRustSource('crates/a/src/lib.rs', 'x\n'.repeat(1001))[0].line, 1001);
  assert.deepEqual(analyzeRustSource('crates/a/src/lib.rs', 'x\n'.repeat(5000)).map(x => x.ratchet), ['rust-file-lines-over-1000']);
  assert.deepEqual(analyzeRustSource('crates/a/src/lib.rs', 'x\n'.repeat(5001)).map(x => x.ratchet), ['rust-file-lines-over-1000', 'rust-file-lines-over-5000']);
  assert.equal(analyzeRustSource('crates/a/tests/a.rs', 'todo!();\n'.repeat(1001)).length, 0);
  assert.equal(analyzeRustSource('crates/a/src/tests.rs', 'todo!();\n'.repeat(1001)).length, 0);
});
test('Rust macros exclude comments strings and test modules', () => {
  const text = 'todo!();\n// todo!()\nlet s = "unimplemented!()";\n#[cfg(test)]\nmod tests { todo!(); }\nunimplemented!();\n';
  assert.deepEqual(analyzeRustSource('crates/a/src/lib.rs', text).map(x => x.line), [1, 6]);
  assert.equal(analyzeRustSource('crates/a/src/lib.rs', 'fn f() { todo!() }')[0].line, 1);
  assert.equal(analyzeRustSource('crates/a/src/lib.rs', '#[test]\nfn unit() { todo!(); }').length, 0);
  assert.deepEqual(analyzeRustSource('crates/a/src/lib.rs', '#[test]\nfn unit() { todo!(); }\nfn production() { unimplemented!(); }').map(x => x.line), [3]);
  assert.deepEqual(analyzeRustSource('crates/a/src/lib.rs', '#[tokio::test]\nasync fn unit() { todo!(); }').length, 0);
});
test('placeholder phrases detect literals, JSX and snapshot but not comments or unrelated strings', () => {
  const text = '// coming soon\nconst a = "not available yet";\nconst b = "coming soonish";\nconst c = <X snapshot={null}>coming soon</X>;\nconst d = "snapshot={null}";';
  assert.deepEqual(analyzePlaceholderSource('apps/web/src/a.tsx', text).map(x => x.line), [2, 4, 4]);
});
test('a listed runtime wait state is exempt once, in its own file, on the line that holds its sentence', () => {
  const placeholders = (findings: readonly { ratchet: string; line: number }[]) =>
    findings.filter(x => x.ratchet === 'unwired-stub-placeholders').map(x => x.line);
  const bounds = 'fn b() -> E { E::new("stale_reference", "Window bounds are not available yet for pointer input.") }\n';
  const cua = 'crates/goat2-host-cua/src/cua/live_control/plan.rs';
  assert.deepEqual(placeholders(analyzeRustSource(cua, bounds)), []);
  assert.deepEqual(placeholders(analyzeRustSource('crates/a/src/lib.rs', bounds)), [1], 'the same sentence elsewhere counts');
  assert.deepEqual(placeholders(analyzeRustSource(cua, bounds + bounds)), [2], 'a second copy counts');
  assert.deepEqual(placeholders(analyzeRustSource(cua, bounds + 'const S: &str = "Remote zoom is not available yet";\n')), [2], 'another refusal in the file counts');
  // The exemption covers only the match inside the listed sentence, in the text the detector reads: a comment or a
  // stub earlier on the same line never borrows it.
  assert.deepEqual(placeholders(analyzeRustSource(cua, 'let _ = "Remote zoom is not available yet"; // Window bounds are not available yet for pointer input.\n')), [1]);
  assert.deepEqual(placeholders(analyzeRustSource(cua, 'let _ = "Remote zoom is not available yet. Window bounds are not available yet for pointer input.";\n')), [1]);
});
test('an Unshipped refusal counts at every use, and its message literals in goat2-host-ports do not', () => {
  const placeholders = (findings: readonly { ratchet: string; line: number }[]) =>
    findings.filter(x => x.ratchet === 'unwired-stub-placeholders').map(x => x.line);
  const home = 'crates/goat2-host-ports/src/unshipped.rs';
  const definition = 'pub enum Unshipped { StopCascade }\nimpl Unshipped {\n    pub const fn message(self) -> &\'static str {\n        match self { Self::StopCascade => "stopCascade is not available yet" }\n    }\n}\n';
  assert.deepEqual(placeholders(analyzeRustSource(home, definition)), [], 'the one home of the texts is not counted twice');
  assert.deepEqual(placeholders(analyzeRustSource(home, definition + 'const S: &str = "Remote zoom is not available yet";\n')), [7], 'a loose literal in the home still counts');
  const uses = 'fn a() -> R { Unshipped::StopCascade.surface() }\nfn b() -> R {\n    goat2_host_ports::unshipped::Unshipped::Feed.surface()\n}\n';
  assert.deepEqual(placeholders(analyzeRustSource('crates/a/src/lib.rs', uses)), [1, 3], 'each use is one refusal');
  assert.deepEqual(placeholders(analyzeRustSource('crates/a/src/lib.rs', '// Unshipped::StopCascade\nlet s = "Unshipped::Feed";\nuse goat2_host_ports::unshipped::Unshipped;\n')), [], 'comments, strings and the bare type name do not count');
  assert.deepEqual(placeholders(analyzeRustSource('crates/a/src/lib.rs', '#[cfg(test)]\nmod tests { fn t() { Unshipped::StopCascade.surface(); } }\n')), [], 'test code does not count');
  assert.deepEqual(placeholders(analyzeRustSource('crates/a/tests/a.rs', uses)), []);
  assert.deepEqual(placeholders(analyzeRustSource('crates/a/src/lib.rs', 'fn r() -> &str { Unshipped::REASON }\n')), [], 'the reason constant is not a refusal');
  const imported = 'use goat2_host_ports::unshipped::Unshipped::{Feed, StopCascade};\nfn a() { Feed.surface(); }\nfn b() { Feed.message(); StopCascade.surface_error(); }\n';
  assert.deepEqual(placeholders(analyzeRustSource('crates/a/src/lib.rs', imported)), [2, 3, 3], 'a variant import still counts every call');
  assert.deepEqual(placeholders(analyzeRustSource('crates/a/src/lib.rs', 'use goat2_host_ports::unshipped::Unshipped;\nfn a() { Unshipped::Feed.surface(); }\nfn b() { Other.message(); }\n')), [2]);
});
test('a placeholder wait-state entry whose file or sentence is gone is a finding', () => {
  const plan = 'crates/goat2-host-cua/src/cua/live_control/plan.rs';
  const stale = (files: Record<string, string>) => stalePlaceholderWaitStateFindings('.', file => files[file]).map(x => x.file);
  assert.deepEqual(stale({ [plan]: 'fn b() { let _ = "Window bounds are not available yet for pointer input."; }\n' }), []);
  assert.deepEqual(stale({ [plan]: 'fn b() { let _ = "Remote zoom is not available yet"; } // Window bounds are not available yet for pointer input.\n' }), [plan]);
  assert.deepEqual(stale({}), [plan]);
  assert.deepEqual(stalePlaceholderWaitStateFindings(process.cwd()), [], 'the live list matches the code exactly');
});
test('pre_exec hooks count in production Rust outside the allowlist cap, never in tests or comments', () => {
  const hooks = (file: string, text: string) =>
    analyzeRustSource(file, text).filter(x => x.ratchet === 'production-pre-exec').map(x => x.line);
  const text = 'cmd.pre_exec(|| Ok(()));\n// cmd.pre_exec(f)\n#[cfg(test)]\nmod tests { fn t() { c.pre_exec(f); } }\ncmd . pre_exec (f);\n';
  assert.deepEqual(hooks('crates/a/src/lib.rs', text), [1, 5]);
  assert.deepEqual(hooks('crates/a/tests/spawn.rs', text), []);
  assert.deepEqual(hooks('crates/goat2-engine-acp/src/sign_in.rs', text), [5]);
  assert.deepEqual(hooks('crates/goat2-host-kit/src/shell_environment.rs', 'c.pre_exec(f);\n'), []);
  assert.deepEqual(hooks('crates/a/src/lib.rs', 'std::os::unix::process::CommandExt::pre_exec(&mut c, f);\n'), [1]);
  assert.deepEqual(hooks('crates/a/src/lib.rs', '#[cfg(all(test, unix))]\nmod t { c.pre_exec(f); }\n#[cfg(all(unix, not(test)))]\nfn p() { c.pre_exec(f); }\n'), [4]);
});
test('fork-only Command options count like pre_exec hooks; metadata getters and tests do not', () => {
  const hooks = (file: string, text: string) =>
    analyzeRustSource(file, text).filter(x => x.ratchet === 'production-pre-exec').map(x => x.line);
  const text = 'cmd.uid(0);\ncmd.gid(g);\ncmd . groups(&[1]);\ncmd.chroot("/x");\ncmd.setsid(true);\nlet u = meta.uid();\nif cred.gid() == 0 {}\nlet s = "cmd.uid(0)"; // cmd.gid(1)\nstd::os::unix::process::CommandExt::uid(&mut c, 0);\n';
  assert.deepEqual(hooks('crates/a/src/lib.rs', text), [1, 2, 3, 4, 5, 9]);
  assert.deepEqual(hooks('crates/a/tests/spawn.rs', text), []);
  assert.deepEqual(hooks('crates/goat2-engine-acp/src/sign_in.rs', 'cmd.uid(0);\n'), [1]);
});
test('a PRE_EXEC_ALLOWLIST entry with fewer hooks than its cap, or a missing file, is a finding', () => {
  const files: Record<string, string> = {
    'crates/goat2-host-kit/src/shell_environment.rs': 'c.pre_exec(f);\n',
    'crates/goat2-engine-acp/src/sign_in.rs': '// c.pre_exec(f)\n#[cfg(test)]\nmod t { fn x() { c.pre_exec(f); } }\n',
    'crates/goat2-engine-claude/src/auth/pty_unix.rs': 'c.pre_exec(f);\n',
  };
  const stale = staleAllowlistFindings('.', file => files[file]).map(x => x.file);
  assert.deepEqual(stale, ['crates/goat2-engine-acp/src/sign_in.rs', 'crates/goat2-host-cua/src/cua/driver/stdio_start.rs']);
  assert.deepEqual(staleAllowlistFindings(process.cwd()), [], 'the live allowlist matches the code exactly');
});
test('spawns, pipes and socketpairs count outside one direct spawn_locked/create_locked closure', () => {
  const sites = (file: string, text: string) =>
    analyzeRustSource(file, text).filter(x => x.ratchet === 'unlocked-spawns-and-pipes').map(x => x.line);
  const guarded = [
    'let c = spawn_locked(|| cmd.spawn())?;',
    'let c = goat2_engine_api::spawn_guard::spawn_locked(|| {\n    TokioChildProcess::builder(command)\n        .stderr(Stdio::piped())\n        .spawn()\n})?;',
    'let rc = spawn_locked(|| unsafe { libc::posix_spawn(&mut pid, p, &a, &b, v, e) });',
    'let (r, w) = create_locked(|| std::io::pipe())?;',
    'let rc = create_locked(|| unsafe { libc::openpty(&mut m, &mut s, null, null, &raw mut size) });',
    'let p = create_locked(move || UnixStream::pair());',
    'let p = unix_stream_pair()?;',
    'let p = create_locked(UnixStream::pair)?;',
    'let p = create_locked(std::os::unix::net::UnixStream::pair)?;',
    'let p = create_locked(std::io::pipe)?;',
    'fn pipe(a: u8) -> u8 { a }',
    'use libc::openpty;\nuse std::io::{pipe, PipeReader};\npub use nix::unistd::pipe as make_pipe;',
    'use libc::pipe; use libc::openpty;',
    '// cmd.spawn()\nlet s = "cmd.output()";',
    '#[cfg(test)]\nmod tests { fn t() { cmd.spawn(); cmd.output(); UnixStream::pair(); } }',
    'let s = response.status();\nif resp.status().is_success() {}\nreturn self.status();',
  ];
  for (const text of guarded) assert.deepEqual(sites('crates/a/src/lib.rs', text), [], text);
  const unguarded: Array<[string, number[]]> = [
    ['let c = cmd.spawn()?;', [1]],
    ['let c = Command::spawn(&mut cmd)?;', [1]],
    ['let o = cmd.output().await?;', [1]],
    ['let o = spawn_locked(|| cmd.output())?;', [1]],
    ['let s = spawn_locked(|| cmd.status())?;', [1]],
    ['let s = cmd.status();', [1]],
    ['let s = Command::new("git")\n    .arg("x")\n    .status()?;', [3]],
    ['let s = std::process::Command::status(&mut c)?;', [1]],
    ['let f = spawn_locked(|| async move { cmd.spawn() });', [1]],
    ['let f = spawn_locked(|| || cmd.spawn());', [1]],
    ['let f = spawn_locked(|| { let x = cmd.prepare().await; cmd.spawn() });', [1]],
    ['let f = other_call(|| cmd.spawn());', [1]],
    ['let (a, b) = UnixStream::pair()?;\nlet (c, d) = tokio::net::UnixStream::pair()?;', [1, 2]],
    ['let (r, w) = pipe()?;\nlet rc = libc::pipe(fds.as_mut_ptr());\nlet rc = libc::socketpair(1, 1, 0, p);', [1, 2, 3]],
    ['let rc = libc::posix_spawnp(&mut pid, p, &a, &b, v, e);', [1]],
    ['let rc = unsafe { libc::openpty(&mut m, &mut s, null, null, &raw mut size) };', [1]],
    ['fn f() -> impl Sized + use <> { cmd.spawn() }', [1]],
    ['m! { use cmd.spawn() };', [1]],
    ['let f = spawn_locked(|| { fn later() { Command::new("x").spawn(); } later });', [1]],
    ['let make = UnixStream::pair;\nlet p = make()?;', [1]],
    ['let make = std::io::pipe;\nlet f: fn() = libc::socketpair;', [1, 2]],
    ['let p = create_locked(|| make)(UnixStream::pair);', [1]],
  ];
  for (const [text, lines] of unguarded) assert.deepEqual(sites('crates/a/src/lib.rs', text), lines, text);
  assert.deepEqual(sites('crates/a/tests/spawn.rs', 'cmd.spawn();'), []);
  // A listed file passes up to its cap and fails past it. Any listed file will do: rows go as crates migrate.
  for (const [listed, { maxMatches }] of Object.entries(SPAWN_GUARD_ALLOWLIST).slice(0, 1)) {
    const spawns = (n: number) => 'c.spawn();\n'.repeat(n);
    assert.deepEqual(sites(listed, spawns(maxMatches)), []);
    assert.deepEqual(sites(listed, spawns(maxMatches + 1)), [maxMatches + 1]);
  }
});

test('prompt-budget counts production Rust string literals, skill cores, signature paths and listed MCP tools', () => {
  const rust = [
    'const A: &str = "abc"; // "comment"',
    '/* "block" */ const B: &str = r#"x"y"#;',
    "fn f<'a>(c: char) -> bool { c == '\"' || c == '\\'' || c == 'q' }",
    'const C: &[u8] = b"no";',
    'let s = "esc\\"aped";',
    'const MCP_CATALOG_GROUPS: &[CatalogGroup] = &[',
    '    CatalogGroup { label: "Index", paths: &["thread.read"] },',
    '];',
    '#[cfg(test)]',
    'mod tests { const T: &str = "test text does not count"; }',
  ].join('\n');
  assert.equal(productionPart(rust).includes('test text'), false);
  assert.equal(productionPart(rust).includes('thread.read'), false);
  // The split-out index (instructions_catalog.rs) declares it pub(super); it is dropped too.
  assert.equal(productionPart(rust.replace('const MCP_CATALOG_GROUPS', 'pub(super) const MCP_CATALOG_GROUPS')).includes('thread.read'), false);
  // abc (3) + x"y (3) + no (2) + esc\"aped (9)
  assert.equal(rustStringLiteralBytes(productionPart(rust)), 17);
  const skills = [
    'pub const SCREEN_CODE_SKILL_CORE: &str = "<screen_code>\\n\\',
    'abc</screen_code>";',
    'pub const PHONE_USE_SKILL_CORE: &str = "ph";',
    'pub const CODE_MODE_SKILL_CORE: &str = "cm";',
    'pub fn browser_skill_core(_l: impl Fn(&str) -> bool) -> String {',
    '    "br".to_owned()',
    '}',
    'pub fn computer_use_skill_core(p: P) -> String {',
    '    format!("cu {x}")',
    '}',
    'pub const OTHER: &str = "not resident";',
  ].join('\n') + '\n';
  const mcp = 'const CORE_SIGNATURE_PATHS: &[&str] = &[\n    "thread.read",\n    "task.create",\n];\nconst OTHER: &str = "x";\n';
  const screenSchema = { type: 'object', properties: { code: { type: 'string' } } };
  const registry = JSON.stringify([
    { path: 'surface.describe', name: 'goat_describe', listing: 'core', description: 'd', inputSchema: { type: 'object' } },
    { path: 'screen.run', name: 'goat_screen_run', listing: 'screen', description: 's' },
    { path: 'thread.read', name: 'goat_thread_read', description: 'not listed' },
  ]);
  const sources = {
    instructions: rust,
    registry,
    skills,
    mcp,
    contractSchemas: {
      'packages/contracts-rs/schema/ScreenRunRequest.schema.json': JSON.stringify(screenSchema),
      'packages/contracts-rs/schema/CodeRunRequest.schema.json': '{}',
    },
  };
  assert.equal(rustItem(skills, 'browser_skill_core').includes('"br"'), true);
  const findings = promptBudgetFindings(sources);
  assert.ok(findings.every(f => f.ratchet === 'prompt-budget'));
  assert.deepEqual(findings.map(f => f.weight), [
    17,
    '<screen_code>\\n\\\nabc</screen_code>'.length, 2, 2, 2, 6,
    'thread.readtask.create'.length,
    JSON.stringify({ name: 'goat_describe', description: 'd', inputSchema: { type: 'object' } }).length,
    JSON.stringify({ name: 'goat_screen_run', description: 's', inputSchema: screenSchema }).length,
  ]);
  // A renamed skill core, a missing signature list or an unsourced generated schema fails loudly.
  assert.throws(() => promptBudgetFindings({ ...sources, skills: 'pub const CODE_MODE_SKILL_CORE: &str = "x";\n' }), /SCREEN_CODE_SKILL_CORE not found/);
  assert.throws(() => promptBudgetFindings({ ...sources, mcp: '' }), /CORE_SIGNATURE_PATHS not found/);
  const unsourced = JSON.stringify([{ path: 'other.run', name: 'goat_other', listing: 'core', description: 'o' }]);
  assert.throws(() => promptBudgetFindings({ ...sources, registry: unsourced }), /has no input schema/);
});

test('prompt-budget listedContractSchema inlines defs and drops $schema, root title and format keywords only', () => {
  const schema = {
    $schema: 'https://json-schema.org/draft/2020-12/schema',
    title: 'Req',
    type: 'object',
    properties: {
      limits: { $ref: '#/$defs/L', description: 'kept' },
      format: { type: 'string', title: 'a property named format stays' },
    },
    $defs: { L: { type: 'object', description: 'def text loses to the referencing object', properties: { n: { type: 'integer', format: 'uint32', minimum: 1, maximum: 4 } } } },
  };
  assert.deepEqual(listedContractSchema(schema), {
    type: 'object',
    properties: {
      limits: { description: 'kept', type: 'object', properties: { n: { type: 'integer', minimum: 1, maximum: 4 } } },
      format: { type: 'string', title: 'a property named format stays' },
    },
  });
  assert.equal(canonicalJson({ b: [1, { d: 1, c: 'é' }], a: null }), '{"a":null,"b":[1,{"c":"é","d":1}]}');
});

test('prompt-budget listed contract schemas equal the Rust catalog listing (prompt_budget.json)', () => {
  const read = (file: string) => NodeFS.readFileSync(NodePath.join(repoRoot, file), 'utf8');
  const snapshot = JSON.parse(read('crates/goat2-host-core/src/core/prompt_budget.json')) as {
    tools: Record<string, number>;
    listedContractSchemaSha256: Record<string, string>;
  };
  const registry = JSON.parse(read(PROMPT_REGISTRY_FILE)) as { path: string; name: string }[];
  const measured = measurePromptBudget(repoRoot);
  for (const [path, file] of Object.entries(PROMPT_CONTRACT_SCHEMAS)) {
    const name = registry.find(e => e.path === path)?.name ?? '';
    const listed = canonicalJson(listedContractSchema(JSON.parse(read(file))));
    const sha = NodeCrypto.createHash('sha256').update(listed, 'utf8').digest('hex');
    assert.equal(sha, snapshot.listedContractSchemaSha256[name], `${name}: TS listed schema differs from the Rust catalog`);
    const bytes = measured.find(f => f.detail.startsWith(`${name} (`))?.weight;
    assert.equal(bytes, snapshot.tools[name], `${name}: ratchet bytes differ from prompt_budget.json`);
  }
});

test('ios-swift-file-lines-over-800 flags non-glyph Swift files >= 800 lines under apps/mobile-ios/Sources', () => {
  const check = (file: string, lines: number) =>
    analyzeNativeMobileSource(file, 'let x = 1\n'.repeat(lines))
      .filter(f => f.ratchet === 'ios-swift-file-lines-over-800')
      .map(f => [f.file, f.line]);

  assert.equal(NATIVE_MOBILE_MAX_FILE_LINES, 800);
  assert.deepEqual(check('apps/mobile-ios/Sources/Features/Threads/BigView.swift', 799), []);
  assert.deepEqual(check('apps/mobile-ios/Sources/Features/Threads/BigView.swift', 800), [
    ['apps/mobile-ios/Sources/Features/Threads/BigView.swift', 800],
  ]);
  assert.deepEqual(check('apps/mobile-ios/Sources/Core/BigClient.swift', 950), [
    ['apps/mobile-ios/Sources/Core/BigClient.swift', 950],
  ]);
  // Excluded pure vector glyph files never trigger even when >= 800 lines.
  for (const glyphFile of IOS_GLYPH_EXCLUDED_FILES) {
    assert.deepEqual(check(glyphFile, 1900), [], glyphFile);
  }
  assert.equal(IOS_GLYPH_EXCLUDED_FILES.has('apps/mobile-ios/Sources/DesignSystem/GoatProviderGlyph.swift'), true);
  assert.equal(IOS_GLYPH_EXCLUDED_FILES.has('apps/mobile-ios/Sources/DesignSystem/GoatFileEntryGlyph.swift'), true);
  // A file with a glyph basename placed outside the exact allowlisted path still counts.
  assert.equal(check('apps/mobile-ios/Sources/Features/Fake/GoatProviderGlyph.swift', 800).length, 1);
  // Tests, non-Swift files, and paths outside Sources/ are out of scope.
  for (const outOfScope of [
    'apps/mobile-ios/Tests/BigTest.swift',
    'apps/mobile-ios/Sources/DesignSystem/Readme.md',
    'apps/mobile/src/Big.swift',
  ]) {
    assert.deepEqual(check(outOfScope, 1200), [], outOfScope);
  }
});

test('android-kotlin-file-lines-over-800 flags non-glyph Kotlin files >= 800 lines under si/goat/mobile', () => {
  const check = (file: string, lines: number) =>
    analyzeNativeMobileSource(file, 'val x = 1\n'.repeat(lines))
      .filter(f => f.ratchet === 'android-kotlin-file-lines-over-800')
      .map(f => [f.file, f.line]);

  assert.deepEqual(check('apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/BigScreen.kt', 799), []);
  assert.deepEqual(check('apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/BigScreen.kt', 800), [
    ['apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/BigScreen.kt', 800],
  ]);
  // Excluded pure vector glyph file never triggers even when >= 800 lines.
  for (const glyphFile of ANDROID_GLYPH_EXCLUDED_FILES) {
    assert.deepEqual(check(glyphFile, 1700), [], glyphFile);
  }
  assert.equal(
    ANDROID_GLYPH_EXCLUDED_FILES.has(
      'apps/mobile-android/app/src/main/java/si/goat/mobile/designsystem/components/GoatProviderGlyph.kt',
    ),
    true,
  );
  // A file with the same basename outside the exact excluded path still counts.
  assert.equal(
    check('apps/mobile-android/app/src/main/java/si/goat/mobile/features/Fake/GoatProviderGlyph.kt', 800).length,
    1,
  );
  // Tests and files outside si/goat/mobile/ are out of scope.
  for (const outOfScope of [
    'apps/mobile-android/app/src/test/java/si/goat/mobile/BigTest.kt',
    'apps/mobile-android/app/src/androidTest/java/si/goat/mobile/BigTest.kt',
    'apps/mobile-android/app/src/main/java/other/pkg/Big.kt',
    'apps/mobile-android/app/src/main/java/si/goat/mobile/Big.java',
  ]) {
    assert.deepEqual(check(outOfScope, 1200), [], outOfScope);
  }
});

test('android-prod-java-util-base64 flags java.util.Base64 in main Kotlin/Java code, handles templates and Java comments/text blocks', () => {
  const lines = (file: string, source: string) =>
    analyzeNativeMobileSource(file, source)
      .filter(f => f.ratchet === 'android-prod-java-util-base64')
      .map(f => f.line);

  const sample = [
    'package si.goat.mobile.core.transport',
    'import java.util.Base64',
    '// Avoid java.util.Base64 on minSdk 24',
    '/** Pure Kotlin encoder (no java.util.Base64). */',
    'val note = "java.util.Base64 is API 26+"',
    'val raw = """java.util.Base64"""',
    'val msg = "error: ${describe("java.util.Base64 is unsupported")}"',
    'val escaped = "\\${java.util.Base64.getEncoder()}"',
    'fun encode(b: ByteArray): String = java.util.Base64.getUrlEncoder().encodeToString(b)',
    'fun decode(s: String): ByteArray = java . util . Base64.getDecoder().decode(s)',
    'fun inTemplate(b: ByteArray) = "${java.util.Base64.getEncoder().encodeToString(b)}"',
    'fun inRawTemplate(b: ByteArray) = """prefix ${Base64.getMimeDecoder().decode("")} suffix"""',
    'fun wildcard(b: ByteArray) = Base64.getEncoder().encodeToString(b)',
    'fun androidSafe(b: ByteArray) = android.util.Base64.encodeToString(b, android.util.Base64.NO_WRAP)',
  ].join('\n');

  assert.deepEqual(
    lines('apps/mobile-android/app/src/main/java/si/goat/mobile/core/transport/Codec.kt', sample),
    [2, 9, 10, 11, 12, 13],
  );
  // Java non-nested block comments containing /* and Java 17 text blocks with escaped \""" must not hide subsequent code.
  const javaSample = [
    '/* glob: foo/* */',
    'import java.util.Base64;',
    'class Legacy {',
    '  String s = """',
    '    escaped \\""" text with java.util.Base64',
    '    """;',
    '  void f() { java.util.Base64.getEncoder(); }',
    '}',
  ].join('\n');
  assert.deepEqual(lines('apps/mobile-android/app/src/main/java/other/Legacy.java', javaSample), [2, 7]);
  // Android tests and non-code assets are out of scope.
  assert.deepEqual(lines('apps/mobile-android/app/src/test/java/si/goat/mobile/CodecTest.kt', sample), []);
  assert.deepEqual(lines('apps/mobile-android/app/src/main/res/values/strings.xml', 'java.util.Base64'), []);
});

test('android-prod-reflection flags java.lang.reflect and Class.forName in si/goat/mobile code, handles templates and Java comments/text blocks', () => {
  const lines = (file: string, source: string) =>
    analyzeNativeMobileSource(file, source)
      .filter(f => f.ratchet === 'android-prod-reflection')
      .map(f => f.line);

  const sample = [
    'package si.goat.mobile.core.ffi',
    'import java.lang.reflect.Proxy',
    '// Do not call Class.forName on hot paths',
    '/* Nested /* java.lang.reflect.Method */ comment */',
    'val doc = "Class.forName and java.lang.reflect.Field"',
    'val raw = """Class.forName("x")"""',
    'val msg = "error: ${describe("Class.forName failed")}"',
    'fun load(name: String) = Class.forName(name)',
    'fun multiline(name: String) = Class',
    '  .forName(name)',
    'fun unwrap(e: Throwable) = (e as? java.lang.reflect.InvocationTargetException)?.targetException',
    'fun inTemplate(name: String) = "${Class.forName(name)}"',
    'fun inRawTemplate(name: String) = """prefix ${items.map { Class.forName(it) }} suffix"""',
    'fun safe() = MyClass.forName("not java.lang.Class") + Class.forNameHelper("x")',
  ].join('\n');

  assert.deepEqual(
    lines('apps/mobile-android/app/src/main/java/si/goat/mobile/core/ffi/Bridge.kt', sample),
    [2, 8, 9, 11, 12, 13],
  );
  const javaSample = [
    '/* path/* */',
    'class Helper {',
    '  String tb = """',
    '    escaped \\""" Class.forName("ignored")',
    '    """;',
    '  Class<?> f() throws Exception { return Class.forName("a"); }',
    '}',
  ].join('\n');
  assert.deepEqual(lines('apps/mobile-android/app/src/main/java/si/goat/mobile/core/ffi/Helper.java', javaSample), [6]);
  // Tests and packages outside si/goat/mobile are out of scope.
  assert.deepEqual(lines('apps/mobile-android/app/src/test/java/si/goat/mobile/BridgeTest.kt', sample), []);
  assert.deepEqual(lines('apps/mobile-android/app/src/main/java/other/pkg/Bridge.kt', sample), []);
});

test('android-lazy-unprefixed-dynamic-key flags keys without fixed text beside fixed keys and in scope extensions', () => {
  const found = (source: string) =>
    analyzeNativeMobileSource(`apps/mobile-android/app/src/main/java/si/goat/mobile/A.kt`, source)
      .filter(f => f.ratchet === 'android-lazy-unprefixed-dynamic-key').map(f => [f.line, f.detail]);
  const list = (...rows: string[]) => ['LazyColumn(', '  state = list, // item(key = it.id)', ') {', '  item(key = "footer") { Text(key = it.id) }', ...rows, '}'].join('\n');

  assert.deepEqual(found(list('  items(labels, key = { it.name }) { Row(it) }')), [[5, 'it.name']]);
  assert.deepEqual(found(list('  itemsIndexed(', '    items = labels,', '    key = { _, item -> item.name },', '  ) { _, _ -> }')), [[5, 'item.name']]);
  for (const key of ['"${it.thread}:${it.sha}"', 'section + it.id', 'it.env + ":" + it.job', 'stream.id ?: TAIL_KEY']) {
    assert.deepEqual(found(list(`  items(rows, contentType = { f(1, 2) }, key = { ${key} }) { }`)), [[5, key]], key);
  }
  for (const key of ['"label:${it.name}"', 'it.key', 'it.stableKey', 'keys[index]', 'reviewerKey(it.kind, it.id)', 'it.first']) {
    assert.deepEqual(found(list(`  items(rows, key = { ${key} }) { }`)), [], key);
  }
  assert.deepEqual(found(list('  item(key = FOOTER_KEY) { }', '  item(key = env) { }')), [[6, 'env']]);
  assert.deepEqual(found('LazyRow { items(rows, key = { it.id }) { } }'), [], 'no fixed key to meet');
  assert.deepEqual(found('private fun LazyListScope.rows() {\n  items(rows, key = { it.id }) { }\n}'), [[2, 'it.id']]);
  assert.deepEqual(found('fun LazyListScope.rows(all: List<Row>) =\n  items(all, key = { it.name }) { }\n\nval other = items(all, key = { it.id })'), [[2, 'it.name']]);
  assert.deepEqual(found('fun LazyListScope.rows(): Unit {\n  stickyHeader(name) { }\n}'), [[2, 'name']]);
  assert.deepEqual(found('LazyColumn {\n  item("top") { }\n  items(rows, { it.id }) { }\n  item(contentType = "a") { }\n}'), [[3, 'it.id']]);
  assert.deepEqual(found('LazyColumn {\n  item(key = "a") {\n    LazyRow { item(key = "b") { }; items(x, key = { it.id }) { } }\n  }\n}'), [[3, 'it.id']]);
});

const config: RatchetConfig = JSON.parse(NodeFS.readFileSync(NodePath.join(repoRoot, 'scripts/ratchets.json'), 'utf8'));

test('native mobile and test metrics are registered with matching descriptions and numeric limits', () => {
  const descriptions = { ...NATIVE_MOBILE_DESCRIPTIONS, ...TEST_BLOAT_DESCRIPTIONS };
  for (const id of [...NATIVE_MOBILE_RATCHET_IDS, ...TEST_BLOAT_RATCHET_IDS]) {
    assert.ok(RATCHET_IDS.includes(id), id);
    assert.equal(RATCHET_DESCRIPTIONS[id], descriptions[id], id);
    assert.equal(config.ratchets[id]?.description, descriptions[id], id);
    assert.equal(typeof config.ratchets[id]?.max, 'number', id);
  }
  for (const glyph of [...IOS_GLYPH_EXCLUDED_FILES, ...ANDROID_GLYPH_EXCLUDED_FILES]) {
    assert.equal(NodeFS.existsSync(NodePath.join(repoRoot, glyph)), true, `excluded glyph missing: ${glyph}`);
  }
});

test('only repo volume totals may exceed their recorded values', () => {
  const totals = ['test-files-total', 'test-lines-total', 'comment-lines-total'];
  const measured = {} as Record<RatchetId, RatchetFinding[]>;
  for (const id of RATCHET_IDS) {
    const max = config.ratchets[id].max + 1;
    measured[id] = [{ ratchet: id, weight: max, file: 'a.ts', line: 1, detail: id }];
    const next = { ratchets: { ...config.ratchets, [id]: { max } } };
    assert.equal(checkDownwardOnlyCeilings(config, next).length, totals.includes(id) ? 0 : 1, id);
  }
  const results = evaluateRatchets(measured, config);
  for (const item of results) {
    assert.equal(item.status, totals.includes(item.id) ? 'report' : 'fail', item.id);
    assert.equal(item.current, item.max + 1);
  }
  const report = formatRatchetReport(results, 1);
  assert.deepEqual([...report.matchAll(/\[REPORT\s*\]\s+(\S+)/g)].map(m => m[1]), totals);
  for (const max of [undefined, null, -1, 1.5, '5', NaN, Infinity]) {
    const invalid = { ratchets: { ...config.ratchets, 'test-lines-total': { max } } } as never;
    assert.equal(checkDownwardOnlyCeilings(invalid, config).length, 1);
    assert.equal(checkDownwardOnlyCeilings(config, invalid).length, 1);
  }
  assert.deepEqual(checkDownwardOnlyCeilings(config, { ratchets: { ...config.ratchets, 'test-files-over-1000': { max: 0 } } }), []);
  assert.equal(checkDownwardOnlyCeilings({ ratchets: { ...config.ratchets, previous: { max: 1 } } }, config).length, 1);
});

test('authored code and tests use the same exclusions at every root', () => {
  assert.equal(countCommentLines('// a\nconst u = "https://x";\n/* b\n c */\nconst r = /\\/\\//;\n', 'a.ts'), 3);
  assert.equal(countCommentLines('const re = /[/*]/;\nconst r2 = /["\']/; // ok\nconst a = 1;\n', 'a.ts'), 1);
  assert.equal(countCommentLines("fn f<'a>() { let s = \"a\n// no\nb\"; let r = r#\"// no\"#; /* outer /* inner */ */ }\n// ok\n", 'a.rs'), 2);
  assert.equal(countCommentLines('val s = """a\\"""\n// real\n', 'a.kt'), 1);
  for (const path of ['apps/web/src/a.test.tsx', 'crates/goat2-host/tests/it.rs', 'apps/mobile-ios/Tests/AppTests.swift',
    'apps/mobile-android/app/src/test/java/si/goat/A.kt', 'apps/desktop/src/snapShot/MacSnapShot.test.ts',
    'pen/route_test.go', 'foo-test.ts', '.github/scripts/gate.test.cjs', 'lib\\__tests__\\x.mts',
    'new/Tests/Helper.swift', 'kit/src/androidTestDebug/A.kt', 'src/store_tests/helpers.rs', 'src/test_support.rs']) {
    assert.ok(isAuthoredCodeFile(path) && isAuthoredTestFile(path), path);
  }
  for (const path of ['main.go', 'other/src/lib.rs', 'src/contest.ts', 'src/latest.java', 'src/testingGround/A.kt']) {
    assert.ok(isAuthoredCodeFile(path) && !isAuthoredTestFile(path), path);
  }
  for (const path of ['packages/contracts-rs/test/fixtures.gen.ts', 'test/readme.md', 'tests/x.d.cts', 'test/x.pb.go', 'a/fixtures/x-test.ts', 'a/__fixtures__/a.test.ts',
    'src/generated/A.swift', 'src/a.generated.test.ts', 'vendor/a_test.go', 'target/tests/a.rs', 'build/src/test/A.java']) {
    assert.ok(!isAuthoredCodeFile(path) && !isAuthoredTestFile(path), path);
  }
  assert.equal(countCommentLines('s := `\\` // first\ns = `// hidden\n/* hidden */` // last', 'a.go'), 2);
});

test('inline Rust tests use physical lines once, ignoring literals, nested comments and production cfgs', () => {
  const text = [
    '// #[test] fn fake() {}',
    '/* outer /* nested */ #[cfg(test)] mod fake {} */',
    'const RAW: &str = r##"quoted "# #[test] fn fake() {}"##;',
    '#[cfg(any(test, unix))] mod live {}',
    '#[cfg(all(not(test), unix))] fn live() {}',
    '#[cfg(all(unix, any(test, windows)))] fn live_too() {}',
    '#[cfg(test)] mod external;',
    '#[cfg(all(any(unix, windows),',
    '          test, not(target_arch = "x86")))]',
    'pub(crate) mod suite {',
    '    #[test] fn nested() { if true { let _ = b\'}\'; } }',
    '    // }',
    '    /* } /* } */ } */',
    '    const S: &str = "escaped \\" }";',
    '    const R: &[u8] = br#" } "#;',
    '',
    '}',
    'fn live_after() {}',
    '#[tokio::test(flavor = "current_thread")]',
    '#[should_panic]',
    'async fn single() {',
    '    panic!();',
    '}',
    'fn production() {}',
    '#[cfg(test)] fn helper() {} #[test] fn last() {}',
  ].join('\r\n');
  assert.deepEqual([...inlineTestLines('src/lib.rs', text)], [8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 19, 20, 21, 22, 23, 25]);
  for (const path of ['src/lib.ts', 'tests/it.rs', 'src/tests.rs', 'fixtures/sample.rs']) {
    assert.equal(inlineTestLines(path, text).size, 0, path);
  }
});

test('tree measurements use Git blob byte lengths and count only test lines in mixed Rust files', (t) => {
  const scratch = NodePath.join(homedir(), '.cache/goat2/scratch');
  NodeFS.mkdirSync(scratch, { recursive: true });
  const repo = NodeFS.mkdtempSync(NodePath.join(scratch, 'ratchet-tree-'));
  t.after(() => NodeFS.rmSync(repo, { recursive: true, force: true }));
  const git = (args: string[], input = '') => execFileSync('git', args, { cwd: repo, input, encoding: 'utf8' }).trim();
  git(['init', '--quiet', '--bare']);
  const blob = (file: string, text: string) => `100644 blob ${git(['hash-object', '-w', '--stdin'], text)}\t${file}\0`;
  const ref = git(['mktree', '-z'], [
    blob('한 글-test.ts', '// one\n'),
    blob('lib.rs', 'fn live() {}\n'.repeat(1001) + '#[cfg(test)]\nmod suite {\n#[test] fn t() {}\n}'),
    blob('tests.rs', '#[test]\nfn t() {}\n' + '\n'.repeat(999)),
    blob('route_test.go', 'package p // two'),
    blob('x.generated.rs', '// ignored\n#[test] fn t() {}'),
  ].join(''));
  assert.throws(() => loadBaseRatchetConfig(repo, 'not-a-ref'));
  const commitConfig = (body: string) => {
    const scripts = git(['mktree', '-z'], blob('ratchets.json', body) + blob('lib.ts', ''));
    const tree = git(['mktree'], `040000 tree ${scripts}\tscripts\n`);
    return git(['-c', 'user.name=CI', '-c', 'user.email=ci@example.invalid', 'commit-tree', tree, '-m', 'policy']);
  };
  for (const invalid of ['{', '{}', '{"baselineCommit":"abc","ratchets":{"fake":{"max":"0"}}}']) {
    assert.throws(() => loadBaseRatchetConfig(repo, commitConfig(invalid)));
  }
  const pinned = loadBaseRatchetConfig(repo, commitConfig('{"baselineCommit":"abc","ratchets":{"fake":{"max":0}}}'));
  assert.deepEqual(pinned.measured, { 'test-files-over-1000': 0 });
  const results = measureTestBloatRatchets(repo, ref);
  assert.deepEqual(TEST_BLOAT_RATCHET_IDS.map(id => results[id].reduce((sum, f) => sum + (f.weight ?? 1), 0)), [3, 1007, 1, 2]);
  assert.deepEqual(results['test-files-over-1000'].map(f => f.file), ['tests.rs']);
});
