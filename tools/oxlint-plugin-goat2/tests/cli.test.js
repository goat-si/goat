// @ts-check
// The real oxlint CLI with this plugin: .oxlintrc.json loads it through jsPlugins, every rule reports on its fixture,
// clean and test files stay clean, errors fail the run, and an overrides entry (the legacy baseline the repository
// config uses) turns one file's findings into warnings. The fixtures are written to a temporary folder, so the run
// sees real platform paths (backslashes on Windows).

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const OXLINT = join(dirname(require.resolve("oxlint/package.json")), "bin", "oxlint");
const PLUGIN = fileURLToPath(new URL("../src/index.js", import.meta.url));
const RULES = [
  "store-selector-hygiene",
  "ime-enter-guard",
  "no-quadratic-buffer-concat",
  "no-inline-schema-compile",
  "no-raw-host-wire-bypass",
  "no-unregistered-mcp-tool",
  "no-hermes-unsupported-apis",
  "no-ambiguous-react-keys",
];

/** Repository-relative fixture files and their sources. */
const FIXTURES = {
  "apps/web/src/threads/ThreadRow.tsx": [
    "export function ThreadRow({ q }) {",
    "  const all = useThreadStore();",
    "  const pattern = new RegExp(q, \"i\");",
    "  return <input onKeyDown={(e) => { if (e.key === \"Enter\") submit(pattern, all); }} />;",
    "}",
  ],
  "apps/desktop/src/streams/collect.ts": [
    "export async function collect(stream) {",
    "  let acc = Buffer.alloc(0);",
    "  for await (const chunk of stream) acc = Buffer.concat([acc, chunk]);",
    "  return acc;",
    "}",
  ],
  "apps/web/src/features/live/liveSocket.ts": ["export const open = (url) => new WebSocket(url);"],
  "packages/goat2-client/src/copy.ts": ["export const copy = (value) => structuredClone(value);"],
  "crates/goat2-engine-sdk/src/pi/extraTools.ts": [
    "export function register(pi) {",
    "  pi.registerTool({ name: \"goat_custom\", parameters: {}, async execute() { return {}; } });",
    "}",
  ],
  "apps/web/src/threads/Banners.tsx": ["export const Banners = ({ id }) => <><Goal key={id} /><Queue key={id} /></>;"],
  "apps/web/src/features/live/clean.ts": ["export const sum = (a, b) => a + b;"],
  "apps/web/src/features/live/liveSocket.test.ts": ["export const socket = new WebSocket(\"ws://127.0.0.1\");"],
  "apps/web/src/threads/ThreadSearch.tsx": [
    "export function ThreadSearch() {",
    "  return <Input onKeyDown={(e) => { if (e.key === \"Enter\") search(); }} />;",
    "}",
  ],
};

/** The rule each fixture must trip: "<file> <rule>" pairs. */
const EXPECTED = [
  "apps/web/src/threads/ThreadRow.tsx store-selector-hygiene",
  "apps/web/src/threads/ThreadRow.tsx no-inline-schema-compile",
  "apps/web/src/threads/ThreadRow.tsx ime-enter-guard",
  "apps/web/src/threads/Banners.tsx no-ambiguous-react-keys",
  "apps/desktop/src/streams/collect.ts no-quadratic-buffer-concat",
  "apps/web/src/features/live/liveSocket.ts no-raw-host-wire-bypass",
  "packages/goat2-client/src/copy.ts no-hermes-unsupported-apis",
  "crates/goat2-engine-sdk/src/pi/extraTools.ts no-unregistered-mcp-tool",
].sort();

/** The variables Node needs to start; no host identity or credential from a GOAT session reaches the child. */
const PASSED_ENV = new Set(["PATH", "PATHEXT", "SYSTEMROOT", "WINDIR", "TEMP", "TMP", "TMPDIR", "HOME", "USERPROFILE", "LANG"]);

function childEnv() {
  return Object.fromEntries(Object.entries(process.env).filter(([key]) => PASSED_ENV.has(key.toUpperCase())));
}

/** @param {string} dir @param {object} config */
function lint(dir, config) {
  writeFileSync(join(dir, ".oxlintrc.json"), JSON.stringify(config, null, 2));
  const run = spawnSync(process.execPath, [OXLINT, "--format", "json"], { cwd: dir, encoding: "utf8", env: childEnv() });
  assert.equal(run.error, undefined);
  /** @type {{ diagnostics: Array<{ code: string, filename: string, severity: string }> }} */
  const report = JSON.parse(run.stdout);
  const findings = report.diagnostics.map((item) => ({
    file: item.filename.replace(/\\/g, "/"),
    rule: item.code.replace(/^goat2\((.*)\)$/, "$1"),
    severity: item.severity,
  }));
  return { status: run.status, stderr: run.stderr, findings };
}

/** @param {"error" | "warn"} severity */
function configWith(severity) {
  return {
    plugins: [],
    categories: { correctness: "off" },
    jsPlugins: [PLUGIN],
    rules: Object.fromEntries(RULES.map((rule) => ["goat2/" + rule, severity])),
  };
}

describe("oxlint CLI with @goat2/oxlint-plugin", () => {
  /** @type {string} */
  let dir = "";

  before(() => {
    dir = mkdtempSync(join(tmpdir(), "goat2-oxlint-plugin-"));
    for (const [file, lines] of Object.entries(FIXTURES)) {
      mkdirSync(dirname(join(dir, file)), { recursive: true });
      writeFileSync(join(dir, file), lines.join("\n") + "\n");
    }
  });

  after(() => {
    if (dir !== "") rmSync(dir, { recursive: true, force: true });
  });

  it("loads the plugin, reports each rule on its fixture and fails on errors", () => {
    const { status, stderr, findings } = lint(dir, configWith("error"));
    assert.equal(stderr.trim(), "");
    assert.deepEqual(findings.map((item) => item.file + " " + item.rule).sort(), EXPECTED);
    assert.ok(findings.every((item) => item.severity === "error"));
    assert.equal(status, 1);
  });

  it("lets an overrides entry turn one file's findings into warnings", () => {
    const config = {
      ...configWith("error"),
      overrides: [{ files: ["apps/desktop/src/streams/collect.ts"], rules: { "goat2/no-quadratic-buffer-concat": "warn" } }],
    };
    const { findings } = lint(dir, config);
    const collect = findings.filter((item) => item.file === "apps/desktop/src/streams/collect.ts");
    assert.deepEqual(collect.map((item) => item.severity), ["warning"]);
    assert.ok(findings.filter((item) => item !== collect[0]).every((item) => item.severity === "error"));
  });

  it("keeps a rule's options in an overrides entry that repeats them", () => {
    const options = { components: ["Input"] };
    const config = {
      ...configWith("error"),
      rules: { ...configWith("error").rules, "goat2/ime-enter-guard": ["error", options] },
      overrides: [{ files: ["apps/web/src/threads/ThreadSearch.tsx"], rules: { "goat2/ime-enter-guard": ["warn", options] } }],
    };
    const { findings } = lint(dir, config);
    const search = findings.filter((item) => item.file === "apps/web/src/threads/ThreadSearch.tsx");
    assert.deepEqual(search.map((item) => item.rule + " " + item.severity), ["ime-enter-guard warning"]);
  });

  it("exits 0 when every finding is a warning", () => {
    const { status, findings } = lint(dir, configWith("warn"));
    assert.equal(findings.length, EXPECTED.length);
    assert.equal(status, 0);
  });
});
