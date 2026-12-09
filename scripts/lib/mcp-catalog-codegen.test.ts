import test from "node:test";
import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  CATALOG_DIR,
  CATALOG_RS,
  GENERATED_TARGETS,
  HOST_ARGUMENTS,
  INSTRUCTIONS_RS,
  REGISTRY_JSON,
  V1_LEGACY_SPELLINGS,
  inputPaths,
  runCodegen,
} from "./mcp-catalog-codegen.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");
const [antigravity, claude, pi] = GENERATED_TARGETS.map((t) => t.file) as [string, string, string];

type E = { path: string; name: string; effect: string; aliases?: unknown };
const registry: E[] = [
  { path: "surface.call", name: "goat_call", effect: "destructive" },
  { path: "thread.read", name: "goat_thread_read", effect: "read", aliases: ["read_thread"] },
  { path: "thread.send", name: "goat_thread_send", effect: "write", aliases: ["thread.post"] },
];
const extra: E[] = [{ path: "box.list", name: "goat_box_list", effect: "read" }];

const sources = (files: string[]): string =>
  "pub const SOURCES: &[Source] = &[\n" + files.map((f) => '    Source {\n        name: "' + f + '",\n        json: include_str!("' + f + '"),\n    },\n').join("") + "];\n";
const groups = (paths: string[]): string =>
  'const MCP_CATALOG_GROUPS: &[CatalogGroup] = &[\n    CatalogGroup {\n        label: "All",\n        paths: &[' + paths.map((p) => '"' + p + '"').join(", ") + "],\n    },\n];\n";
const rustTarget = (id: string, name: string): string =>
  "pub const " + name + ": &[&str] = &[\n    // @generated begin " + id + ": generated\n    // @generated end " + id + "\n];\n";

function fixture(): Map<string, string> {
  return new Map([
    [REGISTRY_JSON, JSON.stringify(registry)],
    [CATALOG_DIR + "/box.json", JSON.stringify(extra)],
    [CATALOG_RS, sources(["registry.json", "catalog/box.json"])],
    [INSTRUCTIONS_RS, groups(["surface.call", "thread.read", "thread.send", "box.list"])],
    [V1_LEGACY_SPELLINGS, JSON.stringify({ toolNames: ["old_tool"], readTargets: ["old.read"] })],
    [HOST_ARGUMENTS, "{}"],
    [antigravity, rustTarget("antigravity-tool-names", "GOAT_MCP_TOOL_NAMES")],
    [claude, rustTarget("claude-read-targets", "GOAT_READ_ONLY_TARGETS")],
    [pi, "const A = 1;\n// @generated begin pi-read-targets\n// @generated end pi-read-targets\nconst B = 2;\n"],
  ]);
}

/** A fixture whose generated regions are filled. */
function synced(tree = fixture()): Map<string, string> {
  const result = runCodegen(tree, "write");
  assert.deepEqual(result.problems, []);
  for (const [file, text] of result.writes) tree.set(file, text);
  return tree;
}

const problems = (tree: Map<string, string>): readonly string[] => runCodegen(tree, "check").problems;

test("write fills every region with catalog spellings plus frozen v1 names, and is then idempotent", () => {
  const tree = synced();
  assert.equal(
    tree.get(antigravity),
    "pub const GOAT_MCP_TOOL_NAMES: &[&str] = &[\n    // @generated begin antigravity-tool-names: generated\n" +
      ["goat_box_list", "goat_call", "goat_surface_call", "goat_thread_post", "goat_thread_read", "goat_thread_send", "old_tool", "read_thread"].map((n) => '    "' + n + '",\n').join("") +
      "    // @generated end antigravity-tool-names\n];\n",
  );
  const reads = ["box.list", "goat_box_list", "goat_thread_read", "old.read", "read_thread", "thread.read"];
  assert.ok(tree.get(claude)?.includes(reads.map((n) => '    "' + n + '",\n').join("")));
  assert.equal(
    tree.get(pi),
    "const A = 1;\n// @generated begin pi-read-targets\nconst GOAT_CALL_READ_TARGETS = new Set(" + JSON.stringify(reads) + ");\n// @generated end pi-read-targets\nconst B = 2;\n",
  );
  assert.deepEqual(problems(tree), []);
  assert.equal(runCodegen(tree, "write").writes.size, 0);
});

test("a hand-deleted or hand-added allowlist name fails the check and write repairs it", () => {
  const tree = synced();
  const good = tree.get(claude) ?? "";
  tree.set(claude, good.replace('    "box.list",\n', "").replace('    "thread.read",\n', '    "thread.read",\n    "thread.send",\n'));
  assert.deepEqual(problems(tree), [
    claude + ": generated region claude-read-targets is out of date (1 missing: box.list; 1 stale: thread.send); run node scripts/mcp-catalog-codegen.ts --write",
  ]);
  const repaired = runCodegen(tree, "write");
  assert.equal(repaired.writes.get(claude), good);
});

test("a new catalog tool without regeneration or a prompt group fails, and write refuses until the group is added", () => {
  const tree = synced();
  tree.set(CATALOG_DIR + "/box.json", JSON.stringify([...extra, { path: "box.open", name: "goat_box_open", effect: "write" }]));
  const found = problems(tree);
  assert.ok(found.includes(INSTRUCTIONS_RS + ": MCP_CATALOG_GROUPS is missing catalog path box.open (add it to a group)"));
  assert.ok(found.some((p) => p.startsWith(antigravity + ": generated region antigravity-tool-names is out of date (1 missing: goat_box_open)")));
  const refused = runCodegen(tree, "write");
  assert.equal(refused.writes.size, 0);
  assert.match(refused.problems.at(-1) ?? "", /--write refused/);
  tree.set(INSTRUCTIONS_RS, groups(["surface.call", "thread.read", "thread.send", "box.list", "box.open"]));
  synced(tree);
  assert.deepEqual(problems(tree), []);
});

test("a removed catalog tool leaves stale names, which regeneration drops without freezing them", () => {
  const tree = synced();
  tree.set(CATALOG_DIR + "/box.json", "[]");
  tree.set(INSTRUCTIONS_RS, groups(["surface.call", "thread.read", "thread.send"]));
  assert.ok(problems(tree).some((p) => p.includes("antigravity-tool-names is out of date (1 stale: goat_box_list)")));
  synced(tree);
  assert.ok(!tree.get(pi)?.includes("box.list"));
  assert.equal(tree.get(V1_LEGACY_SPELLINGS), JSON.stringify({ toolNames: ["old_tool"], readTargets: ["old.read"] }));
});

test("a read tool turned into a write leaves every read allowlist", () => {
  const tree = synced();
  tree.set(CATALOG_DIR + "/box.json", JSON.stringify([{ ...extra[0], effect: "write" }]));
  assert.ok(problems(tree).some((p) => p.includes("claude-read-targets is out of date (2 stale: box.list, goat_box_list)")));
  synced(tree);
  assert.ok(!tree.get(claude)?.includes('"box.list"') && !tree.get(pi)?.includes('"box.list"'));
});

test("catalog.rs SOURCES drift is reported and blocks write", () => {
  const tree = synced();
  tree.set(CATALOG_RS, sources(["registry.json"]));
  assert.deepEqual(problems(tree), [CATALOG_RS + ": SOURCES is missing catalog/box.json (add a Source for it; its tools are not loaded)"]);
  assert.equal(runCodegen(tree, "write").writes.size, 0);
  tree.set(CATALOG_RS, sources(["catalog/box.json", "registry.json", "catalog/gone.json"]).replace('name: "catalog/box.json"', 'name: "box.json"'));
  assert.deepEqual(problems(tree), [
    CATALOG_RS + ': SOURCES name box.json does not match include_str!("catalog/box.json")',
    CATALOG_RS + ": SOURCES must start with registry.json",
    CATALOG_RS + ": SOURCES lists catalog/gone.json, which is not a catalog file",
  ]);
});

test("frozen v1 names that collide with the catalog are refused, a read colliding with a write above all", () => {
  const tree = synced();
  tree.set(V1_LEGACY_SPELLINGS, JSON.stringify({ toolNames: ["goat_box_list", "old_tool"], readTargets: ["box.list", "old.read", "thread.post"] }));
  assert.deepEqual(problems(tree), [
    V1_LEGACY_SPELLINGS + ": toolNames goat_box_list is now defined by the catalog; remove it from the frozen list",
    V1_LEGACY_SPELLINGS + ": readTargets box.list is now defined by the catalog; remove it from the frozen list",
    V1_LEGACY_SPELLINGS + ": readTargets thread.post is a write or destructive catalog tool and must never be auto-approved as a read",
  ]);
  tree.set(V1_LEGACY_SPELLINGS, JSON.stringify({ toolNames: ["b", "a"], readTargets: ["goat_call"] }));
  const found = problems(tree);
  assert.ok(found.includes(V1_LEGACY_SPELLINGS + ": toolNames must be sorted without duplicates (b, a)"));
  assert.ok(found.includes(V1_LEGACY_SPELLINGS + ": readTargets goat_call is a write or destructive catalog tool and must never be auto-approved as a read"));
});

test("a catalog that marks goat_call's entry as a read is refused by the hard deny list", () => {
  const tree = synced();
  tree.set(REGISTRY_JSON, JSON.stringify([{ ...registry[0], effect: "read" }, ...registry.slice(1)]));
  const found = problems(tree);
  assert.ok(found.includes("read targets would include goat_call, which must never be auto-approved as a read"));
  assert.ok(found.includes("read targets would include surface.call, which must never be auto-approved as a read"));
  assert.equal(runCodegen(tree, "write").writes.size, 0);
});

test("invalid entries and spellings shared by two entries are reported", () => {
  const tree = synced();
  tree.set(
    CATALOG_DIR + "/box.json",
    JSON.stringify([
      { path: "box.list", name: "goat_box_list", effect: "peek", aliases: [7] },
      { path: "box.read", name: "goat_thread_read", effect: "read" },
      { path: "box.view", name: "goat_box_view", effect: "read", aliases: ["thread.send"] },
      { path: "box.x", name: "Bad Name", effect: "read" },
    ]),
  );
  const found = problems(tree);
  for (const expected of [
    'box.list: effect must be read, write or destructive, got "peek"',
    "box.list: alias 7 must be a nonempty string",
    "spelling goat_thread_read belongs to both thread.read (" + REGISTRY_JSON + ") and box.read (" + CATALOG_DIR + "/box.json)",
    "spelling thread.send belongs to both thread.send (" + REGISTRY_JSON + ") and box.view (" + CATALOG_DIR + "/box.json)",
    'box.x: spelling "Bad Name" must match ^[a-z0-9][a-z0-9_.]*$',
  ]) {
    assert.ok(found.includes(expected), expected + "\n in: " + found.join("\n"));
  }
});

test("a dotted alias's Antigravity spelling may not collide with another entry", () => {
  const tree = synced();
  tree.set(CATALOG_DIR + "/box.json", JSON.stringify([{ ...extra[0], aliases: ["thread.read"] }]));
  assert.ok(problems(tree).some((p) => p.startsWith("spelling thread.read belongs to both thread.read")));
  tree.set(CATALOG_DIR + "/box.json", JSON.stringify([{ ...extra[0], aliases: ["thread.send.x"] }, { path: "z.y", name: "goat_thread_send_x", effect: "read" }]));
  tree.set(INSTRUCTIONS_RS, groups(["surface.call", "thread.read", "thread.send", "box.list", "z.y"]));
  assert.ok(problems(tree).some((p) => p.startsWith("spelling goat_thread_send_x belongs to both box.list")));
});

test("missing or doubled markers are reported and block write", () => {
  const tree = synced();
  const text = tree.get(pi) ?? "";
  tree.set(pi, text.replace("// @generated end pi-read-targets\n", ""));
  assert.deepEqual(problems(tree), [
    pi + ': needs exactly one "// @generated begin pi-read-targets" and one "// @generated end pi-read-targets" line (found 1 and 0)',
  ]);
  assert.equal(runCodegen(tree, "write").writes.size, 0);
  tree.set(pi, text + text);
  assert.match(problems(tree)[0] ?? "", /found 2 and 2/);
});

test("names outside the markers but inside the array, or a second Pi declaration, are refused", () => {
  const tree = synced();
  const good = tree.get(claude) ?? "";
  tree.set(claude, good.replace("    // @generated end claude-read-targets\n", '    // @generated end claude-read-targets\n    "thread.send",\n'));
  assert.deepEqual(problems(tree), [claude + ': the claude-read-targets markers must enclose the whole array (begin right after "= &[", end right before "];")']);
  tree.set(claude, good.replace("&[\n    // @generated begin", '&[\n    "thread.send",\n    // @generated begin'));
  assert.match(problems(tree)[0] ?? "", /must enclose the whole array/);
  assert.equal(runCodegen(tree, "write").writes.size, 0);
  tree.set(claude, good);
  tree.set(pi, (tree.get(pi) ?? "") + 'const GOAT_CALL_READ_TARGETS = new Set(["thread.send"]);\n');
  assert.deepEqual(problems(tree), [pi + ": GOAT_CALL_READ_TARGETS is declared outside its pi-read-targets markers"]);
});

test("CRLF files are refused instead of rewritten", () => {
  const tree = synced();
  tree.set(claude, (tree.get(claude) ?? "").replaceAll("\n", "\r\n"));
  assert.deepEqual(problems(tree), [claude + ": has CR line endings; the generator reads and writes LF only"]);
  assert.equal(runCodegen(tree, "write").writes.size, 0);
});

test("a commented-out Source or prompt-group path does not count as listed", () => {
  const tree = synced();
  tree.set(CATALOG_RS, sources(["registry.json", "catalog/box.json"]).replace("    Source {\n        name: \"catalog/box.json\"", "    /* Source {\n        name: \"catalog/box.json\"").replace("    },\n];", "    }, */\n];"));
  assert.deepEqual(problems(tree), [CATALOG_RS + ": SOURCES is missing catalog/box.json (add a Source for it; its tools are not loaded)"]);
  tree.set(CATALOG_RS, sources(["registry.json", "catalog/box.json"]));
  tree.set(INSTRUCTIONS_RS, groups(["surface.call", "thread.read", "thread.send"]).replace('"thread.send"', '"thread.send",\n            // "box.list",\n'));
  assert.deepEqual(problems(tree), [INSTRUCTIONS_RS + ": MCP_CATALOG_GROUPS is missing catalog path box.list (add it to a group)"]);
});

const withHost = (extra: Record<string, unknown>): Record<string, unknown> => ({
  path: "box.ship",
  name: "goat_box_ship",
  effect: "write",
  inputSchema: { type: "object", properties: { host: { type: "string" } } },
  ...extra,
});
const shipTree = (entry: Record<string, unknown>, hostArguments: Record<string, unknown> = {}): Map<string, string> => {
  const tree = synced();
  tree.set(CATALOG_DIR + "/box.json", JSON.stringify([...extra, entry]));
  tree.set(INSTRUCTIONS_RS, groups(["surface.call", "thread.read", "thread.send", "box.list", "box.ship"]));
  tree.set(HOST_ARGUMENTS, JSON.stringify(hostArguments));
  for (const [file, text] of runCodegen(tree, "write").writes) tree.set(file, text);
  return tree;
};
const hostProblems = (tree: Map<string, string>): string[] => problems(tree).filter((p) => p.includes("host") || p.includes(HOST_ARGUMENTS));

test("MCP-D21: host in the input schema without hostRoutable or a listed meaning fails", () => {
  const tree = synced();
  tree.set(CATALOG_DIR + "/box.json", JSON.stringify([...extra, withHost({})]));
  tree.set(INSTRUCTIONS_RS, groups(["surface.call", "thread.read", "thread.send", "box.list", "box.ship"]));
  assert.ok(problems(tree).some((p) => p.startsWith("box.ship (" + CATALOG_DIR + "/box.json): takes host but is not hostRoutable")));
  assert.equal(runCodegen(tree, "write").writes.size, 0);
  assert.deepEqual(hostProblems(shipTree(withHost({ hostRoutable: true }))), []);
  assert.deepEqual(hostProblems(shipTree(withHost({}), { "box.ship": "the SSH alias to prepare" })), []);
});

test("MCP-D21: hostRoutable without host, a listed routable path, stale or empty list entries, and a local reconcile fail", () => {
  const tree = synced();
  tree.set(CATALOG_DIR + "/box.json", JSON.stringify([{ ...extra[0], hostRoutable: true }]));
  assert.ok(problems(tree).includes("box.list (" + CATALOG_DIR + "/box.json): hostRoutable but its inputSchema has no host property; add host or set hostRoutable false"));
  tree.set(CATALOG_DIR + "/box.json", JSON.stringify([{ ...extra[0], hostRoutable: "yes" }]));
  assert.ok(problems(tree).includes("box.list: hostRoutable must be true or false"));
  tree.set(CATALOG_DIR + "/box.json", JSON.stringify([...extra, withHost({ hostRoutable: true })]));
  tree.set(INSTRUCTIONS_RS, groups(["surface.call", "thread.read", "thread.send", "box.list", "box.ship"]));
  tree.set(HOST_ARGUMENTS, JSON.stringify({ "box.ship": "a forge", "box.gone": "x", "box.list": "y", "thread.read": "" }));
  const found = problems(tree);
  for (const expected of [
    HOST_ARGUMENTS + ": box.ship is hostRoutable, so its host routes the call; remove it from the list or set hostRoutable false",
    HOST_ARGUMENTS + ": box.gone is not a catalog path; remove it",
    HOST_ARGUMENTS + ": box.list has no host in its inputSchema; remove it",
    HOST_ARGUMENTS + ": thread.read must say what its host names (a nonempty string)",
  ]) {
    assert.ok(found.includes(expected), expected + " in " + JSON.stringify(found));
  }
  const local = shipTree(withHost({ hostRoutable: true, reconcile: "box.list" }));
  assert.deepEqual(hostProblems(local), ["box.ship (" + CATALOG_DIR + "/box.json): hostRoutable, but its reconcile box.list is not"]);
  const missing = shipTree(withHost({ hostRoutable: true, reconcile: "box.gone" }));
  assert.ok(problems(missing).includes("box.ship (" + CATALOG_DIR + "/box.json): reconcile box.gone is not a catalog path"));
  tree.delete(HOST_ARGUMENTS);
  assert.ok(problems(tree).includes(HOST_ARGUMENTS + ": missing"));
});

test("the repository's catalog, generated allowlists, SOURCES and prompt groups are in sync", () => {
  const tree = new Map<string, string>();
  for (const rel of inputPaths(NodeFS.readdirSync(NodePath.join(repoRoot, CATALOG_DIR)).sort())) {
    tree.set(rel, NodeFS.readFileSync(NodePath.join(repoRoot, rel), "utf8"));
  }
  assert.deepEqual(runCodegen(tree, "check").problems, []);
});
