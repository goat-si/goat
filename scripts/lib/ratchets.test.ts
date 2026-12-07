import test from 'node:test';
import assert from 'node:assert/strict';
import { analyzeRustSource, analyzePlaceholderSource } from './ratchets.ts';
import { SPAWN_GUARD_ALLOWLIST } from './spawn-guard-allowlist.ts';
import { windowsSpawnFindings } from './ratchet-windows-spawns.ts';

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

test('Rust size boundary and test paths', () => {
  assert.equal(analyzeRustSource('crates/a/src/lib.rs', 'x\n'.repeat(1000)).length, 0);
  assert.equal(analyzeRustSource('crates/a/src/lib.rs', 'x\n'.repeat(1001))[0].line, 1001);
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
test('pre_exec hooks count in production Rust outside the allowlist cap, never in tests or comments', () => {
  const hooks = (file: string, text: string) =>
    analyzeRustSource(file, text).filter(x => x.ratchet === 'production-pre-exec').map(x => x.line);
  const text = 'cmd.pre_exec(|| Ok(()));\n// cmd.pre_exec(f)\n#[cfg(test)]\nmod tests { fn t() { c.pre_exec(f); } }\ncmd . pre_exec (f);\n';
  assert.deepEqual(hooks('crates/a/src/lib.rs', text), [1, 5]);
  assert.deepEqual(hooks('crates/a/tests/spawn.rs', text), []);
  assert.deepEqual(hooks('crates/goat2-engine-acp/src/sign_in.rs', text), [5]);
  assert.deepEqual(hooks('crates/goat2-host/src/shell_environment.rs', 'c.pre_exec(f);\n'), []);
  assert.deepEqual(hooks('crates/a/src/lib.rs', 'std::os::unix::process::CommandExt::pre_exec(&mut c, f);\n'), [1]);
  assert.deepEqual(hooks('crates/a/src/lib.rs', '#[cfg(all(test, unix))]\nmod t { c.pre_exec(f); }\n#[cfg(all(unix, not(test)))]\nfn p() { c.pre_exec(f); }\n'), [4]);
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
