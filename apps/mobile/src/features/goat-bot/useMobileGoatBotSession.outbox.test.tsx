// @vitest-environment jsdom
import "./useMobileGoatBotSession.testHarness";
import { EnvironmentId } from "@goat2/contracts";
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

import {
  bot,
  environment,
  harness,
  render,
  setupSession,
  unmountSession,
  view,
} from "./useMobileGoatBotSession.testHarness";
import * as botSessions from "./useMobileGoatBotSession";

const kept = vi.hoisted(() => ({
  files: new Map<string, ReadonlyArray<Record<string, unknown>>>(),
  cleared: [] as string[],
  saves: 0,
  firstSave: null as ReadonlyArray<Record<string, unknown>> | null,
  loadGate: null as Promise<void> | null,
  unreadable: new Set<string>(),
  failReads: 0,
}));
vi.mock("./goatBotOutboxStore", () => ({
  goatBotOutboxStore: {
    load: async (environmentId: string) => {
      if (kept.loadGate !== null) await kept.loadGate;
      if (kept.failReads > 0) {
        kept.failReads -= 1;
        throw new Error("busy");
      }
      if (kept.unreadable.has(environmentId)) throw new Error("locked");
      return kept.files.get(environmentId) ?? [];
    },
    save: async (environmentId: string, records: ReadonlyArray<Record<string, unknown>>) => {
      kept.saves += 1;
      kept.firstSave ??= records;
      kept.files.set(environmentId, records);
    },
    clear: async (environmentId: string) => {
      kept.cleared.push(environmentId);
      kept.files.delete(environmentId);
    },
  },
}));

beforeEach(() => {
  setupSession();
  kept.files.clear();
  kept.cleared = [];
  kept.saves = 0;
  kept.firstSave = null;
  kept.loadGate = null;
  kept.unreadable.clear();
  kept.failReads = 0;
});
afterEach(unmountSession);

it("sends a message kept across a restart by itself once the bot can take it, under its first key (H-36)", async () => {
  const env = EnvironmentId.make("outbox-env");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = [];
  kept.files.set(env, [
    {
      clientKey: "kept-1",
      text: "written offline",
      attachments: [],
      createdAt: "2026-12-13T00:00:00.000Z",
      bot: { environmentId: env, threadId: bot(env).threadId },
      status: "waiting",
    },
    {
      clientKey: "unknown-1",
      text: "was sending when the app stopped",
      attachments: [],
      createdAt: "2026-12-13T00:00:01.000Z",
      bot: { environmentId: env, threadId: bot(env).threadId },
      status: "failed",
    },
  ]);
  const sent: Array<Record<string, unknown>> = [];
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (args.input?.intent === "message") {
      sent.push(args.input);
      return { _tag: "Success", value: { inputId: "accepted-1", state: "accepted" } };
    }
    return { _tag: "Success", value: bot(env) };
  });
  await render();
  await vi.waitFor(() => expect(sent.map((input) => input.text)).toEqual(["written offline"]));
  expect(JSON.stringify(sent[0])).toContain("kept-1");
  // The one whose outcome is unknown waits for the person: kept, never resent by itself.
  await vi.waitFor(() =>
    expect(kept.files.get(env)?.map((record) => [record.clientKey, record.status])).toEqual([
      ["unknown-1", "failed"],
    ]),
  );
  await botSessions.disposeMobileGoatBotEnvironment(env);
  expect(kept.cleared).toEqual([env]);
});

it("deletes a removed computer's kept messages even when it has no session", async () => {
  const env = EnvironmentId.make("never-opened");
  kept.files.set(env, []);
  await botSessions.disposeMobileGoatBotEnvironment(env);
  expect(kept.cleared).toEqual([env]);
});

it("a message typed while kept ones are still being read is saved together with them, never over them", async () => {
  const env = EnvironmentId.make("slow-read-env");
  const gate = Promise.withResolvers<void>();
  kept.loadGate = gate.promise;
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = [];
  kept.files.set(env, [
    {
      clientKey: "kept-2",
      text: "kept earlier",
      attachments: [],
      createdAt: "2026-12-13T00:00:00.000Z",
      bot: { environmentId: env, threadId: bot(env).threadId },
      status: "failed",
    },
  ]);
  const sent: string[] = [];
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (args.input?.intent === "message") {
      sent.push(String(args.input.text));
      return new Promise(() => undefined);
    }
    return { _tag: "Success", value: bot(env) };
  });
  await render();
  await act(async () => {
    expect(view.session.onSend("typed meanwhile")).toBe(true);
  });
  expect(kept.saves).toBe(0);
  expect(sent).toEqual([]);
  gate.resolve();
  await vi.waitFor(() => expect(sent).toEqual(["typed meanwhile"]));
  expect(kept.firstSave?.map((record) => record.text)).toEqual(["kept earlier", "typed meanwhile"]);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("after a read that failed once, saves a message typed offline once a read works (C-gate round 2)", async () => {
  const env = EnvironmentId.make("flaky-read-env");
  kept.failReads = 1;
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = [];
  kept.files.set(env, [
    {
      clientKey: "kept-3",
      text: "kept before the flaky read",
      attachments: [],
      createdAt: "2026-12-13T00:00:00.000Z",
      bot: { environmentId: env, threadId: bot(env).threadId },
      status: "failed",
    },
  ]);
  harness.run.mockImplementation(async (_registry, _command, args) =>
    args.input?.intent === "message"
      ? new Promise(() => undefined)
      : { _tag: "Success", value: bot(env) },
  );
  await render();
  await act(async () => {
    expect(view.session.onSend("typed after the failure")).toBe(true);
  });
  await vi.waitFor(
    () =>
      expect(kept.files.get(env)?.map((record) => record.text)).toEqual([
        "kept before the flaky read",
        "typed after the failure",
      ]),
    { timeout: 4_000 },
  );
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("writes nothing over kept messages it could not read, and still sends new ones", async () => {
  const env = EnvironmentId.make("unreadable-env");
  kept.unreadable.add(env);
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = [];
  const sent: string[] = [];
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (args.input?.intent === "message") {
      sent.push(String(args.input.text));
      return { _tag: "Success", value: { inputId: "accepted-2", state: "accepted" } };
    }
    return { _tag: "Success", value: bot(env) };
  });
  await render();
  await act(async () => {
    expect(view.session.onSend("new while unreadable")).toBe(true);
  });
  await vi.waitFor(() => expect(sent).toEqual(["new while unreadable"]));
  expect(kept.saves).toBe(0);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});
