// Part 3 closing gate: the shared core scenarios (testing/coreParityScenario.ts) on @goat2/client itself, the folds
// both surfaces build on. The web (apps/web/src/v1/seam/goat2/coreParity.test.ts) and the phone
// (apps/mobile/src/lib/coreParity.test.ts) run the same list through their own production folds.
import type { DecisionItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { approvalRequestKind } from "./approvalKind.ts";
import { freshThreadSubscriptions } from "./connectionLifecycle.ts";
import { decisionItemCommonFields, sanitizeDecisionOptions } from "./decisionProjection.ts";
import { apply, emptyState, emptyThread, type HostState } from "./hostStore.ts";
import { readHostStatusFlags } from "./hostStatusFlags.ts";
import { foldInboxSnapshot } from "./inboxSnapshot.ts";
import { parseLiveVisualFenceMeta } from "./liveVisualFence.ts";
import { Outbox, collectAcceptedClientRequestIds, memoryStorage } from "./outbox.ts";
import {
  CORE_PARITY_SCENARIOS,
  LIVE_VISUAL_META_CASES,
  parityInboxRow,
  parityToolOutputText,
  type CoreParitySurface,
  type CoreParityThread,
} from "./testing/coreParityScenario.ts";

function coreThread(threadId: string): CoreParityThread {
  let state: HostState = emptyState();
  const ids = ["c-1", "c-other"];
  let made = 0;
  const outbox = new Outbox(memoryStorage(), () => ids[made++] ?? "req-" + made, () => "2026-12-10T00:00:00.000Z");
  outbox.add({ threadId }, "Say hello", "followup");
  outbox.add({ threadId }, "Also this", "followup");
  outbox.flush((target) => target.threadId ?? null, () => {});
  return {
    subscribe(subId) {
      if (state.threads[threadId]) outbox.onDisconnect();
      state = { ...state, threads: freshThreadSubscriptions(state.threads, [threadId], (id) => emptyThread(id, null), () => subId) };
    },
    apply(frame) {
      const result = apply(state, frame);
      state = result.state;
      if (frame.type === "thread_event" && frame.line.type === "input.accepted") outbox.onAccepted(new Set([frame.line.clientRequestId]));
      if (frame.type === "thread_event_batch") outbox.onAccepted(collectAcceptedClientRequestIds(frame.lines, { includeEmpty: true }));
      return { resync: result.outgoing.some((out) => out.type === "resync_item") };
    },
    view() {
      const view = state.threads[threadId];
      return { seqs: view?.lines.map((line) => line.seq) ?? [], streaming: { ...view?.streaming }, toolOutput: parityToolOutputText(state.toolOutput[threadId]) };
    },
    confirmed: (clientRequestId) => !outbox.list().some((entry) => entry.clientRequestId === clientRequestId),
  };
}

const projectOpen = (item: DecisionItem) => {
  const fields = decisionItemCommonFields(item);
  return parityInboxRow({
    id: item.id,
    source: item.source,
    title: fields.title,
    context: fields.context,
    requiredProfile: fields.requiredProfile,
    options: sanitizeDecisionOptions(item.options),
    ...(item.pending?.approval ? { pending: { approval: { kind: approvalRequestKind(item.pending.approval.kind) } } } : {}),
  });
};

const core: CoreParitySurface = {
  thread: coreThread,
  foldInboxSnapshot,
  projectInbox: (items) => items.filter((item) => item.status === "open" && item.kind !== "usage_limit").map(projectOpen),
  readHostStatusFlags,
  liveVisualMeta: parseLiveVisualFenceMeta,
};

describe("@goat2/client core parity scenarios", () => {
  for (const scenario of CORE_PARITY_SCENARIOS) {
    it(scenario.name, () => {
      expect(scenario.run(core)).toEqual(scenario.expected);
    });
  }

  it("reads a fence with no info string, or only spaces, as an untitled inline visual", () => {
    for (const meta of [undefined, null, "   "]) {
      expect(parseLiveVisualFenceMeta(meta)).toEqual(LIVE_VISUAL_META_CASES[0]?.[1]);
    }
  });
});
