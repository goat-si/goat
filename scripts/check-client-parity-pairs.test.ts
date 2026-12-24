// Cases for scripts/check-client-parity-pairs.ts: a clean synthetic checkout passes, and each kind of drift is one finding.
// CI runs them through scripts/check-surface-parity.test.ts, which imports this file.
import assert from "node:assert/strict";
import { resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  checkClientParityPairs,
  headerMarkers,
  readsFixture,
  runClientParityPairs,
  type ClientParityManifest,
  type ClientParityPair,
} from "./check-client-parity-pairs.ts";

const TS = "packages/goat2-client/src/a.ts";
const RUST = "crates/goat2-client-core/src/a.rs";
const FIXTURE = "crates/goat2-client-core/tests/fixtures/a.json";
const TS_TEST = "packages/goat2-client/src/aGolden.test.ts";
const RUST_TEST = "crates/goat2-client-core/tests/a_golden.rs";
const PAIR: ClientParityPair = { tsPath: TS, rustPath: RUST, goldenFixture: FIXTURE, goldenSections: ["one"] };

const CLEAN: Readonly<Record<string, string>> = {
  [TS]: "// Parity-Pair: " + RUST + "\nexport const a = 1;\n",
  [RUST]: "// Parity-Pair: " + TS + "\n//! Docs.\npub const A: u8 = 1;\n",
  [FIXTURE]: '{"sections":{"one":[{"name":"x"}]}}',
  [TS_TEST]: 'const golden = await replay("tests/fixtures/a.json", { one: rule });\nit("replays", () => {});\n',
  [RUST_TEST]: 'const GOLDEN: &str = include_str!("fixtures/a.json");\nconst RULES: &str = "one";\n#[test]\nfn replays() {}\n',
};

function findings(changes: Readonly<Record<string, string | undefined>> = {}, pairs: readonly ClientParityPair[] = [PAIR], elsewhere: ClientParityManifest["counterpartElsewhere"] = []): string[] {
  const files: Record<string, string | undefined> = { ...CLEAN, ...changes };
  const present = Object.keys(files).filter((file) => files[file] !== undefined);
  return checkClientParityPairs({ description: "", pairs, counterpartElsewhere: elsewhere }, { files: present, read: (path) => files[path] }).map((f) => f.where + ": " + f.message);
}

function one(actual: readonly string[], pattern: RegExp): void {
  assert.equal(actual.length, 1, actual.join("\n"));
  assert.match(actual[0] ?? "", pattern);
}

test("client pairs: a marked pair with a fixture both sides read passes", () => {
  assert.deepEqual(findings(), []);
});

test("client pairs: a missing file is found", () => {
  one(findings({ [RUST]: undefined }), /a\.rs does not exist/);
  one(findings({ [TS]: undefined }), /a\.ts does not exist/);
});

test("client pairs: both files need the marker, at the top", () => {
  one(findings({ [TS]: "export const a = 1;\n" }), /a\.ts: must start with "\/\/ Parity-Pair: crates/);
  one(findings({ [RUST]: "//! Docs.\n" }), /a\.rs: must start with "\/\/ Parity-Pair: packages/);
  const low = findings({ [TS]: "export const a = 1;\n// Parity-Pair: " + RUST + "\n" });
  assert.equal(low.length, 2, low.join("\n"));
  assert.match(low[1] ?? "", /below the top/);
});

test("client pairs: a marker for another file, or in a file without a pair, is found", () => {
  const wrong = findings({ [TS]: "// Parity-Pair: crates/goat2-client-core/src/b.rs\n" });
  assert.equal(wrong.length, 2, wrong.join("\n"));
  one(findings({ "packages/goat2-client/src/b.ts": "// Parity-Pair: " + RUST + "\n" }), /b\.ts: marks .*a\.rs, but .* does not list/);
});

test("client pairs: the fixture must exist and be read by a test on each side", () => {
  one(findings({ [FIXTURE]: undefined }), /goldenFixture .*a\.json does not exist/);
  one(findings({ [RUST_TEST]: "fn main() {}\n" }), /read by no Rust test/);
  one(findings({ [TS_TEST]: undefined }), /read by no TypeScript test/);
  one(findings({ [RUST_TEST]: '// replays "fixtures/a.json"\n' }), /read by no Rust test/);
  one(findings({ [TS_TEST]: undefined, [TS]: CLEAN[TS] + 'const golden = "tests/fixtures/a.json";\n' }), /read by no TypeScript test/);
  one(findings({ [FIXTURE]: "{" }), /is not JSON/);
});

test("client pairs: a skipped, ignored or missing test does not count as a replay", () => {
  // Built from parts: these are sources the guard must refuse, no test here is skipped.
  const skipped = "." + "skip";
  one(findings({ [TS_TEST]: (CLEAN[TS_TEST] ?? "").replace("it(", "it" + skipped + "(") }), /aGolden\.test\.ts: reads .* skipped or focused/);
  one(findings({ [TS_TEST]: (CLEAN[TS_TEST] ?? "").replace("it(", "describe" + skipped + ".each(") }), /skipped or focused/);
  one(findings({ [TS_TEST]: 'const unused = ["tests/fixtures/a.json", "one"];\n' }), /has no test/);
  one(findings({ [RUST_TEST]: (CLEAN[RUST_TEST] ?? "").replace("#[test]", "#[test]\n#[" + "ignore]") }), /ignored test/);
  one(findings({ [RUST_TEST]: (CLEAN[RUST_TEST] ?? "").replace("#[test]\n", "") }), /has no #\[test\]/);
  one(findings({ [RUST_TEST]: (CLEAN[RUST_TEST] ?? "").replace('"one"', '"two"') }), /does not name section one/);
});

test("client pairs: sections are present, filled and claimed", () => {
  const unknown = findings({}, [{ ...PAIR, goldenSections: ["one", "two"] }]);
  assert.match(unknown[0] ?? "", /no cases for section two/);
  assert.equal(unknown.length, 3, unknown.join("\n"));
  one(findings({ [FIXTURE]: '{"sections":{"one":[]}}' }), /no cases for section one/);
  one(findings({ [FIXTURE]: '{"sections":{"one":[1],"extra":[1]}}' }), /section extra belongs to no pair/);
  const { goldenSections: _, ...unnamed } = PAIR;
  const missing = findings({ [FIXTURE]: '{"sections":{}}' }, [unnamed]);
  assert.match(missing.join("\n"), /has no sections/);
  assert.match(missing.join("\n"), /must name its goldenSections/);
});

test("client pairs: no fixture needs a reason, and a pair is listed once inside the client packages", () => {
  const { goldenSections: _, ...bare } = PAIR;
  one(findings({}, [{ ...bare, goldenFixture: null }]), /no goldenFixture and no reason/);
  one(findings({}, [{ ...bare, goldenFixture: null, intentionalDiffs: ["a"] }]), /no reason/);
  assert.deepEqual(findings({}, [{ ...bare, goldenFixture: null, reason: "Other shapes." }]), []);
  one(findings({}, [PAIR, PAIR]), /listed twice/);
  one(findings({}, []).filter((f) => f.includes("lists no pairs")), /lists no pairs/);
  const outside = { ...PAIR, tsPath: "apps/web/src/a.ts" };
  assert.ok(findings({ "apps/web/src/a.ts": CLEAN[TS] }, [outside]).some((f) => /not a source file of packages\/goat2-client/.test(f)));
});

test("client pairs: the bot face engines pair, under the same rules", () => {
  const ts = "packages/bot-face/src/engine/a.ts";
  const rust = "crates/goat2-bot-face/src/a.rs";
  const golden = "packages/bot-face/fixtures/face.json";
  const rustTest = "crates/goat2-bot-face/src/golden_tests.rs";
  const pairs = [PAIR, { tsPath: ts, rustPath: rust, goldenFixture: golden }];
  const files = {
    [ts]: "// Parity-Pair: " + rust + "\nexport const a = 1;\n",
    [rust]: "// Parity-Pair: " + ts + "\npub const A: u8 = 1;\n",
    [golden]: '{"cases":[1]}',
    "packages/bot-face/test/fixtures.test.ts": 'it.each(["face.json"])("replays %s", () => {});\n',
    [rustTest]: 'const GOLDEN: &str = include_str!("../../../packages/bot-face/fixtures/face.json");\n#[test]\nfn replays() {}\n',
  };
  assert.deepEqual(findings(files, pairs), []);
  one(findings({ ...files, [ts]: "export const a = 1;\n" }, pairs), /bot-face\/src\/engine\/a\.ts: must start with/);
  one(findings({ ...files, [rust]: "pub const A: u8 = 1;\n" }, pairs), /goat2-bot-face\/src\/a\.rs: must start with/);
  one(findings({ ...files, [rustTest]: undefined }, pairs), /face\.json: is read by no Rust test/);
  // Only the engine folder counts, not the rest of the package.
  const gallery = "packages/bot-face/src/a.ts";
  const outside = { ...files, [ts]: undefined, [gallery]: files[ts], [rust]: "// Parity-Pair: " + gallery + "\n" };
  one(findings(outside, [PAIR, { tsPath: gallery, rustPath: rust, goldenFixture: golden }]), /src\/a\.ts is not a source file/);
});

test("client pairs: a counterpart elsewhere still names a real Rust file and a reason", () => {
  one(findings({}, [PAIR], [{ rustPath: "crates/goat2-client-core/src/gone.rs", counterpart: "x.ts", reason: "r" }]), /gone\.rs does not exist/);
  one(findings({}, [PAIR], [{ rustPath: RUST, counterpart: "x.ts", reason: " " }]), /needs a counterpart and a reason/);
});

test("client pairs: fixture paths match by whole path parts", () => {
  assert.equal(readsFixture('include_str!("../../../../packages/goat2-client/src/b.parity.json")', "packages/goat2-client/src/b.parity.json"), true);
  assert.equal(readsFixture('join("tests/fixtures/a.json")', FIXTURE), true);
  assert.equal(readsFixture('join("other/a.json")', FIXTURE), false);
  assert.equal(readsFixture('join("tests/fixtures/ba.json")', FIXTURE), false);
  assert.deepEqual(headerMarkers("// Parity-Pair: x\n// Parity-Pair: y\ncode\n// Parity-Pair: z"), ["x", "y"]);
});

test("client pairs: this checkout has no finding", () => {
  const root = resolve(fileURLToPath(new URL(".", import.meta.url)), "..");
  assert.deepEqual(runClientParityPairs(root).findings, []);
});
