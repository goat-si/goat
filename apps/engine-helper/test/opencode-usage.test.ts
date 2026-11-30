import assert from "node:assert/strict";
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import type { ProbeParams } from "../src/protocol.ts";
import { readOpenCodeGoUsageLimits } from "../src/engines/opencode/usageLimits.ts";
import { readOpenCode2ServerUsageLimits } from "../src/engines/opencode2/usageLimits.ts";
import { probeOpenCode2, type OpenCode2ProbeDependencies } from "../src/engines/opencode2/probe.ts";

const CHECKED_AT = "2026-11-30T12:00:00.000Z";
const RESET_SESSION = "2026-11-30T17:00:00.000Z";
const RESET_WEEKLY = "2026-12-07T00:00:00.000Z";
const RESET_MONTHLY = "2026-12-31T00:00:00.000Z";

function makeProbeDeps(fetchServer?: (pathAndQuery: string, options?: { signal?: AbortSignal }) => Promise<Response>) {
  let clock = 0;
  const model = {
    id: "m1",
    providerID: "opencode",
    name: "Model 1",
    variants: [{ id: "high" }],
    time: { released: 1 },
    cost: [{ input: 1, output: 2 }],
    status: "active",
  };
  const client = {
    model: { list: async () => ({ data: [model] }) },
    provider: { list: async () => ({ data: [{ id: "opencode", name: "OpenCode" }] }) },
  };
  const runtime = {
    client,
    version: "2.2.5",
    ...(fetchServer ? { fetchServer } : {}),
    close: async () => {},
  };
  const deps: OpenCode2ProbeDependencies = {
    select: async () => ({ generation: "v2", version: "2.2.5" }),
    startRuntime: async () => runtime as unknown as Awaited<ReturnType<NonNullable<OpenCode2ProbeDependencies["startRuntime"]>>>,
    now: () => clock,
    sleep: async (ms) => {
      clock += ms;
    },
  };
  return deps;
}

test("OpenCode v2 /api/experimental/usage/limits maps Go windows and per-model/aggregate Console budgets", async () => {
  const seenPaths: string[] = [];
  const resetsMs = Date.parse(RESET_MONTHLY);
  const outcome = await readOpenCode2ServerUsageLimits({
    directory: "/workspace/app",
    providerInstanceId: "opencode",
    checkedAt: CHECKED_AT,
    fetchServer: async (pathAndQuery) => {
      seenPaths.push(pathAndQuery);
      return new Response(
        JSON.stringify({
          location: { directory: "/workspace/app" },
          data: {
            workspace: { id: "ws-1", name: "Team", usageURL: "https://opencode.ai/workspace/ws-1" },
            go: {
              rolling: { percent: 33.5, limited: false, resetsAt: Date.parse(RESET_SESSION) },
              weekly: { percent: 40, limited: true, resetsAt: Date.parse(RESET_WEEKLY) },
              monthly: { percent: 15, limited: false, resetsAt: resetsMs },
            },
            budgets: [
              {
                id: "b-models",
                limit: 100,
                spent: 50,
                scope: "combined",
                per: "model",
                coverage: "models",
                shared: true,
                resetsAt: resetsMs,
                models: [
                  { providerID: "anthropic", modelID: "claude-sonnet", name: "Claude Sonnet", spent: 75 },
                  { providerID: "openai", modelID: "gpt-5", name: "GPT-5", spent: 25 },
                ],
              },
              {
                id: "b-all",
                limit: 200,
                spent: 50,
                scope: "each",
                per: "set",
                coverage: "all",
                shared: false,
                resetsAt: resetsMs,
                models: [],
              },
            ],
          },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    },
  });

  assert.equal(seenPaths[0], "/api/experimental/usage/limits?location%5Bdirectory%5D=%2Fworkspace%2Fapp");
  assert.deepEqual(outcome, {
    kind: "snapshot",
    usage: {
      providerInstanceId: "opencode",
      checkedAt: CHECKED_AT,
      windows: [
        {
          id: "go_rolling",
          kind: "session",
          label: "Go · Session",
          usedPercent: 33.5,
          resetsAt: RESET_SESSION,
          windowDurationMins: 300,
        },
        {
          id: "go_weekly",
          kind: "weekly",
          label: "Go · Weekly",
          usedPercent: 100,
          resetsAt: RESET_WEEKLY,
          windowDurationMins: 10_080,
        },
        {
          id: "go_monthly",
          kind: "monthly",
          label: "Go · Monthly",
          usedPercent: 15,
          resetsAt: RESET_MONTHLY,
        },
        {
          id: "budget_b-all",
          kind: "other",
          label: "Console · Individual · All spend",
          usedPercent: 25,
          resetsAt: RESET_MONTHLY,
        },
        {
          id: "budget_b-models_anthropic_claude-sonnet",
          kind: "other",
          label: "Console · Shared · Claude Sonnet",
          modelIds: ["anthropic/claude-sonnet"],
          usedPercent: 75,
          resetsAt: RESET_MONTHLY,
        },
        {
          id: "budget_b-models_openai_gpt-5",
          kind: "other",
          label: "Console · Shared · GPT-5",
          modelIds: ["openai/gpt-5"],
          usedPercent: 25,
          resetsAt: RESET_MONTHLY,
        },
      ],
    },
  });
});

test("OpenCode v2 data === null is authoritative usageClear and never falls back to legacy Go creds", async () => {
  let legacyCalled = false;
  const deps = makeProbeDeps(async () =>
    new Response(
      JSON.stringify({ location: { directory: "/workspace" }, data: null }),
      { status: 200, headers: { "content-type": "application/json" } },
    ),
  );
  deps.readGoUsage = async () => {
    legacyCalled = true;
    return { kind: "clear" };
  };
  const params: ProbeParams = { protocol: 1, engine: "opencode", cwd: "/workspace", launch: null };
  const result = await probeOpenCode2(params, { now: () => CHECKED_AT }, deps);
  assert.equal(result.status, "ready");
  assert.equal(result.usageClear, true);
  assert.equal(result.usage, undefined);
  assert.equal(legacyCalled, false);
});

test("OpenCode v2 falls back to legacy Go reader ONLY on 404, 405, or 200 text/html", async () => {
  const params: ProbeParams = { protocol: 1, engine: "opencode", cwd: "/workspace", launch: null };

  for (const response of [
    () => new Response("not found", { status: 404 }),
    () => new Response("method not allowed", { status: 405 }),
    () => new Response("<html>spa</html>", { status: 200, headers: { "content-type": "text/html; charset=utf-8" } }),
  ]) {
    let legacyCalls = 0;
    const deps = makeProbeDeps(async () => response());
    deps.readGoUsage = async (opts) => {
      legacyCalls++;
      return {
        kind: "snapshot",
        usage: {
          providerInstanceId: opts.providerInstanceId,
          checkedAt: opts.checkedAt,
          windows: [{ id: "go_rolling", kind: "session", label: "Go · Session", usedPercent: 12 }],
        },
      };
    };
    const result = await probeOpenCode2(params, { now: () => CHECKED_AT }, deps);
    assert.equal(legacyCalls, 1);
    assert.equal(result.usage?.windows[0]?.usedPercent, 12);
  }

  // 500 error returns unavailable snapshot without calling legacy Go fallback
  let legacyOn500 = false;
  const deps500 = makeProbeDeps(async () => new Response(JSON.stringify({ message: "boom" }), { status: 500 }));
  deps500.readGoUsage = async () => {
    legacyOn500 = true;
    return { kind: "clear" };
  };
  const result500 = await probeOpenCode2(params, { now: () => CHECKED_AT }, deps500);
  assert.equal(legacyOn500, false);
  assert.equal(result500.usage?.status, "unavailable");
});

test("OpenCode v1 Go usage reader skips external serverUrl, retries next key on 401, and clears on 403", async () => {
  // External serverUrl -> clear, zero fetch calls
  let calls = 0;
  const external = await readOpenCodeGoUsageLimits({
    providerInstanceId: "opencode",
    checkedAt: CHECKED_AT,
    serverUrl: "https://remote.opencode.example",
    environment: { OPENCODE_API_KEY: "should-not-send" },
    fetchFn: async () => {
      calls++;
      return new Response("", { status: 200 });
    },
  });
  assert.deepEqual(external, { kind: "clear" });
  assert.equal(calls, 0);

  // Set up SQLite opencode.db + auth.json to test candidate ordering, self-hosted exclusion, and 401 retry
  const dir = await mkdtemp(join(tmpdir(), "goat2-opencode-usage-"));
  try {
    const ocDir = join(dir, "opencode");
    await mkdir(ocDir, { recursive: true });
    const dbPath = join(ocDir, "opencode.db");
    const db = new DatabaseSync(dbPath);
    db.exec(`
      CREATE TABLE credential (
        id TEXT PRIMARY KEY,
        integration_id TEXT NOT NULL,
        active INTEGER,
        time_created INTEGER NOT NULL,
        value TEXT NOT NULL
      );
    `);
    // Self-hosted Console server must be ignored for opencode.ai Go usage
    db.prepare("INSERT INTO credential VALUES (?, ?, ?, ?, ?)").run(
      "c1",
      "opencode",
      1,
      100,
      JSON.stringify({ type: "key", key: "self-hosted-key", metadata: { server: "https://selfhosted.example/console" } }),
    );
    // Valid Console key (will return 401 first, forcing retry to auth.json key)
    db.prepare("INSERT INTO credential VALUES (?, ?, ?, ?, ?)").run(
      "c2",
      "opencode-go",
      1,
      200,
      JSON.stringify({ type: "key", key: "db-stale-key", metadata: { server: "https://opencode.ai/console/" } }),
    );
    db.close();

    await writeFile(
      join(ocDir, "auth.json"),
      JSON.stringify({ "opencode-go": { type: "api", key: "auth-file-key" } }),
      "utf8",
    );

    const seenHeaders: Array<{ auth: string | undefined; redirect: RequestRedirect | undefined }> = [];
    const ok = await readOpenCodeGoUsageLimits({
      providerInstanceId: "opencode",
      checkedAt: CHECKED_AT,
      environment: { XDG_DATA_HOME: dir },
      fetchFn: async (_url, init) => {
        const auth = (init?.headers as Record<string, string>)?.Authorization;
        seenHeaders.push({ auth, redirect: init?.redirect });
        if (auth === "Bearer db-stale-key") {
          return new Response("unauthorized", { status: 401 });
        }
        return new Response(
          JSON.stringify({
            usage: {
              rolling: { percent: 22.5, resetsAt: RESET_SESSION },
              weekly: { percent: 60, resetsAt: RESET_WEEKLY },
              monthly: { percent: 110, resetsAt: RESET_MONTHLY },
            },
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });

    assert.deepEqual(seenHeaders, [
      { auth: "Bearer db-stale-key", redirect: "manual" },
      { auth: "Bearer auth-file-key", redirect: "manual" },
    ]);
    assert.deepEqual(ok, {
      kind: "snapshot",
      usage: {
        providerInstanceId: "opencode",
        checkedAt: CHECKED_AT,
        windows: [
          {
            id: "go_rolling",
            kind: "session",
            label: "Go · Session",
            windowDurationMins: 300,
            usedPercent: 22.5,
            resetsAt: RESET_SESSION,
          },
          {
            id: "go_weekly",
            kind: "weekly",
            label: "Go · Weekly",
            windowDurationMins: 10_080,
            usedPercent: 60,
            resetsAt: RESET_WEEKLY,
          },
          {
            id: "go_monthly",
            kind: "monthly",
            label: "Go · Monthly",
            usedPercent: 100,
            resetsAt: RESET_MONTHLY,
          },
        ],
      },
    });

    // 403 -> unsupported (clear)
    const forbidden = await readOpenCodeGoUsageLimits({
      providerInstanceId: "opencode",
      checkedAt: CHECKED_AT,
      environment: { OPENCODE_AUTH_CONTENT: JSON.stringify({ "opencode-go": { type: "api", key: "zen-only" } }) },
      fetchFn: async () => new Response("no go plan", { status: 403 }),
    });
    assert.deepEqual(forbidden, { kind: "clear" });

    // 302 redirect (with redirect: manual) -> unavailable snapshot
    const redirected = await readOpenCodeGoUsageLimits({
      providerInstanceId: "opencode",
      checkedAt: CHECKED_AT,
      environment: { OPENCODE_AUTH_CONTENT: JSON.stringify({ "opencode-go": { type: "api", key: "k" } }) },
      fetchFn: async () => new Response(null, { status: 302, headers: { location: "https://evil.example" } }),
    });
    assert.deepEqual(redirected, {
      kind: "snapshot",
      usage: {
        providerInstanceId: "opencode",
        checkedAt: CHECKED_AT,
        windows: [],
        status: "unavailable",
      },
    });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
