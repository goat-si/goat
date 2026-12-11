import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { EnvironmentId, RunId, ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { makeThreadShellFixture } from "../../test-fixtures";
import { dispatchingBot, runningBotCodingThreads, sameBotsFoldRows } from "./threadListBotsFoldRows";

const environmentId = EnvironmentId.make("environment-1");

function thread(
  id: string,
  botWorkKind: string | undefined,
  options: { readonly running?: boolean; readonly startedAt?: string; readonly archived?: boolean } = {},
): EnvironmentThreadShell {
  const base = makeThreadShellFixture({ environmentId, id: ThreadId.make(id), title: id });
  const running = options.running ?? true;
  return {
    ...base,
    archivedAt: options.archived === true ? "2026-12-01T00:00:00.000Z" : null,
    runtime: running
      ? {
          ...base.runtime,
          status: "running",
          activeRunId: RunId.make(`run-${id}`),
          activityStartedAt: options.startedAt ?? "2026-12-01T00:00:00.000Z",
        } as EnvironmentThreadShell["runtime"]
      : base.runtime,
    source: {
      ...base.source,
      activeRunId: running ? RunId.make(`run-${id}`) : null,
      ...(botWorkKind === undefined ? {} : { botWorkKind }),
    },
  };
}

const ids = (threads: ReadonlyArray<EnvironmentThreadShell>) =>
  runningBotCodingThreads(threads).map((entry) => String(entry.id));

describe("runningBotCodingThreads", () => {
  it("counts only a bot's coding threads with an active run", () => {
    expect(
      ids([
        thread("coding", "coding"),
        thread("general", "general"),
        thread("unclassified", undefined),
        // A kind from a newer host is never counted as coding.
        thread("newer", "review"),
        thread("coding-done", "coding", { running: false }),
        thread("coding-archived", "coding", { archived: true }),
      ]),
    ).toEqual(["coding"]);
  });

  it("ignores titles and providers that look like coding work", () => {
    const lookalike = thread("Fix the login bug", undefined);
    expect(ids([{ ...lookalike, providerInstanceId: "codex" as never }])).toEqual([]);
  });

  it("lists the newest run first", () => {
    expect(
      ids([
        thread("older", "coding", { startedAt: "2026-12-01T00:00:00.000Z" }),
        thread("newer", "coding", { startedAt: "2026-12-02T00:00:00.000Z" }),
      ]),
    ).toEqual(["newer", "older"]);
  });

  it("returns an empty list when nothing runs, which the fold reads as no row", () => {
    expect(ids([])).toEqual([]);
    expect(ids([thread("coding-done", "coding", { running: false })])).toEqual([]);
  });

  it("runs on Hermes, which has no ES2023 array methods", () => {
    const prototype = Array.prototype as { toSorted?: unknown };
    const toSorted = prototype.toSorted;
    delete prototype.toSorted;
    try {
      expect(ids([])).toEqual([]);
      expect(ids([thread("older", "coding", { startedAt: "2026-12-01T00:00:00.000Z" }), thread("newer", "coding", { startedAt: "2026-12-02T00:00:00.000Z" })])).toEqual(["newer", "older"]);
    } finally {
      prototype.toSorted = toSorted;
    }
  });
});

describe("sameBotsFoldRows", () => {
  it("keeps the list while a streaming run rewrites its shell, and changes it when a row reads differently", () => {
    const before = [thread("a", "coding")];
    const streamed = [{ ...before[0]!, updatedAt: "2026-12-01T00:00:05.000Z" }];
    expect(sameBotsFoldRows(before, streamed)).toBe(true);
    expect(sameBotsFoldRows(before, [{ ...before[0]!, title: "Renamed" }])).toBe(false);
    expect(sameBotsFoldRows(before, [...before, thread("b", "coding")])).toBe(false);
    expect(sameBotsFoldRows(before, [thread("b", "coding")])).toBe(false);
  });
});


describe("dispatchingBot", () => {
  const bots = [
    { botId: "main", role: "main", name: "Goat", environmentId, sessionThreadId: "thr_main" },
    { botId: "member", role: "member", name: "Mina", environmentId, sessionThreadId: "thr_member" },
  ] as unknown as ReadonlyArray<import("@goat2/contracts").BotProfile>;
  it("resolves own bot, an unloaded launcher session, and the main fallback", () => {
    const work = thread("work", "coding");
    const direct = { ...work, source: { ...work.source, botId: "member" } };
    expect(dispatchingBot(direct, [direct], bots)?.name).toBe("Mina");
    const remote = { ...direct, environmentId: EnvironmentId.make("remote") };
    expect(dispatchingBot(remote, [remote], bots)?.name).toBe("Mina");
    const child = { ...work, lineage: { ...work.lineage, relationshipToParent: "subagent" as const, parentThreadId: ThreadId.make("thr_member") } };
    expect(dispatchingBot(child, [child], bots)?.name).toBe("Mina");
    const launched = { ...remote, source: { ...remote.source, botId: undefined, launchedBy: {
      kind: "launch" as const, threadId: ThreadId.make("thr_member"), environmentId,
      environmentLabel: null, threadTitle: null, via: "ssh_thread_launch" as const,
    } } };
    expect(dispatchingBot(launched, [launched], bots)?.name).toBe("Mina");
    expect(dispatchingBot(work, [work], bots)?.name).toBe("Goat");
    expect(dispatchingBot(work, [work], [])).toBeNull();
  });
  it("terminates cycles", () => {
    const one = thread("one", "coding");
    const cycle = { ...one, lineage: { ...one.lineage, relationshipToParent: "subagent" as const, parentThreadId: one.id } };
    expect(dispatchingBot(cycle, [cycle], bots)?.name).toBe("Goat");
  });
});
