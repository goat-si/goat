import test from 'node:test';
import assert from 'node:assert/strict';
import { analyzeRustSource, analyzePlaceholderSource } from './ratchets.ts';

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
