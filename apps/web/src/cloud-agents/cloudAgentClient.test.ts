// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CloudAgentSpawnRequest, CommandError } from "@goat2/contracts-rs";
import { setup, tick } from "../host/client.test-utils.ts";
import { FakeCloudAgents } from "../host/fakeCloudAgents.ts";
import { controlCloudSession, isAnotherStart, startCloudSession, type CloudClient } from "./cloudAgentClient.ts";
import { runCloudCheck, startDecision, type CloudCheckout } from "./cloudCheck.ts";
import { forgetOpenStarts, openStarts } from "./cloudStartKeys.ts";
import { readCloudSessions, refreshCloudSessions } from "./cloudSessions.ts";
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
  expect(readCloudSessions(client)).toHaveLength(6);
  const requests = scene.seen.flatMap((frame) => (frame.type === "cloud_agent" ? [frame.request] : []));
  expect(requests).toEqual([{ kind: "sessions", limit: 50 }, { kind: "session", id: "s-run", refresh: true }]);
});
