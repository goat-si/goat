import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

// Two scripts compile the same Swift 6 smoke test (ios/tests/SmokeMain.swift): generate-bindings.sh --check and
// build-goat-pen-rs.sh check-host. Only macOS runs them, so this keeps their source lists the same everywhere.
const MODULE_DIR = import.meta.dirname;
const SOURCE = /"\$module_dir\/([^"]+\.swift)"/g;

function sourcesBetween(script: string, start: string, end: string): Array<string> {
  const text = NodeFS.readFileSync(NodePath.join(MODULE_DIR, "scripts", script), "utf8");
  const from = text.indexOf(start);
  const to = text.indexOf(end, from);
  if (from === -1 || to === -1) throw new Error(script + ": the Swift smoke source list was not found");
  return [...text.slice(from, to).matchAll(SOURCE)].map((match) => match[1] ?? "");
}

const checkHost = sourcesBetween("build-goat-pen-rs.sh", "local sources=(", "\n  )");
const checkBindings = sourcesBetween("generate-bindings.sh", "swiftc -swift-version 6", '-o "$scratch/smoke"');

describe("Swift smoke test sources", () => {
  it("check-host compiles what generate-bindings.sh --check compiles", () => {
    expect(checkHost.toSorted()).toEqual(checkBindings.toSorted());
  });

  it("lists every smoke file once, and only files that exist", () => {
    const smokes = NodeFS.readdirSync(NodePath.join(MODULE_DIR, "ios/tests")).filter((name) => name.endsWith(".swift"));
    expect(checkHost).toEqual(expect.arrayContaining(smokes.map((name) => "ios/tests/" + name)));
    expect(new Set(checkHost).size).toBe(checkHost.length);
    expect(checkHost.filter((path) => !NodeFS.existsSync(NodePath.join(MODULE_DIR, path)))).toEqual([]);
  });
});
