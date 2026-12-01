// OpenCode skills and slash commands in the probe (v1 provider-opencode @916b5ccc1b2: status.ts:279-320,
// 592-638,684-752; driver.ts:547-560,697-739,910-967; openCode2Workspace.ts:88-130; OpenCodeRuntime.ts:837-866).
// Offline doubles and an injected clock only.
import assert from "node:assert/strict";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { probeOpenCode1 } from "../src/engines/opencode/index.ts";
import { probeOpenCode2, type OpenCode2ProbeDependencies } from "../src/engines/opencode2/probe.ts";
import type { ProbeParams } from "../src/protocol.ts";
import * as fake from "./fakes/opencode-sdk.ts";

process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE = fileURLToPath(new URL("./fakes/opencode-sdk.ts", import.meta.url));
const host = { now: () => "2026-12-01T00:00:00.000Z" };
const compact = { name: "compact", description: "Summarize the conversation and reduce context usage" };
const v1Params = (cwd: string | null): ProbeParams => ({ protocol: 1, engine: "opencode", cwd, launch: null });

test("OpenCode 1 probe lists app.skills and command.list in the v1 shape", async () => {
  fake.reset();
  fake.setInventory({
    skills: [
      { name: " beta ", location: "/skills/beta/SKILL.md", description: " Beta skill ", content: "x" },
      { name: "alpha", location: "/skills/alpha/SKILL.md", content: "" },
      { name: "", location: "/skills/nameless/SKILL.md", content: "" },
    ],
    commands: [
      { name: "review", description: "Review", template: "", source: "command", hints: ["$1", "[file]"] },
      { name: "compact", template: "", hints: [] },
      { name: "from-skill", template: "", source: "skill", hints: [] },
      { name: "review", template: "", hints: [] },
    ],
  });
  for (const cwd of [null, process.cwd()]) {
    const result = await probeOpenCode1(v1Params(cwd), host);
    assert.equal(result.status, "ready");
    assert.deepEqual(result.skills, [
      { name: "alpha", path: "/skills/alpha/SKILL.md", enabled: true },
      { name: "beta", path: "/skills/beta/SKILL.md", enabled: true, description: "Beta skill", shortDescription: "Beta skill" },
    ]);
    assert.deepEqual(result.slashCommands, [compact, { name: "review", description: "Review", input: { hint: "$1 [file]" } }]);
  }
});

test("OpenCode 1 skill failures list none on the machine probe and fail a folder's lists", async () => {
  fake.reset();
  fake.setInventory({ skillsError: true, commands: [{ name: "init", template: "", hints: [] }] });
  const machine = await probeOpenCode1(v1Params(null), host);
  assert.equal(machine.status, "ready");
  assert.deepEqual(machine.skills, []);
  assert.deepEqual(machine.slashCommands, [compact, { name: "init" }]);
  const folder = await probeOpenCode1(v1Params(process.cwd()), host);
  assert.equal(folder.status, "ready");
  assert.equal(folder.skills, undefined);
  assert.equal(folder.catalogError, `Failed to probe OpenCode commands and skills for '${process.cwd()}'`);
});

const model = { id: "model-1", providerID: "provider", name: "Model", variants: [], time: { released: 1 }, cost: [], status: "active" };
const skill = (id: string, extra: Record<string, unknown> = {}) => ({ id, name: id, path: `/skills/${id}/SKILL.md`, content: "", ...extra });

function v2(options: { skills: (input: unknown, call: number) => unknown; commands?: (input: unknown) => unknown; events?: unknown[] }) {
  const calls: Array<[string, unknown]> = [];
  let skillCalls = 0;
  const client = {
    model: { list: async () => ({ data: [model] }) },
    provider: { list: async () => ({ data: [] }) },
    skill: { list: async (input: unknown) => { calls.push(["skill.list", input]); return options.skills(input, ++skillCalls); } },
    command: { list: async (input: unknown) => { calls.push(["command.list", input]); return (options.commands ?? (() => ({ location: { directory: "/workspace" }, data: [] })))(input); } },
  };
  const events = options.events && (async function* () { yield* options.events!; })();
  const runtime = { client, version: "2.2.5", close: async () => {}, ...(events ? { events } : {}) };
  let clock = 0;
  const deps: OpenCode2ProbeDependencies = {
    select: async () => ({ generation: "v2", version: "2.2.5" }),
    startRuntime: async () => runtime as unknown as Awaited<ReturnType<NonNullable<OpenCode2ProbeDependencies["startRuntime"]>>>,
    now: () => clock,
    sleep: async (milliseconds) => { clock += milliseconds; },
  };
  return { deps, calls, clock: () => clock };
}
const v2Params = (cwd: string | null): ProbeParams => ({ protocol: 1, engine: "opencode", cwd, launch: null });

test("OpenCode 2 machine probe reads global skills until the scan lists them, and offers /compact", async () => {
  const f = v2({ skills: (_input, call) => ({ location: { directory: "/" }, data: call < 3 ? [] : [skill("b", { name: "Bee", description: " d " }), skill("a")] }) });
  const result = await probeOpenCode2(v2Params(null), host, f.deps);
  assert.equal(result.status, "ready");
  assert.deepEqual(result.skills, [
    { name: "a", path: "/skills/a/SKILL.md", enabled: true },
    { name: "b", path: "/skills/b/SKILL.md", enabled: true, displayName: "Bee", description: "d", shortDescription: "d" },
  ]);
  assert.deepEqual(result.slashCommands, [compact]);
  assert.deepEqual(f.calls, [["skill.list", undefined], ["skill.list", undefined], ["skill.list", undefined]]);
});

test("OpenCode 2 machine probe lists no skills after 5 s of empty answers or a failed read", async () => {
  const empty = v2({ skills: () => ({ data: [] }) });
  const result = await probeOpenCode2(v2Params(null), host, empty.deps);
  assert.deepEqual(result.skills, []);
  assert.deepEqual(result.slashCommands, [compact]);
  assert.equal(empty.calls.length, 20); // the first read, then one every 250 ms while the next can start inside 5 s
  const failed = await probeOpenCode2(v2Params(null), host, v2({ skills: () => { throw new Error("secret skill failure"); } }).deps);
  assert.equal(failed.status, "ready");
  assert.deepEqual(failed.skills, []);
  assert.doesNotMatch(JSON.stringify(failed), /secret/);
});

test("OpenCode 2 folder probe reads skills and commands at the location, again after its scan", async () => {
  const location = { location: { directory: "/workspace" } };
  const f = v2({
    skills: (_input, call) => ({ location: { directory: "/workspace" }, data: call === 1 ? [skill("builtin")] : [skill("builtin"), skill("project")] }),
    commands: () => ({ location: { directory: "/workspace" }, data: [{ name: "init", description: "Init" }, { name: "compact" }] }),
  });
  const result = await probeOpenCode2(v2Params("/workspace"), host, f.deps);
  assert.deepEqual(result.skills?.map((entry) => entry.name), ["builtin", "project"]);
  assert.deepEqual(result.slashCommands, [compact, { name: "init", description: "Init" }]);
  assert.deepEqual(f.calls, [["skill.list", location], ["command.list", location], ["skill.list", location], ["command.list", location]]);

  // A scan that already ended (command.updated and skill.updated for the location) needs one read.
  const scanned = v2({
    skills: () => ({ location: { directory: "/workspace" }, data: [skill("project")] }),
    events: [{ type: "command.updated", location: { directory: "/workspace" } }, { type: "skill.updated", location: { directory: "/workspace" } }],
  });
  const once = await probeOpenCode2(v2Params("/workspace"), host, scanned.deps);
  assert.deepEqual(once.skills?.map((entry) => entry.name), ["project"]);
  assert.deepEqual(scanned.calls, [["skill.list", location], ["command.list", location]]);
});

test("OpenCode 2 folder read failure answers catalogError instead of lists", async () => {
  const f = v2({ skills: () => ({ data: [] }), commands: () => { throw new Error("secret command failure"); } });
  const result = await probeOpenCode2(v2Params("/workspace"), host, f.deps);
  assert.equal(result.status, "ready");
  assert.equal(result.skills, undefined);
  assert.equal(result.slashCommands, undefined);
  assert.equal(result.catalogError, "Failed to list OpenCode commands and skills for '/workspace'");
  assert.doesNotMatch(JSON.stringify(result), /secret/);
});
