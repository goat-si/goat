// Part 3 closing gate: the phone runs the shared core scenarios (@goat2/client/testing/coreParity) through its own
// production folds: the goat2 thread projection its thread screens read (client-runtime goat2/threadProjection.ts)
// with the accepted-key tracker its composer asks (@goat2/client/thread-confirmation), the decision projection its
// inbox and badge read (client-runtime goat2/decisionMethod.ts) and the live visual splitter of its Markdown
// (features/threads/liveVisualBlocks.ts). The web runs the same list in apps/web/src/v1/seam/goat2/coreParity.test.ts.
import * as client from "@goat2/client";
import {
  CORE_PARITY_SCENARIOS,
  parityInboxRow,
  parityToolOutputText,
  type CoreParitySurface,
  type CoreParityThread,
} from "@goat2/client/testing/coreParity";
import { goat2ThreadConfirmations, hasGoat2ConfirmedClientRequestId } from "@goat2/client/thread-confirmation";
import { describe, expect, it } from "vite-plus/test";

import { projectGoat2DecisionItem } from "../../../../packages/v1/client-runtime/src/goat2/decisionMethod.ts";
import {
  applyThreadCaughtUp,
  applyThreadEvent,
  applyThreadEvents,
  applyThreadReset,
  applyTextAppend,
  emptyThreadState,
  projectGoat2Thread,
  type Goat2ThreadState,
} from "../../../../packages/v1/client-runtime/src/goat2/threadProjection.ts";
import { splitLiveVisualBlocks } from "../features/threads/liveVisualBlocks.ts";

const ENVIRONMENT = "env-parity";
type HostFrame = Parameters<CoreParityThread["apply"]>[0];

function phoneThread(threadId: string): CoreParityThread {
  goat2ThreadConfirmations.clearForTests();
  let state: Goat2ThreadState = emptyThreadState(threadId);
  let projection = projectGoat2Thread(state, { environmentId: ENVIRONMENT });
  const fold = (frame: HostFrame): { state: Goat2ThreadState; resync: boolean } => {
    switch (frame.type) {
      case "thread_event":
        return { state: applyThreadEvent(state, frame), resync: false };
      case "thread_event_batch":
        return { state: applyThreadEvents(state, frame.threadId, frame.lines), resync: false };
      case "thread_caught_up":
        return { state: applyThreadCaughtUp(state, frame), resync: false };
      case "thread_reset":
        return { state: applyThreadReset(state, frame), resync: false };
      case "text_append": {
        const appended = applyTextAppend(state, frame);
        return { state: appended.state, resync: appended.needsResync };
      }
      default:
        throw new Error("The phone parity adapter has no fold for " + frame.type);
    }
  };
  return {
    // The phone keeps its thread state across a resubscribe and asks from its cursor.
    subscribe() {},
    apply(frame) {
      const next = fold(frame);
      if (next.state !== state) {
        state = next.state;
        // Every changed state is projected for the screens, which records the accepted keys.
        projection = projectGoat2Thread(state, { environmentId: ENVIRONMENT });
      }
      return { resync: next.resync };
    },
    view: () => ({
      seqs: state.lines.map((line) => line.seq),
      streaming: { ...state.streaming },
      toolOutput: parityToolOutputText(state.toolOutput),
    }),
    confirmed: (clientRequestId) =>
      hasGoat2ConfirmedClientRequestId({ environmentId: ENVIRONMENT, threadId, projection, clientRequestId }),
  };
}

const phone: CoreParitySurface = {
  thread: phoneThread,
  foldInboxSnapshot: client.foldInboxSnapshot,
  // decisionMethod.ts lists open items only (projectOpenDecisions) and projects each with projectGoat2DecisionItem.
  projectInbox: (items) =>
    items
      .filter((item) => item.status === "open")
      .flatMap((item) => {
        const projected = projectGoat2DecisionItem(item, ENVIRONMENT);
        return projected === null ? [] : [parityInboxRow(projected)];
      }),
  readHostStatusFlags: client.readHostStatusFlags,
  liveVisualMeta(meta) {
    const segment = splitLiveVisualBlocks("```live-html " + meta + "\n<p>x</p>\n```\n").find((part) => part.kind === "live-html");
    if (segment?.kind !== "live-html") throw new Error("No live-html block for meta " + JSON.stringify(meta));
    return { mode: segment.mode, compact: segment.compact === true, title: segment.title ?? null };
  },
};

describe("phone core parity (shared with the web)", () => {
  for (const scenario of CORE_PARITY_SCENARIOS) {
    it(scenario.name, () => {
      expect(scenario.run(phone)).toEqual(scenario.expected);
    });
  }
});
