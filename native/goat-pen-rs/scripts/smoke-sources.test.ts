import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, it } from "node:test";

// Two scripts compile the same Swift 6 smoke test (ios/tests/SmokeMain.swift): generate-bindings.sh --check and
// build-goat-pen-rs.sh check-host. Only macOS runs them, so this keeps their source lists the same everywhere.
const MODULE_DIR = NodePath.resolve(import.meta.dirname, "..");
const KIT = NodePath.resolve(MODULE_DIR, "../ios/Packages/GoatMobileKit/Sources");
const SOURCE = /"\$(module_dir|kit)\/([^"]+\.swift)"/g;

function sourcesBetween(script: string, start: string, end: string): Array<string> {
  const text = NodeFS.readFileSync(NodePath.join(MODULE_DIR, "scripts", script), "utf8");
  const from = text.indexOf(start);
  const to = text.indexOf(end, from);
  if (from === -1 || to === -1) throw new Error(script + ": the Swift smoke source list was not found");
  return [...text.slice(from, to).matchAll(SOURCE)].map((match) => NodePath.join(match[1] === "kit" ? KIT : MODULE_DIR, match[2] ?? ""));
}

const checkHost = sourcesBetween("build-goat-pen-rs.sh", "local sources=(", "\n  )");
const checkBindings = sourcesBetween("generate-bindings.sh", "swiftc -swift-version 6", '-o "$scratch/smoke"');

describe("Swift smoke test sources", () => {
  it("check-host compiles what generate-bindings.sh --check compiles", () => {
    assert.deepEqual(checkHost.toSorted(), checkBindings.toSorted());
  });

  it("lists every smoke file once, and only files that exist", () => {
    const smokes = NodeFS.readdirSync(NodePath.join(MODULE_DIR, "ios/tests")).filter((name) => name.endsWith(".swift"));
    assert.ok(smokes.length > 0);
    for (const name of smokes) assert.ok(checkHost.includes(NodePath.join(MODULE_DIR, "ios/tests", name)), name);
    assert.equal(new Set(checkHost).size, checkHost.length);
    assert.deepEqual(checkHost.filter((path) => !NodeFS.existsSync(path)), []);
  });
});
