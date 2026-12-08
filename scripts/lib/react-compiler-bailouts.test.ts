// Guard for the React Compiler bailout ratchets (scripts/lib/react-compiler-bailouts.ts, measureReactCompilerRatchets):
// the 2026-12-08 incident's shape, a hook writing ref.current during render, must fail check:ratchets with its location.
import test from "node:test";
import assert from "node:assert/strict";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { analyzeReactCompilerBailouts, isCompiledReactSource, loadWebCompiler, measureReactCompilerRatchets, unlistedBailouts } from "./react-compiler-bailouts.ts";
import { evaluateRatchets, formatRatchetReport, RATCHET_IDS, type RatchetConfig, type RatchetFinding, type RatchetId } from "./ratchets.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "..", "..");
const transform = loadWebCompiler(repoRoot);

const RENDER_REF_WRITE = [
  'import { useEffect, useRef, useState } from "react";',
  "export function useDirectoryLoader(read: (path: string) => Promise<void>) {",
  "  const [errors, setErrors] = useState(new Map<string, string>());",
  "  const readRef = useRef(read);",
  "  readRef.current = read;",
  "  const load = (path: string) => readRef.current(path).catch(() => setErrors(new Map(errors).set(path, 'failed')));",
  "  return { load, errors };",
  "}",
  "export function Panel({ path, read }: { path: string; read: (path: string) => Promise<void> }) {",
  "  const { load } = useDirectoryLoader(read);",
  "  useEffect(() => { void load(path); }, [load, path]);",
  "  return <div>{path}</div>;",
  "}",
].join("\n");

const COMMITTED_REF = RENDER_REF_WRITE.replace(
  'import { useEffect, useRef, useState } from "react";',
  'import { useEffect, useState } from "react";\nimport { useLatestRef } from "../../lib/useLatest.ts";',
).replace("  const readRef = useRef(read);\n  readRef.current = read;\n", "  const readRef = useLatestRef(read);\n");

const FILE = "apps/web/src/files/useDirectoryLoader.tsx";

test("a render-time ref.current write makes the compiler skip the hook, reported with its line", () => {
  const bailouts = analyzeReactCompilerBailouts(FILE, RENDER_REF_WRITE, transform);
  assert.equal(bailouts.length, 1);
  assert.equal(bailouts[0]!.fn, "useDirectoryLoader");
  assert.equal(bailouts[0]!.line, 5);
  assert.equal(bailouts[0]!.refDuringRender, true);
  assert.deepEqual(bailouts[0]!.reasons, ["Cannot access refs during render"]);
});

test("the same hook with useLatestRef compiles", () => {
  assert.deepEqual(analyzeReactCompilerBailouts(FILE, COMMITTED_REF, transform), []);
});

test("bailouts are named after the top-level component or hook, through memo and forwardRef", () => {
  const source = [
    'import { forwardRef, memo, useRef } from "react";',
    "export const Row = memo(function Row() { const r = useRef(0); r.current++; return <i />; });",
    "export const Field = forwardRef<HTMLInputElement>((_props, ref) => { const r = useRef(0); r.current = 1; return <input ref={ref} />; });",
    "export function Clean() { return <b />; }",
  ].join("\n");
  assert.deepEqual(analyzeReactCompilerBailouts("apps/web/src/x.tsx", source, transform).map((b) => b.fn), ["Row", "Field"]);
});

test("only production sources of the app are audited", () => {
  assert.equal(isCompiledReactSource("apps/web/src/a/B.tsx"), true);
  assert.equal(isCompiledReactSource("apps/web/src/a/B.test.tsx"), false);
  assert.equal(isCompiledReactSource("apps/web/src/a/B.browser.test.tsx"), false);
  assert.equal(isCompiledReactSource("apps/web/src/test/setup.ts"), false);
  assert.equal(isCompiledReactSource("apps/web/src/env.d.ts"), false);
  assert.equal(isCompiledReactSource("apps/mobile/src/a.tsx"), false);
  assert.equal(isCompiledReactSource("apps/mobile/src/a.tsx", "apps/mobile/src"), true);
});

function guard(source: string, allowlist: Record<string, string>) {
  const measured = measureReactCompilerRatchets(repoRoot, {
    files: [FILE],
    read: () => source,
    allowlist: { bailouts: allowlist },
    transform,
  });
  const byRatchet = Object.fromEntries(RATCHET_IDS.map((id) => [id, [] as RatchetFinding[]])) as Record<RatchetId, RatchetFinding[]>;
  byRatchet["react-compiler-bailouts"] = measured.bailouts;
  byRatchet["react-compiler-unlisted-bailouts"] = measured.unlisted;
  const config = {
    baselineCommit: "test",
    ratchets: Object.fromEntries(RATCHET_IDS.map((id) => [id, { max: 0, description: id }])),
  } as RatchetConfig;
  const evaluations = evaluateRatchets(byRatchet, config);
  return { evaluations, report: formatRatchetReport(evaluations, 1) };
}

test("check:ratchets fails on a new render-time ref write and prints file:line (function: reason)", () => {
  const { evaluations, report } = guard(RENDER_REF_WRITE, {});
  const status = (id: RatchetId) => evaluations.find((item) => item.id === id)!.status;
  assert.equal(status("react-compiler-bailouts"), "fail");
  assert.equal(status("react-compiler-unlisted-bailouts"), "fail");
  assert.match(report, /apps\/web\/src\/files\/useDirectoryLoader\.tsx:5 \(useDirectoryLoader: Cannot access refs during render; make it compile/u);
  assert.match(report, /apps\/web\/src\/files\/useDirectoryLoader\.tsx:5 \(NEW useDirectoryLoader: Cannot access refs during render\)/u);
});

test("check:ratchets passes once the hook compiles", () => {
  const { evaluations } = guard(COMMITTED_REF, {});
  assert.deepEqual(evaluations.filter((item) => item.status === "fail").map((item) => item.id), []);
});

test("an allowlisted bailout is counted but not new; an entry that compiles now is stale", () => {
  const listed = guard(RENDER_REF_WRITE, { [FILE + "#useDirectoryLoader"]: "P2 (ref read/write in render): test" }).evaluations;
  assert.equal(listed.find((item) => item.id === "react-compiler-unlisted-bailouts")!.current, 0);
  assert.equal(listed.find((item) => item.id === "react-compiler-bailouts")!.current, 1);
  const stale = guard(COMMITTED_REF, { [FILE + "#useDirectoryLoader"]: "test" });
  assert.match(stale.report, /"apps\/web\/src\/files\/useDirectoryLoader\.tsx#useDirectoryLoader" compiles now: remove it/u);
  assert.deepEqual(unlistedBailouts([], { bailouts: { "a#B": "x" } }).stale, ["a#B"]);
});

test("a function allowlisted for another reason fails when it starts writing a ref during render", () => {
  const { evaluations } = guard(RENDER_REF_WRITE, { [FILE + "#useDirectoryLoader"]: "P2 (try/finally): async save" });
  assert.equal(evaluations.find((item) => item.id === "react-compiler-unlisted-bailouts")!.status, "fail");
});

test("diagnostics after non-ASCII text land on the right function (Oxc reports byte offsets)", () => {
  const source = "// 한국어 주석 🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂\n" + RENDER_REF_WRITE;
  const bailouts = analyzeReactCompilerBailouts(FILE, source, transform);
  assert.deepEqual(bailouts.map((bailout) => [bailout.fn, bailout.line]), [["useDirectoryLoader", 6]]);
});
