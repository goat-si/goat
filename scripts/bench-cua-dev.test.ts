// Tests for scripts/bench-cua-dev.ts: report math and formatting, the capability manifest, argument parsing, the
// refusals that keep the benchmark on the signed Dev helper, and a full service + MCP run against a fake helper app
// (a node script laid out as a .app), so it runs on any OS without macOS grants.
//   node --test scripts/bench-cua-dev.test.ts
import assert from "node:assert/strict";
import * as cp from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import {
  type BenchDeps,
  type BenchReport,
  DEV_HELPER_BUNDLE_ID,
  REPORT_SCHEMA,
  capabilityManifest,
  checkHelperApp,
  formatCompare,
  formatTable,
  parseArgs,
  plan,
  plistString,
  runBenchmark,
  summarize,
  toolFailure,
} from "./bench-cua-dev.ts";

const FAKE_HELPER = [
  "#!/usr/bin/env node",
  "// Fake GOAT 2 Computer Use (Dev): service mode greets on stdout, MCP mode greets on stderr.",
  'const readline = require("node:readline");',
  'const mcp = process.argv.includes("--mcp");',
  'const hello = JSON.stringify({ type: "hello", protocol: 1, pid: process.pid, bundleId: "x", features: [] });',
  '(mcp ? process.stderr : process.stdout).write(hello + "\\n");',
  "const reply = (message) => process.stdout.write(JSON.stringify(message) + \"\\n\");",
  'readline.createInterface({ input: process.stdin }).on("line", (line) => {',
  "  const request = JSON.parse(line);",
  "  if (request.id === undefined) return;",
  "  if (!mcp) {",
  "    const grants = { accessibility: true, screenRecording: false };",
  '    if (request.method === "permissions") reply({ id: request.id, result: grants });',
  '    else if (request.method === "listApps") reply({ id: request.id, result: { apps: [] } });',
  '    else reply({ id: request.id, error: { code: "unknown_method", message: "Unknown" } });',
  "    return;",
  "  }",
  "  const name = request.params && request.params.name;",
  "  let result = { content: [] };",
  '  if (request.method === "initialize") result = { protocolVersion: request.params.protocolVersion };',
  '  if (name === "list_apps") result = { structuredContent: { apps: [{ bundle_id: "com.apple.finder", pid: 7 }] } };',
  '  if (name === "list_windows") result = { structuredContent: { windows: [{ pid: 7, window_id: 42 }] } };',
  '  if (name === "get_window_state") {',
  '    result = { isError: true, content: [{ type: "text", text: "Accessibility is not granted" }] };',
  "  }",
  '  reply({ jsonrpc: "2.0", id: request.id, result });',
  "});",
  "",
].join("\n");

function plist(entries: Record<string, string>): string {
  const body = Object.entries(entries).map(([k, v]) => "<key>" + k + "</key><string>" + v + "</string>");
  return '<?xml version="1.0"?><plist version="1.0"><dict>' + body.join("") + "</dict></plist>";
}

function fakeApp(bundleId = DEV_HELPER_BUNDLE_ID): { dir: string; app: string } {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "cua-bench-test-"));
  const app = path.join(dir, "GOAT 2 Computer Use (Dev).app");
  fs.mkdirSync(path.join(app, "Contents", "MacOS"), { recursive: true });
  const info = { CFBundleIdentifier: bundleId, CFBundleExecutable: "fake", CFBundleShortVersionString: "9.9" };
  fs.writeFileSync(path.join(app, "Contents", "Info.plist"), plist(info));
  fs.writeFileSync(path.join(app, "Contents", "MacOS", "fake"), FAKE_HELPER, { mode: 0o755 });
  return { dir, app };
}

function readField(app: string, key: string): string | null {
  return plistString(fs.readFileSync(path.join(app, "Contents", "Info.plist"), "utf8"), key);
}

function fakeDeps(warnings: string[], signingMode: "team" | "ad-hoc" = "team"): BenchDeps {
  return {
    now: () => performance.now(),
    spawn: (executable, args) => cp.spawn(executable, args, { stdio: ["pipe", "pipe", "pipe"] }),
    bundleField: readField,
    signature: () => ({
      cdhash: "abc123",
      signing: {
        mode: signingMode,
        team: signingMode === "team" ? "TEAMID0001" : null,
        designatedRequirement: signingMode === "team" ? "identifier x" : null,
      },
    }),
    driverVersion: () => "0.0.0-test",
    sampleRss: () => ({ totalKb: 1000, driverKb: 400 }),
    warn: (line) => warnings.push(line),
  };
}

test("summaries use nearest-rank percentiles", () => {
  const s = summarize([5, 1, 4, 2, 3], "ms");
  assert.deepEqual([s.n, s.min, s.p50, s.p95, s.max, s.mean], [5, 1, 3, 5, 5, 3]);
  const twenty = summarize(Array.from({ length: 20 }, (_, i) => i + 1), "ms");
  assert.equal(twenty.p50, 10);
  assert.equal(twenty.p95, 19);
  const empty = summarize([], "kB", 1, "no window");
  assert.deepEqual([empty.n, empty.p50, empty.skipped, empty.errors], [0, null, "no window", 1]);
});

test("table and before/after comparison", () => {
  const report = (p50: number): BenchReport => ({
    schema: REPORT_SCHEMA,
    startedAt: "",
    host: { platform: "", release: "", arch: "", cpuModel: "" },
    helper: {
      path: "",
      bundleId: "",
      version: null,
      cdhash: null,
      signing: { mode: "team", team: null, designatedRequirement: null },
    },
    driver: { version: null },
    config: { iterations: 1, warmup: 0, targetBundleId: "" },
    grants: { accessibility: null, screenRecording: null },
    metrics: {
      "mcp.window_state_ms": summarize([p50], "ms"),
      "mcp.list_windows_ms": summarize([], "ms", 1, "denied"),
    },
  });
  assert.match(formatTable(report(10)), /\| mcp\.window_state_ms \| 1 \| 10 \| 10 \| 10 \| 10 \|  \|/);
  assert.match(formatTable(report(10)), /\| mcp\.list_windows_ms \| 0 \| - \| - \| - \| - \| denied \|/);
  const compared = formatCompare(report(10), report(8));
  assert.match(compared, /\| mcp\.window_state_ms \| 10 \| 8 \| -20\.0% \| 10 \| 8 \| -20\.0% \|/);
  const foreign = { ...report(10), schema: "other/1" } as unknown as BenchReport;
  assert.throws(() => formatCompare(foreign, report(8)), /schema mismatch/);
});

test("the capability manifest is byte-exact", () => {
  assert.equal(
    capabilityManifest(["com.apple.finder"]),
    "# Written by GOAT at each driver start. See ADR-0022.\nversion: 3\nresources:\n  desktop:\n    display: true\n" +
      '  apps:\n    - bundle_id: "com.apple.finder"\nallow:\n  tools:\n    - "check_permissions"\n    - "list_apps"\n' +
      '    - "list_windows"\n    - "get_window_state"\n',
  );
  assert.match(capabilityManifest([], ["list_apps"]), /\n {2}apps: \[\]\nallow:\n {2}tools:\n {4}- "list_apps"\n$/);
});

test("arguments and the dry-run plan", () => {
  const options = parseArgs(["--cua-driver", "/tmp/driver", "--sign-identity", "ABC", "--arch", "arm64", "--dry-run"]);
  const built = plan(options);
  assert.equal(built.helper, null);
  assert.deepEqual(built.build?.slice(1), [
    "--channel",
    "dev",
    "--arch",
    "arm64",
    "--cua-driver",
    "/tmp/driver",
    "--sign-identity",
    "ABC",
  ]);
  assert.ok(built.build?.[0]?.endsWith(path.join("scripts", "build-computer-use-helper.sh")));
  assert.deepEqual(plan(parseArgs(["--ad-hoc"])).build?.slice(-1), ["--ad-hoc"]);
  assert.ok(plan(parseArgs(["--skip-mcp"])).metrics.every((m) => !m.startsWith("mcp.")));
  assert.throws(() => parseArgs(["--ad-hoc", "--sign-identity", "x"]), /cannot be combined/);
  assert.throws(() => parseArgs(["--helper", "/x.app", "--cua-driver", "/d"]), /build options/);
  assert.throws(() => parseArgs(["--iterations", "0"]), /whole number/);
  assert.throws(() => parseArgs(["--arch", "ppc"]), /--arch/);
  assert.throws(() => parseArgs(["--bogus"]), /unknown argument/);
});

test("only a Dev helper app is accepted, before anything runs", () => {
  const dev = fakeApp();
  const release = fakeApp("si.goat.goat2.computer-use");
  try {
    assert.equal(checkHelperApp(dev.app, readField), dev.app);
    assert.throws(() => checkHelperApp(release.app, readField), /only the Dev helper/);
    assert.throws(() => checkHelperApp(path.join(dev.dir, "cua-driver"), readField), /never a raw cua-driver/);
    assert.throws(() => checkHelperApp(path.join(dev.dir, "missing.app"), readField), /existing \.app/);
    assert.throws(() => checkHelperApp(dev.dir, readField), /existing \.app/);
    assert.equal(plistString(plist({ K: "a&amp;b" }), "K"), "a&b");
  } finally {
    fs.rmSync(dev.dir, { recursive: true, force: true });
    fs.rmSync(release.dir, { recursive: true, force: true });
  }
});

test("MCP failures are read from JSON-RPC errors and isError results", () => {
  assert.equal(toolFailure({ result: { content: [] } }), null);
  assert.equal(toolFailure({ error: { message: "denied" } }), "denied");
  assert.equal(toolFailure({ result: { isError: true, content: [{ text: "no grant" }] } }), "no grant");
});

const POSIX_ONLY = { skip: process.platform === "win32" };

test("a helper that cannot start fails the run cleanly", POSIX_ONLY, async () => {
  const { dir, app } = fakeApp();
  try {
    fs.rmSync(path.join(app, "Contents", "MacOS", "fake"));
    const options = parseArgs(["--helper", app, "--iterations", "1", "--timeout-ms", "2000"]);
    await assert.rejects(runBenchmark(app, options, fakeDeps([])), /could not run the helper: .*ENOENT/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("a full run through a fake helper: service and MCP metrics, one skipped", POSIX_ONLY, async () => {
  const { dir, app } = fakeApp();
  const warnings: string[] = [];
  try {
    const options = parseArgs(["--helper", app, "--iterations", "3", "--warmup", "1", "--timeout-ms", "10000"]);
    const report = await runBenchmark(checkHelperApp(app, readField), options, fakeDeps(warnings));
    assert.equal(report.schema, REPORT_SCHEMA);
    assert.deepEqual(report.grants, { accessibility: true, screenRecording: false });
    assert.equal(report.helper.version, "9.9");
    assert.equal(report.driver.version, "0.0.0-test");
    const measured = ["service.permissions_rtt_ms", "service.list_apps_ms", "mcp.check_permissions_ms"];
    for (const metric of [...measured, "mcp.list_windows_ms"]) {
      assert.equal(report.metrics[metric]?.n, 3, metric);
      assert.equal(report.metrics[metric]?.skipped, undefined, metric);
    }
    assert.equal(report.metrics["service.cold_start_ms"]?.n, 1);
    assert.equal(report.metrics["mcp.cold_start_ms"]?.n, 1);
    assert.equal(report.metrics["mcp.window_state_ms"]?.n, 0);
    assert.equal(report.metrics["mcp.window_state_ms"]?.skipped, "Accessibility is not granted");
    assert.equal(report.metrics["rss.driver_kb"]?.p50, 400);
    assert.deepEqual(warnings, []);
    const serviceOnly = parseArgs(["--helper", app, "--iterations", "1", "--skip-mcp"]);
    const adHoc = await runBenchmark(app, serviceOnly, fakeDeps(warnings, "ad-hoc"));
    assert.equal(adHoc.metrics["mcp.cold_start_ms"], undefined);
    assert.equal(warnings.length, 1);
    assert.match(warnings[0] ?? "", /ad-hoc/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
