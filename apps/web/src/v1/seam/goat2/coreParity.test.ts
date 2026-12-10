// Part 3 closing gate: the web runs the shared core scenarios (@goat2/client/testing/coreParity) through its own
// production folds: the host store HostClient applies (apps/web/src/host/store.ts), its outbox (host/outbox.ts) with
// the accepted-key rule of HostClient's frame handler, the inbox feed the decision list and badge read
// (./inbox/feed.ts) and the live-html fence reader of ChatMarkdown (../components/chat/liveVisualShell.ts). The phone
// runs the same list in apps/mobile/src/lib/coreParity.test.ts.
import * as client from "@goat2/client";
import {
  CORE_PARITY_SCENARIOS,
  parityInboxRow,
  parityToolOutputText,
  type CoreParitySurface,
  type CoreParityThread,
} from "@goat2/client/testing/coreParity";
import { describe, expect, it } from "vitest";

import { Outbox, memoryStorage } from "../../../host/outbox.ts";
import { apply, emptyState, emptyThread, type HostState } from "../../../host/store.ts";
import { parseLiveHtmlFenceMeta } from "../components/chat/liveVisualShell.ts";
import { goat2InboxFeed } from "./inbox/feed.ts";

function webThread(threadId: string): CoreParityThread {
  let state: HostState = emptyState();
  const ids = ["c-1", "c-other"];
  let made = 0;
  const outbox = new Outbox(memoryStorage(), () => ids[made++] ?? "req-" + made, () => "2026-12-10T00:00:00.000Z");
  outbox.add({ threadId }, "Say hello", "followup");
  outbox.add({ threadId }, "Also this", "followup");
  outbox.flush((target) => target.threadId ?? null, () => {});
  return {
    subscribe(subId) {
      // A second subscribe follows a dropped socket (HostClient onState): what was sending is unconfirmed now.
      if (state.threads[threadId]) outbox.onDisconnect();
      state = { ...state, threads: client.freshThreadSubscriptions(state.threads, [threadId], (id) => emptyThread(id, null), () => subId) };
    },
    apply(frame) {
      const result = apply(state, frame);
      state = result.state;
      // HostClient's frame handler (@goat2/client hostClient/frames.ts): a key the host accepted leaves the outbox.
      if (frame.type === "thread_event" && frame.line.type === "input.accepted") outbox.onAccepted(new Set([frame.line.clientRequestId]));
      if (frame.type === "thread_event_batch") {
        const accepted = client.collectAcceptedClientRequestIds(frame.lines, { includeEmpty: true });
        if (accepted.size > 0) outbox.onAccepted(accepted);
      }
      return { resync: result.outgoing.some((out) => out.type === "resync_item") };
    },
    view() {
      const view = state.threads[threadId];
      return {
        seqs: view?.lines.map((line) => line.seq) ?? [],
        streaming: { ...view?.streaming },
        toolOutput: parityToolOutputText(state.toolOutput[threadId]),
      };
    },
    confirmed: (clientRequestId) => !outbox.list().some((entry) => entry.clientRequestId === clientRequestId),
  };
}

const web: CoreParitySurface = {
  thread: webThread,
  foldInboxSnapshot: client.foldInboxSnapshot,
  projectInbox: (items) =>
    goat2InboxFeed({ connected: true, waiting: [], cards: {}, threads: {}, inbox: { loaded: true, items }, localNodeId: null }).items.map((item) =>
      parityInboxRow(item),
    ),
  readHostStatusFlags: client.readHostStatusFlags,
  liveVisualMeta: (meta) => parseLiveHtmlFenceMeta(meta),
};

describe("web core parity (shared with the phone)", () => {
  it("folds host frames with the @goat2/client store the HostClient runs", () => {
    expect(apply).toBe(client.apply);
    expect(emptyThread).toBe(client.emptyThread);
  });

  for (const scenario of CORE_PARITY_SCENARIOS) {
    it(scenario.name, () => {
      expect(scenario.run(web)).toEqual(scenario.expected);
    });
  }
});
