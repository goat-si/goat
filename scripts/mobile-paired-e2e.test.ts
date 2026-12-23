import assert from "node:assert/strict";
import * as cp from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { PassThrough } from "node:stream";
import { describe, it } from "node:test";

import {
  androidCommands,
  assertIsolatedDataDir,
  decodePairLink,
  deepLink,
  hostEnv,
  iosCommands,
  parseArgs,
  seedOwner,
  seedBoard,
  readEnvironmentId,
  redactPairLinks,
  replayProviderInstance,
  scratchProviderInstances,
  stopProcess,
} from "./mobile-paired-e2e.ts";
import { mockScreenshotPng, replayScript, SEED_BOT_PROMPT, SEED_GALLERY, SEED_THREADS, LIVE_TURN_PROMPT } from "./lib/mobile-e2e/fixtures.ts";
import { pickTurn, runAgent } from "./lib/mobile-e2e/replay-acp-agent.ts";
import { controlStatus, firstLineCollector, penImplProblem } from "./lib/mobile-e2e/pen-impl.ts";
import * as net from "node:net";

/** A fake home with a scratch root and live data folders, removed after the test. */
function fakeHome(t: { after(fn: () => void): void }) {
  const home = fs.realpathSync(fs.mkdtempSync("/tmp/mpe-"));
  t.after(() => fs.rmSync(home, { recursive: true, force: true }));
  const scratch = path.join(home, ".cache", "goat2", "scratch");
  fs.mkdirSync(scratch, { recursive: true });
  for (const live of [".goat2", ".goat2-dev", ".t3"]) fs.mkdirSync(path.join(home, live, "userdata"), { recursive: true });
  return { home, scratch };
}

describe("assertIsolatedDataDir", () => {
  it("accepts a .goat2-dev folder under the scratch root", (t) => {
    const { home, scratch } = fakeHome(t);
    const dir = path.join(scratch, "mobile-paired-e2e", "latest", ".goat2-dev");
    assert.equal(assertIsolatedDataDir(dir, { home, scratchRoots: [scratch] }), dir);
  });

  it("refuses every live data home, its userdata and the CLIsu volume", (t) => {
    const { home, scratch } = fakeHome(t);
    const opts = { home, scratchRoots: [scratch] };
    for (const dir of [
      path.join(home, ".goat2"),
      path.join(home, ".goat2", "userdata", ".goat2-dev"),
      path.join(home, ".goat2-dev"),
      path.join(home, ".goat2-release", ".goat2-dev"),
      path.join(home, ".t3", "x", ".goat2-dev"),
      "/Volumes/CLIsu/.goat2-dev",
    ]) {
      assert.throws(() => assertIsolatedDataDir(dir, opts), /refus/, dir);
    }
  });

  it("refuses a scratch path that a symlink leads into a live home", (t) => {
    const { home, scratch } = fakeHome(t);
    const link = path.join(scratch, "sneaky");
    fs.symlinkSync(path.join(home, ".goat2"), link);
    assert.throws(() => assertIsolatedDataDir(path.join(link, ".goat2-dev"), { home, scratchRoots: [scratch] }), /live GOAT data/);
  });

  it("refuses folders outside the scratch roots, relative paths and other names", (t) => {
    const { home, scratch } = fakeHome(t);
    const opts = { home, scratchRoots: [scratch] };
    assert.throws(() => assertIsolatedDataDir(path.join(home, "Documents", ".goat2-dev"), opts), /scratch root/);
    assert.throws(() => assertIsolatedDataDir("relative/.goat2-dev", opts), /absolute/);
    assert.throws(() => assertIsolatedDataDir(path.join(scratch, "x", "data"), opts), /\.goat2-dev/);
  });

  it("refuses a data dir whose Pen control socket path is too long for macOS", (t) => {
    const { home, scratch } = fakeHome(t);
    const deep = path.join(scratch, "x".repeat(90), ".goat2-dev");
    assert.throws(() => assertIsolatedDataDir(deep, { home, scratchRoots: [scratch] }), /socket path/);
  });
});

describe("parseArgs", () => {
  const home = "/Users/e2e";
  it("defaults to the shared simulator, seeding on and the latest scratch run", () => {
    const o = parseArgs(["--platform", "ios"], home);
    assert.equal(o.platform, "ios");
    assert.equal(o.device, "GOAT Dev iPhone");
    assert.equal(o.seed, true);
    assert.equal(o.accept, true);
    assert.equal(o.hold, true);
    assert.equal(o.runDir, "/Users/e2e/.cache/goat2/scratch/mobile-paired-e2e/latest");
    assert.deepEqual(o.liveModel, { instanceId: "replay-dev", model: "replay-dev" });
  });

  it("reads Android, live turns and target screens", () => {
    const o = parseArgs(["--platform", "android", "--serial", "emulator-5554", "--live-turn", "--live-model", "codex:gpt-6-luna", "--open-thread", "simulator", "--no-seed"], home);
    assert.equal(o.serial, "emulator-5554");
    assert.equal(o.liveTurn, true);
    assert.deepEqual(o.liveModel, { instanceId: "codex", model: "gpt-6-luna" });
    assert.deepEqual(o.target, { kind: "thread", key: "simulator" });
    assert.equal(o.seed, false);
  });

  it("platform none is a host smoke run that exits after the invite", () => {
    const o = parseArgs(["--platform", "none"], home);
    assert.equal(o.hold, false);
  });

  it("selects the usage-limit seed and rejects incompatible options", () => {
    assert.deepEqual(parseArgs(["--platform", "none", "--open-thread", "limit"], home).target, { kind: "thread", key: "limit" });
    assert.throws(() => parseArgs(["--platform", "none", "--open-thread", "limit", "--no-seed"], home), /requires seeding/);
    assert.throws(() => parseArgs(["--platform", "ios", "--open-thread", "limit", "--live-turn", "--live-model", "codex:gpt-6-luna"], home), /cannot share/);
  });

  it("never shares the persistence seed with a real provider or an unseeded run", () => {
    const args = ["--platform", "none", "--open-thread", "persistence"];
    assert.deepEqual(parseArgs(args, home).target, { kind: "thread", key: "persistence" });
    for (const other of [["--no-seed"], ["--live-turn"], ["--live-model", "codex:live"], ["--live-turn", "--live-model", "other:live"]]) {
      assert.throws(() => parseArgs([...args, ...other], home), /persistence/);
    }
  });

  it("selects the board seed and requires seeding", () => {
    assert.deepEqual(parseArgs(["--platform", "none", "--open-thread", "board"], home).target, { kind: "thread", key: "board" });
    assert.throws(() => parseArgs(["--platform", "none", "--open-thread", "board", "--no-seed"], home), /board requires seeding/);
  });

  it("refuses unknown flags, platforms, two targets and a bad live model", () => {
    assert.throws(() => parseArgs(["--platform", "ios", "--pen", "zig"], home), /--pen must be go or rust/);
    assert.throws(() => parseArgs(["--platform", "ios", "--pen-bin", "/x/goat2-dev-pen-rust"], home), /--pen-bin needs --pen rust/);
    assert.throws(() => parseArgs([], home), /--platform/);
    assert.throws(() => parseArgs(["--platform", "web"], home), /--platform/);
    assert.throws(() => parseArgs(["--platform", "ios", "--open-bot", "--open-settings"], home), /one target/);
    assert.throws(() => parseArgs(["--platform", "ios", "--live-model", "luna"], home), /instance:model/);
    assert.throws(() => parseArgs(["--platform", "ios", "--frobnicate"], home), /unknown/);
    assert.throws(() => parseArgs(["--platform", "ios", "--name", "../x"], home), /--name/);
  });
});

describe("board seed", () => {
  const threads = [{ key: "board", threadId: "owner" }, { key: "fix", threadId: "fix" }, { key: "simulator", threadId: "sim" }];
  function fakeBoard(missingOutcome = false, activeCount = 2) {
    const frames: any[] = [];
    const events: any[] = [];
    let plan: any;
    return {
      frames,
      async command(frame: any): Promise<Record<string, unknown>> {
        frames.push(frame);
        const action = frame.action;
        if (action.action === "plan_update") plan = { ...action.input, revision: 1 };
        if (action.action === "post") events.push({ ...action.input, seq: events.length + 3 });
        const result = action.action === "read" ? { epoch: "epoch", highWater: 6, events }
          : action.action === "plan_read" ? { plan: { ...plan, outcomes: missingOutcome ? plan.outcomes.slice(0, 2) : plan.outcomes } }
          : action.action === "members" ? { members: ["fix", "sim"].slice(0, activeCount).map((threadKey) => ({ active: true, threadKey })) }
          : {};
        return { boardAction: { action: action.action, result } };
      },
    };
  }
  it("sends joins, plan, distinct posts and verifies the persisted board", async () => {
    const ws = fakeBoard();
    const proof = await seedBoard(ws, threads);
    assert.deepEqual(ws.frames.map((frame) => frame.type), Array(10).fill("board_action"));
    const actions = ws.frames.map((frame) => frame.action);
    assert.deepEqual(actions.map((a) => a.action), ["join_thread", "join_thread", "plan_update", "post", "post", "post", "post", "read", "plan_read", "members"]);
    assert.deepEqual(actions.slice(0, 2), [{ action: "join_thread", boardId: "brd_owner", threadId: "fix" }, { action: "join_thread", boardId: "brd_owner", threadId: "sim" }]);
    assert.equal(actions[2].input.expectedRevision, 0);
    assert.deepEqual(actions[2].input.outcomes.map((o: any) => o.id), ["o1", "o2", "o3"]);
    const posts = actions.slice(3, 7).map((a) => a.input);
    assert.deepEqual(posts.map((p) => p.kind), ["progress", "done", "blocked", "ask"]);
    assert.equal(new Set(posts.map((p) => p.clientRequestId)).size, 4);
    assert.deepEqual(proof, { boardId: "brd_owner", epoch: "epoch", highWater: 6, eventSeqs: { progress: 3, done: 4, blocked: 5, ask: 6 }, outcomeIds: ["o1", "o2", "o3"], activeMembers: 2 });
  });
  it("rejects missing outcomes and inactive memberships", async () => {
    await assert.rejects(seedBoard(fakeBoard(true), threads), /plan or outcomes missing/);
    await assert.rejects(seedBoard(fakeBoard(false, 1), threads), /fewer than 2 active joined members/);
  });
  it("matches the board fixture to a realistic replay turn", () => {
    const board = SEED_THREADS.find((t) => t.key === "board");
    assert.deepEqual(board, { key: "board", title: "Release readiness", prompt: "[seed:board] Review release readiness." });
    const turn = pickTurn(replayScript(), board!.prompt);
    assert.equal(turn.match, "[seed:board]");
    assert.ok(turn.steps.some((step) => "thought" in step));
    assert.ok(turn.steps.some((step) => "text" in step && step.text.includes("## Release readiness")));
  });

  it("seeds a 40-item numbered list with a paragraph after it", () => {
    const list = SEED_THREADS.find((t) => t.key === "list");
    const turn = pickTurn(replayScript(), list!.prompt);
    assert.equal(turn.match, "[seed:list]");
    const text = turn.steps.map((step) => ("text" in step ? step.text : "")).join("");
    assert.deepEqual(
      [...text.matchAll(/^(\d+)\. /gm)].map((marker) => Number(marker[1])),
      Array.from({ length: 40 }, (_, index) => index + 1),
    );
    assert.ok(text.endsWith("\n\nThat is all 40 checks."));
  });

  it("shows every gallery image in one message, each a different picture", () => {
    const gallery = SEED_THREADS.find((t) => t.key === "gallery");
    const turn = pickTurn(replayScript(), gallery!.prompt);
    assert.equal(turn.match, "[seed:gallery]");
    const text = turn.steps.map((step) => ("text" in step ? step.text : "")).join("");
    assert.deepEqual([...text.matchAll(/!\[[^\]]*\]\(([^)]+)\)/g)].map((image) => image[1]), SEED_GALLERY.map((image) => image.path));
    assert.equal(new Set(SEED_GALLERY.map((_, index) => mockScreenshotPng(40, 320, index).toString("base64"))).size, SEED_GALLERY.length);
  });
});

describe("usage-limit Codex fixture", () => {
  it("responds to the engine with a failed usageLimitExceeded turn", () => {
    const frames = [{ id: 1, method: "thread/start" }, { id: 2, method: "turn/start" }, { id: 3, method: "account/read" }, { id: 4, method: "model/list" }];
    const result = cp.spawnSync(process.execPath, [path.resolve("scripts/lib/mobile-e2e/usage-limit-codex.ts")], {
      input: frames.map((frame) => JSON.stringify(frame)).join("\n") + "\n", encoding: "utf8", env: { PATH: "/usr/bin:/bin" },
    });
    assert.equal(result.status, 0, result.stderr);
    const output = result.stdout.trim().split("\n").map((line) => JSON.parse(line));
    assert.equal(output.find((frame) => frame.id === 3)?.result.account.type, "apiKey");
    assert.equal(output.find((frame) => frame.id === 4)?.result.data[0].model, "gpt-6-luna");
    const completed = output.find((frame) => frame.method === "turn/completed");
    assert.equal(completed.params.turn.status, "failed");
    assert.equal(completed.params.turn.error.codexErrorInfo, "usageLimitExceeded");
    assert.match(completed.params.turn.error.message, /429 Too Many Requests/);
  });
});

describe("persistence Codex fixture", () => {
  it("holds an active turn and interrupts only the matching turn", () => {
    const frames = [
      { id: 1, method: "model/list" },
      { id: 6, method: "thread/goal/get" },
      { id: 2, method: "turn/start", params: { effort: "persistent", clientTurnId: "first" } },
      { id: 3, method: "turn/interrupt", params: { turnId: "wrong" } },
      { id: 4, method: "turn/interrupt", params: { turnId: "mobile-e2e-turn-1" } },
      { id: 5, method: "turn/start", params: { effort: "persistent", clientTurnId: "second" } },
    ];
    const result = cp.spawnSync(process.execPath, [path.resolve("scripts/lib/mobile-e2e/usage-limit-codex.ts"), "--persistence"], {
      input: frames.map((frame) => JSON.stringify(frame)).join("\n") + "\n", encoding: "utf8", env: { PATH: "/usr/bin:/bin" },
    });
    assert.equal(result.status, 0, result.stderr);
    const output = result.stdout.trim().split("\n").map((line) => JSON.parse(line));
    const efforts = output.find((frame) => frame.id === 1).result.data[0].supportedReasoningEfforts;
    assert.ok(efforts.some((item: { reasoningEffort: string }) => item.reasoningEffort === "persistent"));
    assert.deepEqual(output.find((frame) => frame.id === 6).result, { goal: null });
    assert.ok(output.find((frame) => frame.id === 3).error);
    const turns = output.filter((frame) => frame.method?.startsWith("turn/"));
    assert.deepEqual(turns.map((frame) => [frame.method, frame.params.turn.id, frame.params.turn.status]), [
      ["turn/started", "mobile-e2e-turn-1", "inProgress"],
      ["turn/completed", "mobile-e2e-turn-1", "interrupted"],
      ["turn/started", "mobile-e2e-turn-2", "inProgress"],
    ]);
  });
});

describe("device commands", () => {
  const url = "goat2-dev://pair?pen=AbC_d-1";
  it("opens the link on the named iOS simulator", () => {
    assert.deepEqual(iosCommands("UDID-1", url), {
      boot: ["xcrun", "simctl", "boot", "UDID-1"],
      waitBooted: ["xcrun", "simctl", "bootstatus", "UDID-1", "-b"],
      open: ["xcrun", "simctl", "openurl", "UDID-1", url],
      shutdown: ["xcrun", "simctl", "shutdown", "UDID-1"],
    });
  });

  it("reverses Metro and the host port and starts the Dev app's VIEW intent on Android", () => {
    const link = "goat2-dev://threads/env/thr_1?x=1&y='2'";
    const c = androidCommands("emulator-5554", link, 4310, "si.goat.goat2.mobile.dev");
    assert.deepEqual(c.reverse, [
      ["adb", "-s", "emulator-5554", "reverse", "tcp:8081", "tcp:8081"],
      ["adb", "-s", "emulator-5554", "reverse", "tcp:4310", "tcp:4310"],
    ]);
    // adb shell joins its arguments for the device's sh: the link is one single-quoted word.
    assert.deepEqual(c.open, [
      "adb", "-s", "emulator-5554", "shell",
      "am start -W -a android.intent.action.VIEW -d 'goat2-dev://threads/env/thr_1?x=1&y='\\''2'\\''' si.goat.goat2.mobile.dev",
    ]);
    assert.deepEqual(c.unreverse, [
      ["adb", "-s", "emulator-5554", "reverse", "--remove", "tcp:8081"],
      ["adb", "-s", "emulator-5554", "reverse", "--remove", "tcp:4310"],
    ]);
  });

  it("builds deep links to the screen under test", () => {
    assert.equal(deepLink("goat2-dev", { kind: "thread", environmentId: "envabc", threadId: "thr_1" }), "goat2-dev://threads/envabc/thr_1");
    assert.equal(deepLink("goat2-dev", { kind: "bot" }), "goat2-dev://bot");
    assert.equal(deepLink("goat2-dev", { kind: "settings" }), "goat2-dev://settings");
    assert.equal(deepLink("goat2-dev", { kind: "route", path: "/settings/about" }), "goat2-dev://settings/about");
  });

  it("links threads with the id from <dataDir>/environment-id, the one the phone knows the machine by", (t) => {
    const dir = fs.mkdtempSync("/tmp/mpe-env-");
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    assert.equal(readEnvironmentId(dir), undefined);
    fs.writeFileSync(path.join(dir, "environment-id"), "  \n");
    assert.equal(readEnvironmentId(dir), undefined);
    fs.writeFileSync(path.join(dir, "environment-id"), "3f0c9a52-6d1e-4b7a-9c3e-2a1b0c9d8e7f\n");
    const id = readEnvironmentId(dir) as string;
    assert.equal(deepLink("goat2-dev", { kind: "thread", environmentId: id, threadId: "thr_1" }), "goat2-dev://threads/3f0c9a52-6d1e-4b7a-9c3e-2a1b0c9d8e7f/thr_1");
  });

  it("masks pair link payloads in error text", () => {
    assert.equal(
      redactPairLinks("openurl failed for goat2-dev://pair?pen=AbC_d-1xyz and goat2://pair?pen=Q9"),
      "openurl failed for goat2-dev://pair?pen=<redacted> and goat2://pair?pen=<redacted>",
    );
  });
});

describe("decodePairLink", () => {
  const head = (version: number) => {
    const b = Buffer.alloc(85);
    b[0] = version;
    b.writeUInt32BE(1_900_000_000, 81);
    return b;
  };
  const link = (bytes: Buffer) => "goat2-dev://pair?pen=" + bytes.toString("base64url");

  it("reads a direct-address QR (version 2) without exposing the secret", () => {
    const relay = Buffer.from("relay.dev.goat.si");
    const body = Buffer.concat([
      head(2),
      Buffer.from([1, relay.length]), relay,
      Buffer.from([2, 4, 192, 168, 1, 20, 0x1f, 0x90, 6]), Buffer.alloc(16, 0), Buffer.from([0x00, 0x50]),
    ]);
    body[85 + 2 + relay.length + 9 + 15] = 1; // ::1-style last byte for the v6 entry
    const d = decodePairLink(link(body));
    assert.equal(d.scheme, "goat2-dev");
    assert.equal(d.version, 2);
    assert.equal(d.expiresAt, new Date(1_900_000_000_000).toISOString());
    assert.deepEqual(d.relays, ["relay.dev.goat.si"]);
    assert.deepEqual(d.direct, ["192.168.1.20:8080", "[::1]:80"]);
    assert.equal(JSON.stringify(d).includes(body.subarray(49, 81).toString("base64url")), false);
  });

  it("reads a relay-only QR (version 1) and refuses what is not a pair link", () => {
    const d = decodePairLink(link(Buffer.concat([head(1), Buffer.from([0])])));
    assert.equal(d.version, 1);
    assert.deepEqual(d.direct, []);
    assert.throws(() => decodePairLink("https://example.com/?pen=abc"), /pair link/);
    assert.throws(() => decodePairLink("goat2-dev://pair?pen=AAAA"), /short/);
  });
});

describe("hostEnv", () => {
  it("starts the scratch host on Rust Pen only for --pen rust, never from the parent's GOAT_PEN_IMPL (C-1)", () => {
    const parent = { HOME: "/Users/e2e", GOAT_PEN_IMPL: "rust" };
    assert.equal(hostEnv(parent, "/scratch/.goat2-dev").GOAT_PEN_IMPL, "go");
    assert.equal(hostEnv(parent, "/scratch/.goat2-dev", "go").GOAT_PEN_IMPL, "go");
    assert.equal(hostEnv({ HOME: "/Users/e2e" }, "/scratch/.goat2-dev", "rust").GOAT_PEN_IMPL, "rust");
  });

  it("passes an allowlist only: no parent host identity, token or Electron mode", () => {
    const env = hostEnv(
      { HOME: "/Users/e2e", USER: "e2e", LANG: "C", TMPDIR: "/tmp/", GOAT2_HOST_TOKEN: "secret", GOAT2_DATA_DIR: "/Users/e2e/.goat2", GOAT_X: "1", ELECTRON_RUN_AS_NODE: "1", T3CODE_HOME: "x", OPENAI_API_KEY: "sk" },
      "/scratch/.goat2-dev",
    );
    assert.deepEqual(env, {
      HOME: "/Users/e2e",
      USER: "e2e",
      LANG: "C",
      TMPDIR: "/tmp/",
      PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
      GOAT2_DATA_DIR: "/scratch/.goat2-dev",
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_OWNER: "service",
      GOAT_PEN_IMPL: "go",
    });
  });
});

describe("replayProviderInstance", () => {
  it("is a local acpRegistry command running the replay agent on its script", () => {
    const i = replayProviderInstance("/bin/node", "/repo/agent.ts", "/run/replay.json");
    assert.deepEqual(i, {
      instanceId: "replay-dev",
      driver: "acpRegistry",
      acpAgentId: "replay-dev",
      displayName: "Replay (dev)",
      enabled: true,
      config: { source: "local", commandPath: "/bin/node", commandArgs: JSON.stringify(["/repo/agent.ts", "--script", "/run/replay.json"]) },
    });
  });

  it("saves every built-in provider off except the one a live turn keeps", () => {
    const replay = replayProviderInstance("/bin/node", "/a.ts", "/r.json");
    const all = scratchProviderInstances(replay);
    assert.equal(all[0], replay);
    assert.ok(all.slice(1).every((i) => "enabled" in i && i.enabled === false));
    assert.ok(all.some((i) => i.instanceId === "codex"));
    assert.equal(scratchProviderInstances(replay, "codex").some((i) => i.instanceId === "codex"), false);
  });
});

describe("stopProcess", () => {
  /** A child that printed "ready" (so its signal handler is armed) before the deadline under test starts. */
  async function readyChild(t: { after(fn: () => void): void }, body: string) {
    const child = cp.spawn(process.execPath, ["-e", body], { stdio: ["ignore", "pipe", "ignore"] });
    t.after(() => {
      try {
        process.kill(child.pid as number, "SIGKILL");
      } catch {}
    });
    // Bounded by the test's own timeout (READY_BOUND): the deadline under test starts only after "ready".
    await new Promise<void>((resolve, reject) => {
      child.once("exit", (code) => reject(new Error("child exited (" + code + ") before it said ready")));
      child.stdout.on("data", (d) => {
        if (String(d).includes("ready")) resolve();
      });
    });
    return child;
  }

  const READY_BOUND = { timeout: 15_000 };

  it("stops a child that exits on SIGTERM without escalating", READY_BOUND, async (t) => {
    const child = await readyChild(t, "process.on('SIGTERM',()=>process.exit(0));console.log('ready');setInterval(()=>{},1000)");
    assert.equal(await stopProcess(child, 5_000), "SIGTERM");
  });

  it("kills a child that ignores SIGTERM once the grace ends", READY_BOUND, async (t) => {
    const child = await readyChild(t, "process.on('SIGTERM',()=>{});console.log('ready');setInterval(()=>{},1000)");
    assert.equal(await stopProcess(child, 300), "SIGKILL");
  });
});

describe("Replay (dev) agent", () => {
  it("answers initialize, session/new and a seeded prompt with streamed updates and end_turn", { timeout: 10_000 }, async () => {
    const input = new PassThrough();
    const out: Array<Record<string, any>> = [];
    let answered: () => void = () => {};
    const prompted = new Promise<void>((resolve) => (answered = resolve));
    const done = runAgent(replayScript(), input, (m) => {
      out.push(m as Record<string, any>);
      if ((m as { id?: unknown }).id === 3) answered();
    }, 0);
    const send = (m: unknown) => input.write(JSON.stringify(m) + "\n");
    send({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: 1 } });
    send({ jsonrpc: "2.0", id: 2, method: "session/new", params: { cwd: "/tmp", mcpServers: [] } });
    send({ jsonrpc: "2.0", id: 3, method: "session/prompt", params: { sessionId: "s1", prompt: [{ type: "text", text: SEED_THREADS[1]!.prompt }] } });
    send({ jsonrpc: "2.0", id: 4, method: "nope" });
    await prompted;
    input.end();
    await done;
    assert.equal(out.find((m) => m.id === 1)?.result.protocolVersion, 1);
    assert.equal(out.find((m) => m.id === 2)?.result.models.currentModelId, "replay-dev");
    const kinds = out.filter((m) => m.method === "session/update").map((m) => m.params.update.sessionUpdate);
    assert.ok(kinds.includes("agent_thought_chunk") && kinds.includes("tool_call") && kinds.includes("agent_message_chunk"));
    const image = out.find((m) => m.params?.update?.content?.some?.((c: any) => c.content?.type === "image"));
    assert.ok(image, "the simulator turn carries a screenshot");
    assert.deepEqual(out.find((m) => m.id === 3)?.result, { stopReason: "end_turn" });
    assert.equal(out.find((m) => m.id === 4)?.error.code, -32601);
  });

  it("gives every seed prompt, the bot prompt and the live prompt its own turn", () => {
    const script = replayScript();
    const fallback = script.turns.at(-1);
    for (const prompt of [...SEED_THREADS.map((s) => s.prompt), SEED_BOT_PROMPT, LIVE_TURN_PROMPT]) {
      assert.notEqual(pickTurn(script, prompt), fallback, prompt);
    }
    assert.equal(pickTurn(script, LIVE_TURN_PROMPT).slow, true);
  });

  it("makes a valid PNG for the screenshot tool call", () => {
    const png = mockScreenshotPng(40, 60);
    assert.deepEqual([...png.subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    assert.equal(png.readUInt32BE(16), 40);
    assert.equal(png.readUInt32BE(20), 60);
  });
});

it("seeds only the ready scratch Hub with the exact current owner tuple", () => {
  const fence = { clusterId: "fleet", nodeId: "solo", generation: "1", rosterRevision: "2" };
  const poolOwner = { ...fence, v: 1, phase: "ready", roster: { "solo/goat": "goat" } };
  const status = { type: "host_status", poolOwner, poolBrain: { answering: "solo" } };
  assert.equal(seedOwner({}), undefined);
  assert.equal(seedOwner({ ...status, poolOwner: { ...poolOwner, phase: "preparing" } }), undefined);
  assert.equal(seedOwner({ ...status, poolBrain: {} }), undefined);
  assert.equal(seedOwner({ ...status, poolMain: { nodeId: "solo", botId: "goat" } }), undefined);
  assert.deepEqual(seedOwner(status), fence);
});

describe("Pen implementation check (C-1)", () => {
  const running = { active: "rust", source: "env" };
  it("passes a Rust node the host reports running, and a Go node on the default", () => {
    assert.equal(penImplProblem("rust", { impl: "rust", version: "dev" }, running), undefined);
    assert.equal(penImplProblem("go", { version: "dev" }, { active: "go", source: "default" }), undefined);
    assert.equal(penImplProblem("go", { version: "dev" }, undefined), undefined);
  });
  it("names a Go node, a host on Go or a blocked Rust host when Rust was asked for", () => {
    assert.match(penImplProblem("rust", { version: "dev" }, running) ?? "", /status says impl null, not rust/);
    assert.match(penImplProblem("rust", { impl: "rust" }, { active: "go", source: "default" }) ?? "", /active is "go", not rust/);
    assert.match(penImplProblem("rust", { impl: "rust" }, { ...running, blocked: "notRunning" }) ?? "", /blocked is "notRunning"/);
    assert.match(penImplProblem("rust", { impl: "rust" }, undefined) ?? "", /active is null/);
  });
  it("names a Rust node when Go was asked for", () => {
    assert.match(penImplProblem("go", { impl: "rust" }, { active: "go", source: "default" }) ?? "", /impl "rust", not Go/);
    assert.match(penImplProblem("go", {}, running) ?? "", /active is "rust", not go/);
  });
  it("reads one status line from a control socket and refuses a socket that answers nothing", async (t) => {
    const dir = fs.realpathSync(fs.mkdtempSync("/tmp/mpe-sock-"));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    const socket = path.join(dir, "control.sock");
    const requests: string[] = [];
    const server = net.createServer((c) => c.once("data", (d) => { requests.push(String(d)); c.end('{"impl":"rust","version":"dev"}\n'); }));
    await new Promise<void>((resolve) => server.listen(socket, resolve));
    t.after(() => server.close());
    assert.deepEqual(await controlStatus(socket), { impl: "rust", version: "dev" });
    assert.deepEqual(requests, ['{"op":"status"}\n']);
    await assert.rejects(controlStatus(path.join(dir, "missing.sock")), /ENOENT/);
  });
  it("joins a status line that arrives in pieces, and refuses one that never ends", async (t) => {
    const collect = firstLineCollector(16);
    assert.equal(collect('{"impl":"ru'), undefined);
    assert.equal(collect('st"}\n{"next":1}\n'), '{"impl":"rust"}');
    const endlessLine = firstLineCollector(16);
    assert.equal(endlessLine("x".repeat(10)), undefined);
    assert.throws(() => endlessLine("x".repeat(10)), /longer than 16 characters/);
    const dir = fs.realpathSync(fs.mkdtempSync("/tmp/mpe-sock-"));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    const endless = path.join(dir, "endless.sock");
    const flood = net.createServer((c) => c.once("data", () => c.write("x".repeat(70 * 1024))));
    await new Promise<void>((resolve) => flood.listen(endless, resolve));
    t.after(() => flood.close());
    await assert.rejects(controlStatus(endless), /longer than 65536 characters/);
  });
  it("parses --pen and --pen-bin", () => {
    const o = parseArgs(["--platform", "none", "--pen", "rust", "--pen-bin", "/x/goat2-dev-pen-rust"], "/Users/e2e");
    assert.equal(o.pen, "rust");
    assert.equal(o.penBin, "/x/goat2-dev-pen-rust");
    assert.equal(parseArgs(["--platform", "none"], "/Users/e2e").pen, "go");
  });
});
