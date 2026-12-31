// RED-first cases for scripts/check-surface-parity.ts: each gate fails on a synthetic drift and passes on clean input,
// the paired diff runs against a real throw-away git history, and the whole check passes on this repository's tree.
import "../packages/shared/src/testing/gitEnv.setup.ts";
import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
// The client pair cases run with this file, so CI needs no second command.
import "./check-client-parity-pairs.test.ts";
import { type ParityManifest, readDiff, runParity, waiverComments } from "./check-surface-parity.ts";
import { readFileSync } from "node:fs";
import {
  type CapabilityManifest,
  checkCapabilities,
  checkExhaustive,
  checkGolden,
  checkPairedDiff,
  checkSharedCore,
  codeOnly,
  findWaivers,
  type GoldenManifest,
  indexSharedReach,
  type PairedDomain,
  parseUnifiedDiff,
  reachedDeclarations,
  referencedNames,
  scopeRanges,
  type SharedCoreManifest,
  stringLiterals,
  topLevelUnionTags,
  unionMembers,
} from "./lib/surface-parity.ts";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");

// ---------- 1. shared core ----------

const core: SharedCoreManifest = {
  scanRoots: ["apps/"],
  entries: [
    { id: "backoff", owner: "packages/goat2-client/src/backoff.ts", symbols: ["RECONNECT_MAX_DELAY_MS", "backoffCeilingMs"] },
    { id: "paste", owner: null, pending: "web and phone keep their own threshold for now", symbols: ["PASTE_THRESHOLD"] },
  ],
  baseline: [{ entry: "paste", file: "apps/web/src/paste.ts", symbol: "PASTE_THRESHOLD" }],
};
const owner = { path: "packages/goat2-client/src/backoff.ts", text: "export const RECONNECT_MAX_DELAY_MS = 30_000;\nexport function backoffCeilingMs() {}\n" };

test("shared core: a forked constant in an app fails, with the owner to import from", () => {
  const { findings } = checkSharedCore(core, [owner], [
    { path: "apps/web/src/paste.ts", text: "export const PASTE_THRESHOLD = 1;" },
    { path: "apps/mobile/src/net.ts", text: "import x from 'y';\n\nconst RECONNECT_MAX_DELAY_MS = 20_000;\n" },
  ]);
  assert.equal(findings.length, 1);
  assert.equal(findings[0]?.where, "apps/mobile/src/net.ts:3");
  assert.match(findings[0]?.message ?? "", /Import it from @goat2\/client \(packages\/goat2-client\/src\/backoff\.ts\)/);
});

test("shared core: a new copy of a symbol without a home fails even beside a baseline copy", () => {
  const { findings } = checkSharedCore(core, [owner], [{ path: "apps/desktop/src/p.ts", text: "export const PASTE_THRESHOLD = 32 * 1024;" }]);
  assert.equal(findings.length, 1);
  assert.match(findings[0]?.message ?? "", /no shared home yet/);
});

test("shared core: delegating wrappers, tests, comments and the baseline pass; a gone baseline fork is a note", () => {
  const { findings, notes } = checkSharedCore(core, [owner], [
    { path: "apps/web/src/a.ts", text: 'import { backoffCeilingMs as shared } from "@goat2/client";\nexport function backoffCeilingMs() { return shared(); }' },
    { path: "apps/web/src/a.test.ts", text: "const RECONNECT_MAX_DELAY_MS = 1;" },
    { path: "apps/web/src/b.ts", text: " * const RECONNECT_MAX_DELAY_MS = 1 in a comment\nconst ok = backoffCeilingMs;" },
  ]);
  assert.deepEqual(findings, []);
  assert.equal(notes.length, 1);
  assert.match(notes[0] ?? "", /baseline fork PASTE_THRESHOLD in apps\/web\/src\/paste\.ts is gone/);
});

test("shared core: an owner that lost a symbol and a home-less entry without a reason fail", () => {
  const { findings } = checkSharedCore(
    { ...core, entries: [...core.entries, { id: "x", owner: null, symbols: ["X"] }] },
    [{ path: owner.path, text: "export function backoffCeilingMs() {}" }],
    [],
  );
  assert.deepEqual(findings.map((f) => f.message.split(";")[0]), [
    "backoff: the owner no longer declares RECONNECT_MAX_DELAY_MS",
    "x: an entry without an owner needs a pending reason",
  ]);
});

// ---------- 2. capabilities ----------

test("capabilities: top-level union tags skip nested type fields and apostrophes in comments", () => {
  const text = [
    "// This file was generated. Don't edit it.",
    "export type Frame = { \"type\": \"set_push\", target: { \"type\": \"object\" } }",
    "  /** The person's own frame; it's documented. */",
    "  | { \"type\": \"retry_thread\", mode: \"a\" | (string & {}) };",
    "export type Other = { \"type\": \"not_me\" };",
  ].join("\n");
  assert.deepEqual(topLevelUnionTags(text, "Frame"), ["set_push", "retry_thread"]);
  assert.deepEqual(topLevelUnionTags(text, "Missing"), []);
  assert.deepEqual(unionMembers(text + "\nexport type Loose = { type: \"unquoted\" } | { other: 1 };", "Loose"), { tags: ["unquoted"], untagged: 1 });
  assert.deepEqual(unionMembers('export type Named = { "type": "one" } | NewFrame;', "Named"), { tags: ["one"], untagged: 1 });
  assert.deepEqual([...stringLiterals("send({ type: 'set_push' }); x(\"retry_thread\"); y(`pin_thread`); z('Not An Op')")].sort(), ["pin_thread", "retry_thread", "set_push"]);
});

const caps: CapabilityManifest = {
  contracts: [],
  shared: ["packages/goat2-client/src/"],
  surfaces: { web: ["apps/web/src/"], mobile: ["apps/mobile/src/"] },
  exclude: [],
  trackedBaselineMax: 1,
  operations: { "client:old_gap": { mobile: "tracked:baseline" }, "client:desktop_only": { mobile: "na: only the desktop relay sends it" } },
};
const evidence = (web: string[], mobile: string[], shared: string[] = []) => ({
  shared: new Set(shared),
  sharedBySurface: { web: new Set(shared), mobile: new Set(shared) },
  bySurface: { web: new Set(web), mobile: new Set(mobile) },
});

test("capabilities: a new operation on one surface only fails until it is classified", () => {
  const ops = ["client:old_gap", "client:desktop_only", "client:new_op"];
  const red = checkCapabilities(caps, ops, evidence(["old_gap", "desktop_only", "new_op"], []));
  assert.equal(red.findings.length, 1);
  assert.match(red.findings[0]?.message ?? "", /client:new_op has no mobile implementation/);
  const shared = checkCapabilities(caps, ops, evidence(["old_gap", "desktop_only"], [], ["new_op"]));
  assert.deepEqual(shared.findings, []);
  const classified = checkCapabilities({ ...caps, operations: { ...caps.operations, "client:new_op": { mobile: "tracked:#5094" } } }, ops, evidence(["old_gap", "desktop_only", "new_op"], []));
  assert.deepEqual(classified.findings, []);
});

test("capabilities: comments and type declarations are not evidence; shared code counts only where a surface reaches it", () => {
  const code = codeOnly([
    "// sends 'set_push' later",
    "/* 'retry_thread' */",
    'export type Read = Exclude<Frame, { type: "read_page" | "pong" }>;',
    "interface X {",
    '  kind: "pin_thread";',
    "}",
    'const frame = { type: "stop_thread" };',
  ].join("\n"));
  assert.deepEqual([...stringLiterals(code)], ["stop_thread"]);
  const reach = indexSharedReach([
    {
      path: "packages/goat2-client/src/hostClient.ts",
      text: [
        "export class HostClient {",
        '  listBotNotes(botId: string) { return this.command({ type: "list_bot_notes", botId }); }',
        "  measureStorage() {",
        '    return this.command({ type: "measure_storage" });',
        "  }",
        "}",
        "export function pinThread(client: HostClient) {",
        "  return pinNow(client);",
        "}",
        "function pinNow(client: HostClient) {",
        '  return client.command({ type: "pin_thread" });',
        "}",
      ].join("\n"),
    },
  ]);
  const reached = (names: string[]) => {
    const set = reachedDeclarations(reach, new Set(names));
    return [...reach.owners].filter(([, owners]) => [...owners].some((o) => set.has(o))).map(([tag]) => tag).sort();
  };
  assert.deepEqual(reached(["HostClient", "listBotNotes"]), ["list_bot_notes"]);
  assert.deepEqual(reached(["pinThread"]), ["pin_thread"]);
  assert.deepEqual(reached(["measureStorage", "pinNow"]), ["measure_storage", "pin_thread"]);
  const local = referencedNames(codeOnly("function measureStorage() { return 1; }\nconst x = measureStorage();\nimport { pinThread } from '@goat2/client';\nclient.listBotNotes(id);"));
  assert.deepEqual(reached([...local]), ["list_bot_notes", "pin_thread"]);
});

test("capabilities: a function's local binding is never a surface's way in", () => {
  const reach = indexSharedReach([
    {
      path: "packages/goat2-client/src/forge.ts",
      text: [
        'const TARGETS = { watch: { type: "watch_thread_pull_request" } };',
        "export function createForge() {",
        "  const targets = TARGETS;",
        "  return targets;",
        "}",
        "export const api = {",
        '  pin() { return { type: "pin_thread" }; },',
        "};",
      ].join("\n"),
    },
  ]);
  const reached = (names: string[]) => {
    const set = reachedDeclarations(reach, new Set(names));
    return [...reach.owners].filter(([, owners]) => [...owners].some((o) => set.has(o))).map(([tag]) => tag).sort();
  };
  // A surface reading some.targets does not reach createForge's local; naming createForge does.
  assert.deepEqual(reached(["targets"]), []);
  assert.deepEqual(reached(["createForge"]), ["watch_thread_pull_request"]);
  // Object and class members stay reachable by the property a surface reads.
  assert.deepEqual(reached(["pin"]), ["pin_thread"]);
});

test("capabilities: the baseline only shrinks, claims need evidence, values are checked", () => {
  const ops = ["client:old_gap", "client:desktop_only", "client:other"];
  const grown = checkCapabilities({ ...caps, operations: { ...caps.operations, "client:other": { mobile: "tracked:baseline" } } }, ops, evidence(ops.map((o) => o.slice(7)), []));
  assert.match(grown.findings.map((f) => f.message).join("\n"), /2 tracked:baseline gaps exceed trackedBaselineMax 1/);
  const claims = checkCapabilities(
    { ...caps, operations: { ...caps.operations, "client:other": { web: "implemented", mobile: "shared", tv: "na: no such surface here" } } },
    ops,
    evidence(["old_gap", "desktop_only"], []),
  );
  assert.deepEqual(claims.findings.map((f) => f.message.split(" ").slice(0, 3).join(" ")), [
    "client:other: unknown surface",
    "client:other.web says implemented",
    "client:other.mobile says shared",
  ]);
  const bad = checkCapabilities({ ...caps, operations: { ...caps.operations, "client:other": { mobile: "na:" } } }, ops, evidence(["old_gap", "desktop_only", "other"], []));
  assert.match(bad.findings[0]?.message ?? "", /is not shared, implemented, na:<reason> or tracked/);
  const closed = checkCapabilities(caps, ops, evidence(["old_gap", "desktop_only", "other"], ["old_gap", "other"]));
  assert.deepEqual(closed.findings, []);
  assert.match(closed.notes.join("\n"), /client:old_gap\.mobile \(tracked:baseline\) now has an implementation/);
});

// ---------- 3. paired diff ----------

const pasteDomain: PairedDomain = {
  id: "large-paste-policy",
  description: "paste threshold",
  members: [
    { surface: "web", paths: ["apps/web/src/largePaste.ts"], focus: "THRESHOLD" },
    { surface: "mobile", paths: ["packages/runtime/src/"] },
    { surface: "shared", paths: ["packages/goat2-client/src/paste.ts"] },
  ],
  checklist: ["Change both."],
};
const wireDomain: PairedDomain = {
  id: "wire-frames",
  description: "wire",
  members: [
    { surface: "host", paths: ["packages/contracts-rs/src/generated/HostFrame.ts"] },
    { surface: "web", paths: ["apps/web/src/"], trigger: false },
  ],
  checklist: ["Read it."],
};

test("paired diff: parses -U0 diffs, renames and header-looking content", () => {
  const diff = [
    "diff --git a/a.ts b/a.ts",
    "index 1..2 100644",
    "--- a/a.ts",
    "+++ b/a.ts",
    "@@ -1 +1 @@",
    "--- removed line that looks like a header",
    "+++ added line that looks like a header",
    "diff --git a/old.ts b/new.ts",
    "similarity index 100%",
    "rename from old.ts",
    "rename to new.ts",
  ].join("\n");
  assert.deepEqual(parseUnifiedDiff(diff), [
    { path: "a.ts", lines: ["-- removed line that looks like a header", "++ added line that looks like a header"], positions: [1, 1], removed: [true, false] },
    { path: "new.ts", lines: [], positions: [], removed: [], basePath: "old.ts" },
  ]);
  assert.deepEqual(parseUnifiedDiff("diff --git a/b.rs b/b.rs\n+++ b/b.rs\n@@ -10,2 +9,0 @@\n-fn gone() {\n-}\n")[0]?.positions, [10, 11]);
});

test("paired diff: one side of a domain alone fails with the checklist and the waiver line", () => {
  const { findings } = checkPairedDiff([pasteDomain], [{ path: "apps/web/src/largePaste.ts", lines: ["export const LARGE_PASTE_THRESHOLD_BYTES = 16 * 1024;"] }], new Map());
  assert.equal(findings.length, 1);
  assert.match(findings[0]?.message ?? "", /only the web side changed.*mobile packages\/runtime\/src\/.*Change both\..*Parity-Waiver: large-paste-policy: <reason>/);
  const host = checkPairedDiff([wireDomain], [{ path: "packages/contracts-rs/src/generated/HostFrame.ts", lines: ['  | { "type": "new_frame" }'] }], new Map());
  assert.equal(host.findings.length, 1);
});

test("paired diff: counterparts, shared homes, comments, tests, focus and counterpart-only changes pass", () => {
  const ok = (changed: Array<{ path: string; lines: string[] }>, domains: PairedDomain[] = [pasteDomain, wireDomain]) =>
    assert.deepEqual(checkPairedDiff(domains, changed, new Map()).findings, [], JSON.stringify(changed));
  ok([{ path: "apps/web/src/largePaste.ts", lines: ["const THRESHOLD = 1;"] }, { path: "packages/runtime/src/textPaste.ts", lines: ["const T = 1;"] }]);
  ok([{ path: "apps/web/src/largePaste.ts", lines: ["const THRESHOLD = 1;"] }, { path: "packages/goat2-client/src/paste.ts", lines: ["export const T = 1;"] }]);
  ok([{ path: "apps/web/src/largePaste.ts", lines: ["// THRESHOLD explained better", "  ", " * THRESHOLD doc"] }]);
  ok([{ path: "apps/web/src/largePaste.ts", lines: ['return webT("composer.pastedTextOne");'] }]);
  ok([{ path: "apps/web/src/largePaste.test.ts", lines: ["const THRESHOLD = 2;"] }]);
  ok([{ path: "apps/web/src/anything.ts", lines: ["x();"] }]);
  ok([{ path: "packages/contracts-rs/src/generated/HostFrame.ts", lines: ["/** reworded doc */"] }]);
  ok([{ path: "packages/contracts-rs/src/generated/HostFrame.ts", lines: ['| { "type": "x" }'] }, { path: "apps/web/src/host/frames.ts", lines: ['case "x":'] }]);
});

const ruleDomain: PairedDomain = {
  id: "phone-wire-rules",
  description: "phone hello rules",
  members: [
    { surface: "host", paths: ["crates/c/src/machine.rs"], scopes: ["MeshHello", "clean_mesh_text"] },
    { surface: "shared", paths: ["packages/goat2-client/src/wire.ts"], scopes: ["decodePhoneHello"] },
    { surface: "golden", paths: ["packages/goat2-client/fixtures/golden/phone-hello.json"], trigger: false },
  ],
  checklist: ["Mirror it."],
};
const machineRs = [
  "pub struct Other { a: u32 }",
  "fn clean_mesh_text(value: &str) -> Option<&str> {",
  "    if value.chars().any(char::is_control) || value.contains(['\\u{2028}', '\\u{2029}']) {",
  "        None",
  "    } else {",
  "        clean(value)",
  "    }",
  "}",
  "impl<'de> Deserialize<'de> for MeshHello {",
  "    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {",
  "        let r = Raw::deserialize(d)?;",
  "        if r.protocol_version == 0 { return Err(bad()); }",
  "        Ok(r.into())",
  "    }",
  "}",
  "fn unrelated() { let x = '{'; }",
].join("\n");

test("paired diff: scopes catch edits inside a rule's body (Rust lifetimes and char literals included) and nothing outside", () => {
  assert.deepEqual(scopeRanges("x.rs", machineRs, ["clean_mesh_text", "MeshHello"]), [[2, 8], [9, 15]]);
  const read = (path: string) => (path === "crates/c/src/machine.rs" ? machineRs : undefined);
  const at = (line: number, text: string) => [{ path: "crates/c/src/machine.rs", lines: [text], positions: [line] }];
  assert.equal(checkPairedDiff([ruleDomain], at(4, "        Some(value)"), new Map(), read).findings.length, 1);
  assert.equal(checkPairedDiff([ruleDomain], at(12, "        if r.protocol_version < 2 { return Err(bad()); }"), new Map(), read).findings.length, 1);
  assert.deepEqual(checkPairedDiff([ruleDomain], at(1, "pub struct Other { a: u64 }"), new Map(), read).findings, []);
  assert.deepEqual(checkPairedDiff([ruleDomain], at(16, "fn unrelated() { let x = '}'; }"), new Map(), read).findings, []);
});

test("paired diff: deleting or renaming a scoped rule counts (measured on the base version)", () => {
  const after = machineRs.split("\n").filter((_, i) => i < 1 || i > 7).join("\n");
  const removed = machineRs.split("\n").slice(1, 8);
  const deletion = [{ path: "crates/c/src/machine.rs", lines: removed, positions: removed.map((_, i) => i + 2), removed: removed.map(() => true) }];
  const read = () => after;
  const readBase = () => machineRs;
  assert.equal(checkPairedDiff([ruleDomain], deletion, new Map(), read, readBase).findings.length, 1);
  const renamed = [...deletion, { path: "crates/c/src/machine.rs", lines: ["fn clean_text(value: &str) -> Option<&str> { clean(value) }"], positions: [2], removed: [false] }];
  assert.equal(checkPairedDiff([ruleDomain], renamed, new Map(), read, readBase).findings.length, 1);
  const unknownBase = [{ path: "crates/c/src/machine.rs", lines: ["    return 1;"], positions: [3], removed: [true] }];
  assert.equal(checkPairedDiff([ruleDomain], unknownBase, new Map(), read).findings.length, 1, "an unreadable base counts the line");
});

test("paired diff: a moved file's edit outside its scopes is measured on the base version at its old path", () => {
  const before = ['import { webT } from "../../../../i18n/index.ts";', "export const LARGE_PASTE_THRESHOLD_BYTES = 32 * 1024;"].join("\n");
  const after = ['import { webT } from "../i18n/index.ts";', "export const LARGE_PASTE_THRESHOLD_BYTES = 32 * 1024;"].join("\n");
  const diff = [
    "diff --git a/apps/web/src/old/composer/largePaste.ts b/apps/web/src/composer/largePaste.ts",
    "similarity index 99%",
    "rename from apps/web/src/old/composer/largePaste.ts",
    "rename to apps/web/src/composer/largePaste.ts",
    "--- a/apps/web/src/old/composer/largePaste.ts",
    "+++ b/apps/web/src/composer/largePaste.ts",
    "@@ -1 +1 @@",
    '-import { webT } from "../../../../i18n/index.ts";',
    '+import { webT } from "../i18n/index.ts";',
  ].join("\n");
  const domain: PairedDomain = { ...pasteDomain, members: pasteDomain.members.map((m) => (m.surface === "web" ? { ...m, paths: ["apps/web/src/composer/largePaste.ts"], scopes: ["LARGE_PASTE_THRESHOLD_BYTES"] } : m)) };
  const read = (path: string) => (path === "apps/web/src/composer/largePaste.ts" ? after : undefined);
  const readBase = (path: string) => (path === "apps/web/src/old/composer/largePaste.ts" ? before : undefined);
  assert.deepEqual(checkPairedDiff([domain], parseUnifiedDiff(diff), new Map(), read, readBase).findings, []);
  // The same edit to the scoped constant still counts.
  const edited = parseUnifiedDiff(diff.replace("+import { webT } from \"../i18n/index.ts\";", "+export const LARGE_PASTE_THRESHOLD_BYTES = 16 * 1024;"));
  assert.equal(checkPairedDiff([domain], edited, new Map(), () => "export const LARGE_PASTE_THRESHOLD_BYTES = 16 * 1024;", readBase).findings.length, 1);
});

test("paired diff: an object-literal return type is not the function body", () => {
  const ts = ["export function rule(x: string): { valid: boolean } {", "  const ok = x.length > 0;", "  return { valid: ok };", "}", "export const LIMIT: { max: number } = { max: 3 };"].join("\n");
  assert.deepEqual(scopeRanges("a.ts", ts, ["rule", "LIMIT"]), [[1, 4], [5, 5]]);
});

test("paired diff: a shared-core change alone starts its domain; a golden vector beside it satisfies it", () => {
  const wire = "export function decodePhoneHello(v: unknown) {\n  return v;\n}\n";
  const read = (path: string) => (path === "packages/goat2-client/src/wire.ts" ? wire : undefined);
  const shared = [{ path: "packages/goat2-client/src/wire.ts", lines: ["  return undefined;"], positions: [2] }];
  const red = checkPairedDiff([ruleDomain], shared, new Map(), read);
  assert.match(red.findings[0]?.message ?? "", /only the shared side changed/);
  const withVector = [...shared, { path: "packages/goat2-client/fixtures/golden/phone-hello.json", lines: ['{ "name": "new case" }'], positions: [9] }];
  assert.deepEqual(checkPairedDiff([ruleDomain], withVector, new Map(), read).findings, []);
  const outside = [{ path: "packages/goat2-client/src/wire.ts", lines: ["export const OTHER = 1;"], positions: [4] }];
  assert.deepEqual(checkPairedDiff([ruleDomain], outside, new Map(), read).findings, []);
  const vectorsOnly = [{ path: "packages/goat2-client/fixtures/golden/phone-hello.json", lines: ['{ "name": "regression", "accept": false }'], positions: [40] }];
  assert.deepEqual(checkPairedDiff([ruleDomain], vectorsOnly, new Map(), read).findings, [], "a new regression vector alone is a test-only change");
});

test("paired diff: waivers come from commit messages, the PR description and source comments, never tests or docs", () => {
  const diff = [
    "diff --git a/scripts/x.test.ts b/scripts/x.test.ts",
    "+++ b/scripts/x.test.ts",
    "@@ -0,0 +1 @@",
    '+  // Parity-Waiver: *: a fixture string inside a test file',
    "diff --git a/docs/a.md b/docs/a.md",
    "+++ b/docs/a.md",
    "@@ -0,0 +1 @@",
    "+Parity-Waiver: wire-frames: an example in the docs",
    "diff --git a/apps/web/src/a.ts b/apps/web/src/a.ts",
    "+++ b/apps/web/src/a.ts",
    "@@ -0,0 +2 @@",
    '+const s = "Parity-Waiver: media-path-rules: a string, not a comment";',
    "+// Parity-Waiver: large-paste-policy: the phone already attaches pastes this large",
  ].join("\n");
  assert.deepEqual([...findWaivers([waiverComments(diff)]).keys()], ["large-paste-policy"]);
});

test("paired diff: a reasoned waiver for the domain (or *) passes; a reasonless one does not count", () => {
  const changed = [{ path: "apps/web/src/largePaste.ts", lines: ["const THRESHOLD = 1;"] }];
  const waived = checkPairedDiff([pasteDomain], changed, findWaivers(["fix\n\nParity-Waiver: large-paste-policy: the phone already pastes as a file at this size\n"]));
  assert.deepEqual(waived.findings, []);
  assert.match(waived.notes[0] ?? "", /waived: the phone already pastes/);
  assert.deepEqual(checkPairedDiff([pasteDomain], changed, findWaivers(["Parity-Waiver: *: web-only experiment behind a flag"])).findings, []);
  assert.equal(checkPairedDiff([pasteDomain], changed, findWaivers(["Parity-Waiver: large-paste-policy: short"])).findings.length, 1);
  assert.equal(checkPairedDiff([pasteDomain], changed, findWaivers(["Parity-Waiver: wire-frames: the wrong domain entirely"])).findings.length, 1);
});

function gitRun(cwd: string, ...args: string[]): string {
  return execFileSync("git", ["-c", "user.name=parity", "-c", "user.email=parity@example.invalid", "-c", "commit.gpgsign=false", ...args], { cwd, encoding: "utf8" });
}

test("paired diff: a real git history goes red on a one-sided change and green with a commit-message waiver", () => {
  const dir = mkdtempSync(join(tmpdir(), "surface-parity-"));
  try {
    gitRun(dir, "init", "-q", "-b", "main");
    mkdirSync(join(dir, "apps/web/src"), { recursive: true });
    mkdirSync(join(dir, "packages/runtime/src"), { recursive: true });
    writeFileSync(join(dir, "apps/web/src/largePaste.ts"), "export const LARGE_PASTE_THRESHOLD_BYTES = 32 * 1024;\n");
    writeFileSync(join(dir, "packages/runtime/src/textPaste.ts"), "export const PASTED_TEXT_THRESHOLD = 32 * 1024;\n");
    gitRun(dir, "add", ".");
    gitRun(dir, "commit", "-q", "-m", "base");
    const base = gitRun(dir, "rev-parse", "HEAD").trim();
    writeFileSync(join(dir, "apps/web/src/largePaste.ts"), "// 16 KiB now\nexport const LARGE_PASTE_THRESHOLD_BYTES = 16 * 1024;\n");
    gitRun(dir, "commit", "-q", "-am", "web: smaller paste chips");
    const red = readDiff(dir, base, "HEAD", "");
    assert.equal(checkPairedDiff([pasteDomain], red.changed, findWaivers(red.waiverTexts)).findings.length, 1);
    const fromBody = readDiff(dir, base, "HEAD", "Parity-Waiver: large-paste-policy: the phone keeps 32 KiB until its editor can show chips");
    assert.deepEqual(checkPairedDiff([pasteDomain], fromBody.changed, findWaivers(fromBody.waiverTexts)).findings, []);
    gitRun(dir, "commit", "-q", "--allow-empty", "-m", "note\n\nParity-Waiver: large-paste-policy: the phone keeps 32 KiB until its editor can show chips");
    const green = readDiff(dir, base, "HEAD", "");
    assert.deepEqual(checkPairedDiff([pasteDomain], green.changed, findWaivers(green.waiverTexts)).findings, []);
    writeFileSync(join(dir, "packages/runtime/src/textPaste.ts"), "export const PASTED_TEXT_THRESHOLD = 16 * 1024;\n");
    const both = readDiff(dir, base, undefined, "");
    assert.deepEqual(checkPairedDiff([pasteDomain], both.changed, new Map()).findings, []);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// ---------- 4. golden fixtures ----------

const goldenText = (vectors: unknown[], domain = "node-id") => JSON.stringify({ schema: "goat2-golden/1", domain, vectors });
const goldenFiles = (overrides: Record<string, string | undefined> = {}) => {
  const files: Record<string, string | undefined> = {
    "fx/node-id.json": goldenText([{ name: "a" }, { name: "b" }]),
    "fx/raw.json": '{"x":1}',
    "copy/raw.json": '{"x":1}',
    "go/id_test.go": 'os.ReadFile("fx/node-id.json")',
    "ts/id.test.ts": 'import v from "../fx/node-id.json"',
    "ts/raw.test.ts": 'import v from "../copy/raw.json"',
    ...overrides,
  };
  return (path: string) => files[path];
};
const goldenManifest: GoldenManifest = {
  dirs: ["fx/"],
  sets: {
    "fx/node-id.json": { consumers: { go: ["go/id_test.go"], ts: ["ts/id.test.ts"] } },
    "fx/raw.json": { consumers: { ts: ["ts/raw.test.ts"] }, copies: { "copy/raw.json": "identical" } },
  },
};

test("golden: a clean registry passes", () => {
  assert.deepEqual(checkGolden(goldenManifest, ["fx/node-id.json", "fx/raw.json"], goldenFiles()), []);
});

test("golden: unregistered files, dropped consumers, one-runtime fixtures, bad vectors and drifted copies fail", () => {
  const messages = (manifest: GoldenManifest, present: string[], read: (p: string) => string | undefined) =>
    checkGolden(manifest, present, read).map((f) => f.where + " " + f.message);
  assert.match(messages(goldenManifest, ["fx/node-id.json", "fx/raw.json", "fx/new.json"], goldenFiles()).join("\n"), /fx\/new\.json unregistered vector file/);
  assert.match(messages(goldenManifest, ["fx/node-id.json", "fx/raw.json"], goldenFiles({ "go/id_test.go": "// reads nothing" })).join("\n"), /go\/id_test\.go no longer reads node-id\.json/);
  assert.match(messages(goldenManifest, ["fx/node-id.json", "fx/raw.json"], goldenFiles({ "ts/id.test.ts": undefined })).join("\n"), /ts consumer of fx\/node-id\.json is missing/);
  const oneRuntime: GoldenManifest = { ...goldenManifest, sets: { ...goldenManifest.sets, "fx/node-id.json": { consumers: { go: ["go/id_test.go"] } } } };
  assert.match(messages(oneRuntime, ["fx/node-id.json", "fx/raw.json"], goldenFiles()).join("\n"), /needs consumers in at least two runtimes/);
  assert.match(messages(goldenManifest, ["fx/node-id.json", "fx/raw.json"], goldenFiles({ "fx/node-id.json": goldenText([{ name: "a" }, { name: "a" }, {}]) })).join("\n"), /two vectors are named "a"[\s\S]*vector 2 has no name/);
  assert.match(messages(goldenManifest, ["fx/node-id.json", "fx/raw.json"], goldenFiles({ "fx/node-id.json": goldenText([{ name: "a" }], "other") })).join("\n"), /domain must equal the file name \(node-id\)/);
  assert.match(messages(goldenManifest, ["fx/node-id.json", "fx/raw.json"], goldenFiles({ "fx/node-id.json": goldenText([]) })).join("\n"), /has no vectors/);
  assert.match(messages(goldenManifest, ["fx/node-id.json", "fx/raw.json"], goldenFiles({ "copy/raw.json": '{"x":2}' })).join("\n"), /copy\/raw\.json differs from fx\/raw\.json/);
  const vague: GoldenManifest = { ...goldenManifest, sets: { ...goldenManifest.sets, "fx/raw.json": { consumers: { ts: ["ts/raw.test.ts"] }, copies: { "copy/raw.json": "variant:" } } } };
  assert.match(messages(vague, ["fx/node-id.json", "fx/raw.json"], goldenFiles()).join("\n"), /must be identical or variant: <reason>/);
});

// ---------- 5. exhaustive switches ----------

const exhaustiveFile = (body: string) => ({ path: "packages/goat2-client/src/x.ts", text: "function f(k: K) {\n  // parity:exhaustive K\n  switch (k.kind) {\n" + body + "\n  }\n}\n" });
const sites = { roots: [], sites: [{ file: "packages/goat2-client/src/x.ts", union: "K" }] };

test("exhaustive: a marked switch whose default swallows variants fails, the helper passes", () => {
  assert.match(checkExhaustive(sites, [exhaustiveFile('    case "a": return 1;\n    default: return 0;')])[0]?.message ?? "", /swallows new variants/);
  assert.match(checkExhaustive(sites, [exhaustiveFile('    case "a": return 1;')])[0]?.message ?? "", /add default: return assertNever/);
  assert.deepEqual(checkExhaustive(sites, [exhaustiveFile('    case "a": return 1;\n    default: return assertNever(k, "k");')]), []);
  assert.deepEqual(checkExhaustive(sites, [exhaustiveFile('    case "a": return 1;\n    default:\n      return exhaustiveDefault(k, 0);')]), []);
});

test("exhaustive: strings, comments, nested switches and object literals never read as clauses", () => {
  const body = [
    '    case "a": {',
    '      const s = "default: return 0; }";',
    "      // default: not this one either }",
    "      switch (k.inner) { case 1: break; default: break; }",
    '      return { default: 1, label: ' + "`case x default:`" + ' };',
    "    }",
    "    default: return exhaustiveDefault(k, null);",
  ].join("\n");
  assert.deepEqual(checkExhaustive(sites, [exhaustiveFile(body)]), []);
});

test("exhaustive: a listed site that lost its marker, or a marker away from a switch, fails; prose mentions do not count", () => {
  const lost = checkExhaustive(sites, [{ path: "packages/goat2-client/src/x.ts", text: "// see parity:exhaustive K in the docs\nswitch (k) { default: return 0; }" }]);
  assert.match(lost.map((f) => f.message).join("\n"), /lost its '\/\/ parity:exhaustive K' switch/);
  const astray = checkExhaustive({ roots: [], sites: [] }, [{ path: "apps/web/src/y.ts", text: "// parity:exhaustive K\nconst x = 1;\nswitch (k) { default: return assertNever(k); }" }]);
  assert.match(astray[0]?.message ?? "", /must sit on the line above a switch/);
  assert.deepEqual(checkExhaustive({ roots: [], sites: [] }, [{ path: "apps/web/src/y.test.ts", text: "// parity:exhaustive K\nconst x = 1;" }]), []);
});

// ---------- the repository ----------

test("the repository's tree passes every static gate", () => {
  const manifest = JSON.parse(readFileSync(join(repoRoot, "scripts/surface-parity.json"), "utf8")) as ParityManifest;
  const report = runParity(repoRoot, manifest, null);
  assert.deepEqual(report.findings, []);
  assert.ok(manifest.capabilities.contracts.length === 2 && report.summary.some((s) => /^capabilities: \d{3,} operations/.test(s)), report.summary.join("\n"));
});
