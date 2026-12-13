// @vitest-environment jsdom
import "./useMobileGoatBotSession.testHarness";
import { EnvironmentId } from "@goat2/contracts";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

import {
  bot,
  environment,
  harness,
  render,
  setupSession,
  unmountSession,
} from "./useMobileGoatBotSession.testHarness";
import * as botSessions from "./useMobileGoatBotSession";

const kept = vi.hoisted(() => ({
  files: new Map<string, ReadonlyArray<Record<string, unknown>>>(),
  cleared: [] as string[],
}));
vi.mock("./goatBotOutboxStore", () => ({
  goatBotOutboxStore: {
    load: async (environmentId: string) => kept.files.get(environmentId) ?? [],
    save: async (environmentId: string, records: ReadonlyArray<Record<string, unknown>>) => {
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
