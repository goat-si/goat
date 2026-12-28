// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CloudAgentSpawnRequest, CommandError } from "@goat2/contracts-rs";
import { setup, tick } from "../host/client.test-utils.ts";
import { FakeCloudAgents } from "../host/fakeCloudAgents.ts";
import { openCloudDialog, handoffStarted, type HandoffRequest } from "./cloudDialogs.ts";
import { loadCloudAccounts, readCloudAccounts } from "./cloudOverviews.ts";
import { NO_CHOICES } from "./cloudSpawn.ts";
import { capabilitiesOf } from "./cloudTargets.ts";
import { startAndShow } from "./startCloudAgent.ts";
import { controlCloudSession, isAnotherStart, startCloudSession, type CloudClient } from "./cloudAgentClient.ts";
import { checkCloudTarget, runCloudCheck, startDecision, type CloudCheckout } from "./cloudCheck.ts";
import { forgetOpenStarts, openStarts } from "./cloudStartKeys.ts";
import { keepCloudSession, readCloudSessions, refreshCloudSessions } from "./cloudSessions.ts";
import { withLocalWork } from "../host/fakeCloudAgents.ts";

afterEach(() => { forgetOpenStarts(); window.localStorage.clear(); });

const input: CloudAgentSpawnRequest = { providerId: "devinCloud", providerInstanceId: "devin-work", prompt: "Fix the secret thing", repos: [] };
const error = (code: CommandError["code"], reason: string): CommandError => ({ code, reason, message: reason, retryable: false });
const host = (...answers: Array<CommandError | null>) => {
  const keys: string[] = [];
  const command = vi.fn(async (_body: unknown, key?: string) => {
    keys.push(key ?? "");
    const refused = answers.shift() ?? null;
    return refused ? { type: "command_result", reqId: "", ok: false, error: refused }
      : { type: "command_result", reqId: "", ok: true, value: { cloudAgent: { kind: "session", session: { id: "s", lifecycle: "booting", createdAt: "" } } } };
  });
  return { client: { command } as unknown as CloudClient, keys, command };
};

describe("one start, one key", () => {
  it("asks again with the same key after a lost answer, also after a reload", async () => {
    const { client, keys } = host(error("unknown_outcome", "no_answer"));
    expect(await startCloudSession(client, input, null)).toMatchObject({ ok: false, outcome: "lost" });
    expect(JSON.stringify(window.localStorage)).not.toContain("secret thing");
    expect(isAnotherStart(input, null)).toBe(false);
    // Another window connection, as after a reload.
    const again = host();
    expect((await startCloudSession(again.client, input, null)).ok).toBe(true);
    expect(again.keys).toEqual(keys);
    expect(openStarts()).toEqual([]);
  });

  it.each([["conflict", "idempotency_conflict"], ["internal", "internal"], ["timeout", "timeout"], ["unavailable", "remote_unreachable"]] as const)("does not take %s for a proof that nothing started", async (code, reason) => {
    const { client } = host(error(code, reason));
    expect(await startCloudSession(client, input, null)).toMatchObject({ outcome: "lost" });
    expect(isAnotherStart({ ...input, prompt: "Something else" }, null)).toBe(true);
  });

  it("forgets the key after a refusal, so the next try is a new one", async () => {
    const { client, keys } = host(error("failed_precondition", "connect"));
    expect(await startCloudSession(client, input, null)).toMatchObject({ outcome: "refused" });
    expect(isAnotherStart(input, null)).toBe(false);
    await startCloudSession(client, input, null);
    expect(new Set(keys).size).toBe(2);
  });

  it("keeps an open start's key when the next try never left this window or was turned away at the door", async () => {
    const { client, keys } = host(error("unknown_outcome", "no_answer"), error("unavailable", "not_connected"), error("permission_denied", "permission_denied"));
    await startCloudSession(client, input, null);
    expect(await startCloudSession(client, input, null)).toMatchObject({ outcome: "refused" });
    await startCloudSession(client, input, null);
    await startCloudSession(client, input, null);
    expect(new Set(keys).size).toBe(1);
    expect(openStarts()).toEqual([]);
  });

  it("ends an open start when the provider turned it down for its rate", async () => {
    const { client } = host(error("unknown_outcome", "no_answer"), error("resource_exhausted", "rate_limited"));
    await startCloudSession(client, input, null);
    await startCloudSession(client, input, null);
    expect(openStarts()).toEqual([]);
  });

  it("keeps a lost message's key when the next try never left this window", async () => {
    const { client, keys } = host(error("unknown_outcome", "no_answer"), error("unavailable", "not_connected"));
    for (let turn = 0; turn < 3; turn += 1) await controlCloudSession(client, "s", { kind: "send", text: "Go on" }, null);
    expect(new Set(keys).size).toBe(1);
  });

  it("asks a person before it starts another one after a final unknown answer", async () => {
    const { client, keys } = host(error("unknown_outcome", "unknown_outcome"));
    expect(await startCloudSession(client, input, null)).toMatchObject({ outcome: "unknown" });
    expect(isAnotherStart(input, null)).toBe(true);
    forgetOpenStarts();
    expect(isAnotherStart(input, null)).toBe(false);
    await startCloudSession(client, input, null);
    expect(new Set(keys).size).toBe(2);
  });

  it("keeps a message's key after a lost answer and gives every stop its own", async () => {
    const lost = error("unknown_outcome", "no_answer");
    const { client, keys } = host(lost, null, lost, lost);
    const send = { kind: "send", text: "Go on" } as const;
    await controlCloudSession(client, "s", send, null);
    await controlCloudSession(client, "s", send, null);
    await controlCloudSession(client, "s", { kind: "stop" }, null);
    await controlCloudSession(client, "s", { kind: "stop" }, null);
    expect(keys[0]).toBe(keys[1]);
    expect(new Set(keys).size).toBe(3);
  });
});

describe("what Send does", () => {
  const target = { providerId: "devinCloud", providerInstanceId: "devin-work", machine: null } as const;
  const checkout: CloudCheckout = { cwd: "/repo", machine: null, threadId: null, remoteUrl: "git@github.com:goat-si/goat.git", remoteName: "origin", branch: null, fromFolder: true };
  const draft = { target, withoutRepository: false, startAnyway: null };
  const demo = async (scene = new FakeCloudAgents()) => {
    const { fake, client } = setup();
    fake.serveCloudAgents(scene);
    await tick();
    expect(client.getSnapshot().connection).toBe("open");
    return { scene, client };
  };

  it("starts with the folder's branch when the account reaches it", async () => {
    const { client } = await demo();
    const check = await runCloudCheck(client, target, checkout);
    expect(startDecision(checkout, check, draft)).toEqual({ kind: "start", repos: [{ remoteUrl: checkout.remoteUrl, branch: "main" }] });
  });

  it("opens the handoff for local work, and offers to leave it out only when the branch is on the remote", async () => {
    const { scene, client } = await demo(withLocalWork(new FakeCloudAgents()));
    expect(startDecision(checkout, await runCloudCheck(client, target, checkout), draft)).toMatchObject({ kind: "handoff", skippable: true });
    scene.branch = "feature";
    expect(startDecision(checkout, await runCloudCheck(client, target, checkout), draft)).toMatchObject({ kind: "handoff", skippable: false });
    // Another branch than the folder's cannot be pushed from here.
    const other = { ...checkout, branch: "elsewhere", fromFolder: false };
    expect(startDecision(other, await runCloudCheck(client, target, other), draft)).toEqual({ kind: "panel" });
  });

  it("starts nothing without an answer for exactly this account and folder", async () => {
    const { client } = await demo();
    const check = await runCloudCheck(client, target, checkout);
    expect(startDecision(checkout, null, draft)).toEqual({ kind: "panel" });
    expect(startDecision(checkout, { ...check, phase: "checking" }, draft)).toEqual({ kind: "panel" });
    expect(startDecision({ ...checkout, cwd: "/other" }, check, draft)).toEqual({ kind: "panel" });
    expect(startDecision(checkout, check, { ...draft, target: { ...target, providerInstanceId: "devin-personal" } })).toEqual({ kind: "panel" });
  });

  it("starts nothing when the folder's changes could not be read", async () => {
    const { scene, client } = await demo();
    scene.refusals.git_status = error("internal", "git_failed");
    const check = await runCloudCheck(client, target, checkout);
    expect(check.phase).toBe("failed");
    expect(startDecision(checkout, check, draft)).toEqual({ kind: "panel" });
  });

  it("starts unverified only after a person said so for this check", async () => {
    const { scene, client } = await demo();
    scene.access["devin-work"] = { access: "unknown_unverified" };
    const check = await runCloudCheck(client, target, checkout);
    expect(startDecision(checkout, check, draft)).toEqual({ kind: "panel" });
    expect(startDecision(checkout, check, { ...draft, startAnyway: "another check" })).toEqual({ kind: "panel" });
    expect(startDecision(checkout, check, { ...draft, startAnyway: check.key }).kind).toBe("start");
  });

  it("sends no repository when a person chose to go without it", () => {
    expect(startDecision(checkout, null, { ...draft, withoutRepository: true })).toEqual({ kind: "start", repos: [] });
    expect(startDecision(null, null, draft)).toEqual({ kind: "start", repos: [] });
    expect(startDecision(null, null, { ...draft, target: null })).toEqual({ kind: "panel" });
  });
});

it("reads the list and asks a provider only about sessions that work", async () => {
  const { fake, client } = setup();
  const scene = fake.serveCloudAgents();
  await tick();
  await refreshCloudSessions(client);
  expect(readCloudSessions(client)).toHaveLength(7);
  const requests = scene.seen.flatMap((frame) => (frame.type === "cloud_agent" ? [frame.request] : []));
  expect(requests).toEqual([{ kind: "sessions", limit: 50 }, { kind: "session", id: "s-run", refresh: true }]);
});

it("starts nothing when the typed limit cannot go along", async () => {
  const { fake, client } = setup();
  const scene = fake.serveCloudAgents();
  await tick();
  const start = { prompt: "Go", repos: [], choices: { ...NO_CHOICES, limit: "5" } };
  // Nothing is known about the provider yet.
  expect(await startAndShow(client, { ...start, target: { providerId: "devinCloud", providerInstanceId: "devin-work", machine: null } })).toMatchObject({ ok: false, outcome: "refused" });
  await loadCloudAccounts(client, null);
  // Grok keeps no limit.
  expect(await startAndShow(client, { ...start, target: { providerId: "grokCloud", providerInstanceId: "grok", machine: null } })).toMatchObject({ ok: false, outcome: "refused" });
  expect(scene.seen.some((frame) => frame.type === "cloud_agent" && frame.request.kind === "spawn")).toBe(false);
  expect((await startAndShow(client, { ...start, target: { providerId: "devinCloud", providerInstanceId: "devin-work", machine: null } })).ok).toBe(true);
  expect(scene.seen.at(-1)).toMatchObject({ request: { kind: "spawn", input: { maxCostCents: 500 } } });
});

it("shows the models a provider named while it was asked about the account", async () => {
  const { fake, client } = setup();
  const scene = fake.serveCloudAgents();
  await tick();
  await loadCloudAccounts(client, null);
  scene.named = { "devin-work": [{ id: "swe-3", label: "SWE-3", efforts: ["low", "max"] }] };
  const at = (providerInstanceId: string) => ({ providerId: "devinCloud", providerInstanceId, machine: null }) as const;
  const checkout: CloudCheckout = { cwd: "/repo", machine: null, threadId: null, remoteUrl: "git@github.com:goat-si/goat.git", remoteName: "origin", branch: "main", fromFolder: false };
  await checkCloudTarget(client, at("devin-work"), checkout);
  const models = (account: string) => capabilitiesOf(readCloudAccounts(client), at(account))?.models.map((model) => model.id);
  expect(models("devin-work")).toEqual(["swe-3"]);
  // Another account of the provider keeps its own.
  expect(models("devin-personal")).toEqual(["swe-2", "swe-2-fast"]);
  // A check that failed learned nothing, so nothing is read again.
  scene.refusals.preflight = error("internal", "internal");
  await checkCloudTarget(client, at("devin-work"), checkout);
  expect(scene.seen.at(-1)).toMatchObject({ request: { kind: "preflight" } });
});

it("keeps what it knew about the accounts when a later read fails", async () => {
  const { fake, client } = setup();
  const scene = fake.serveCloudAgents();
  await tick();
  await loadCloudAccounts(client, null);
  scene.refusals.overview = error("internal", "internal");
  await loadCloudAccounts(client, null);
  expect(readCloudAccounts(client)[0]).toMatchObject({ status: "failed" });
  expect(readCloudAccounts(client)[0]?.providers.length).toBeGreaterThan(0);
});

it("keeps a session that changed while the list was being read", async () => {
  const { fake, client } = setup();
  const scene = fake.serveCloudAgents();
  await tick();
  await refreshCloudSessions(client);
  const slept = scene.sessions.find((entry) => entry.id === "s-run");
  const reading = refreshCloudSessions(client);
  if (slept) keepCloudSession(client, null, { ...slept, lifecycle: "sleeping" });
  if (slept) keepCloudSession(client, null, { ...slept, id: "s-just-started" });
  await reading;
  const state = (id: string) => readCloudSessions(client).find((row) => row.session.id === id)?.session.lifecycle;
  expect(state("s-run")).toBe("sleeping");
  expect(state("s-just-started")).toBe("running");
});

it("never lets another dialog take the place of an open handoff", () => {
  const request = (done: (started: boolean) => void) => ({ done }) as unknown as HandoffRequest;
  const client = {} as Parameters<typeof startAndShow>[0];
  const [first, second, third] = [vi.fn(), vi.fn(), vi.fn()];
  openCloudDialog({ kind: "handoff", client, request: request(first) });
  openCloudDialog({ kind: "handoff", client, request: request(second) });
  openCloudDialog({ kind: "session", client, id: "s", machine: null });
  // The second one was turned away, and the first is still the open one: closing tells it.
  expect(second).toHaveBeenCalledExactlyOnceWith(false);
  expect(first).not.toHaveBeenCalled();
  openCloudDialog(null);
  expect(first).toHaveBeenCalledExactlyOnceWith(false);

  // After its start it gives way, and is told only once.
  const mine = request(third);
  openCloudDialog({ kind: "handoff", client, request: mine });
  handoffStarted(mine, null);
  openCloudDialog({ kind: "session", client, id: "s", machine: null });
  openCloudDialog(null);
  expect(third).toHaveBeenCalledExactlyOnceWith(true);
});
