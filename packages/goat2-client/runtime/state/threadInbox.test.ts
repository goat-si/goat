import { EnvironmentId, ProviderInstanceId, RunId, ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "vitest";

import { sortWorkingThreadsBySend } from "./threadInbox.ts";

const environmentId = EnvironmentId.make("environment-1");

function thread(id: string, working: boolean) {
  return {
    id: ThreadId.make(id),
    environmentId,
    createdAt: "2026-06-01T00:00:00.000Z",
    latestUserMessageAt: null,
    unsettledAt: null,
    latestRun: null,
    hasActionableProposedPlan: false,
    hasPendingApprovals: false,
    hasPendingUserInput: false,
    interactionMode: "default" as const,
    runtime: working
      ? {
          status: "running" as const,
          activeRunId: null,
          providerInstanceId: ProviderInstanceId.make("codex"),
          providerName: "Codex",
          lastError: null,
          updatedAt: "2026-06-01T00:00:00.000Z",
        }
      : null,
  };
}

describe("sortWorkingThreadsBySend", () => {
  it("orders by the last message the user sent, not by later runs", () => {
    const sentFirst = {
      ...thread("sent-first", true),
      latestUserAuthoredMessageAt: "2026-06-01T01:00:00.000Z",
      latestRun: {
        runId: RunId.make("run:wake"),
        status: "running" as const,
        requestedAt: "2026-06-01T04:00:00.000Z",
        startedAt: "2026-06-01T04:00:00.000Z",
        completedAt: null,
        assistantMessageId: null,
      },
    };
    const sentLast = {
      ...thread("sent-last", true),
      latestUserAuthoredMessageAt: "2026-06-01T02:00:00.000Z",
    };
    const launched = { ...thread("launched", true), latestUserAuthoredMessageAt: null };
    expect(
      sortWorkingThreadsBySend([launched, sentFirst, sentLast]).map((thread) => thread.id),
    ).toEqual(["sent-last", "sent-first", "launched"]);
  });

  it("orders threads from servers without the authored time by their latest user message", () => {
    const run = (requestedAt: string) => ({
      runId: RunId.make(`run:${requestedAt}`),
      status: "running" as const,
      requestedAt,
      startedAt: requestedAt,
      completedAt: null,
      assistantMessageId: null,
    });
    const messagedLast = {
      ...thread("messaged-last", true),
      latestUserMessageAt: "2026-06-01T03:00:00.000Z",
      latestRun: run("2026-06-01T03:00:00.000Z"),
    };
    // A continuation run starts later without a new message.
    const continued = {
      ...thread("continued", true),
      latestUserMessageAt: "2026-06-01T02:00:00.000Z",
      latestRun: run("2026-06-01T05:00:00.000Z"),
    };
    expect(sortWorkingThreadsBySend([continued, messagedLast]).map((thread) => thread.id)).toEqual([
      "messaged-last",
      "continued",
    ]);
  });
});
