import {
  createEnvironmentThreadDetailAtoms,
  EMPTY_ENVIRONMENT_THREAD_STATE,
  type EnvironmentThreadState,
} from "@goat2/client-runtime/state/threads";
import {
  EnvironmentId,
  MessageId,
  type OrchestrationV2ThreadProjection,
  ProjectId,
  RunId,
  ThreadId,
  TurnItemId,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { describe, expect, it } from "vite-plus/test";

import { EMPTY_THREAD_DETAIL_META, selectThreadDetailMeta } from "./thread-detail-meta";

function makeStreamingProjection(
  threadId: ThreadId,
  runId: RunId,
  itemId: TurnItemId,
  messageId: MessageId,
  text: string,
  updatedAt: string,
): OrchestrationV2ThreadProjection {
  const item = {
    id: itemId,
    threadId,
    runId,
    attemptId: null,
    providerTurnId: null,
    ordinal: 1,
    type: "assistant_message" as const,
    status: "running" as const,
    createdAt: "2026-12-06T00:01:00.000Z",
    updatedAt,
    messageId,
    text,
    streaming: true,
    attachments: [],
  };
  return {
    thread: {
      id: threadId,
      projectId: ProjectId.make("proj-1"),
      title: "Streaming thread",
      createdAt: "2026-12-06T00:00:00.000Z",
      updatedAt,
      archivedAt: null,
      deletedAt: null,
      lastVisitedAt: null,
      worktreePath: null,
      branch: null,
      runtimeMode: "full-access",
      interactionMode: "default",
      modelSelection: null,
      lineage: {
        rootThreadId: threadId,
        parentThreadId: null,
        relationshipToParent: null,
      },
      source: { kind: "user" },
      pinned: false,
      snoozedUntil: null,
    },
    runs: [],
    attempts: [],
    nodes: [],
    messages: [
      {
        id: messageId,
        threadId,
        runId,
        role: "assistant",
        text,
        streaming: true,
        createdAt: "2026-12-06T00:01:00.000Z",
        updatedAt,
        attachments: [],
      },
    ],
    turnItems: [item],
    visibleTurnItems: [
      {
        position: 1,
        visibility: "local",
        sourceThreadId: threadId,
        sourceItemId: itemId,
        item,
      },
    ],
    checkpoints: [],
    runtimeRequests: [],
    subagents: [],
    providerThreads: [],
    providerSessions: [],
    providerTurns: [],
    updatedAt,
  } as unknown as OrchestrationV2ThreadProjection;
}

describe("selectThreadDetailMeta", () => {
  it("keeps object identity across streamed data updates while status, error, and history hold", () => {
    const firstState: EnvironmentThreadState = {
      ...EMPTY_ENVIRONMENT_THREAD_STATE,
      status: "live",
      data: Option.some({ updatedAt: "2026-12-06T00:00:01.000Z" } as never),
    };
    const nextState: EnvironmentThreadState = {
      ...firstState,
      sequence: firstState.sequence + 1,
      data: Option.some({ updatedAt: "2026-12-06T00:00:02.000Z" } as never),
    };

    const firstMeta = selectThreadDetailMeta(firstState, EMPTY_THREAD_DETAIL_META);
    const nextMeta = selectThreadDetailMeta(nextState, firstMeta);

    expect(firstMeta.hasDetail).toBe(true);
    expect(firstMeta.cacheRead).toBe(true);
    expect(nextMeta).toBe(firstMeta);
  });

  it("distinguishes an offline cache miss from the unhydrated EMPTY_ENVIRONMENT_THREAD_STATE sentinel", () => {
    const emptyMeta = selectThreadDetailMeta(
      EMPTY_ENVIRONMENT_THREAD_STATE,
      EMPTY_THREAD_DETAIL_META,
    );
    expect(emptyMeta.cacheRead).toBe(false);

    const cacheMissState: EnvironmentThreadState = { ...EMPTY_ENVIRONMENT_THREAD_STATE };
    const missMeta = selectThreadDetailMeta(cacheMissState, emptyMeta);
    expect(missMeta.cacheRead).toBe(true);
    expect(missMeta).not.toBe(emptyMeta);
  });

  it("holds detail meta, quietThreadAtom, and timelineVisibleTurnItemsAtom steady across 20 streamed assistant chunks while assistantMessageTextAtom updates live", () => {
    const envId = EnvironmentId.make("env-stream");
    const threadId = ThreadId.make("thr-stream");
    const ref = { environmentId: envId, threadId };
    const runId = RunId.make("run-stream-iso");
    const itemId = TurnItemId.make("item-stream-iso");
    const messageId = MessageId.make("msg-stream-iso");

    const stateAtom = Atom.make(AsyncResult.success(EMPTY_ENVIRONMENT_THREAD_STATE));
    const details = createEnvironmentThreadDetailAtoms(() => stateAtom);
    const registry = AtomRegistry.make();

    try {
      const initialProjection = makeStreamingProjection(
        threadId,
        runId,
        itemId,
        messageId,
        "Chunk 0",
        "2026-12-06T00:01:00.000Z",
      );

      let currentState: EnvironmentThreadState = {
        ...EMPTY_ENVIRONMENT_THREAD_STATE,
        status: "live",
        sequence: 1000,
        data: Option.some(initialProjection),
      };
      registry.set(stateAtom, AsyncResult.success(currentState));

      let currentMeta = selectThreadDetailMeta(currentState, EMPTY_THREAD_DETAIL_META);
      let metaUpdates = 0;
      let quietThreadUpdates = 0;
      let timelineItemsUpdates = 0;
      let leafTextUpdates = 0;
      let latestLeafText: string | null = null;

      const unsubQuiet = registry.subscribe(details.quietThreadAtom(ref), () => {
        quietThreadUpdates += 1;
      });
      const unsubTimeline = registry.subscribe(details.timelineVisibleTurnItemsAtom(ref), () => {
        timelineItemsUpdates += 1;
      });
      const unsubLeaf = registry.subscribe(
        details.assistantMessageTextAtom(ref, threadId, itemId),
        (text) => {
          leafTextUpdates += 1;
          latestLeafText = text;
        },
      );

      let projection = initialProjection;
      for (let i = 1; i <= 20; i += 1) {
        const nextText = `Chunk 0..${i}`;
        const ts = DateTime.makeUnsafe(`2026-12-06T00:01:${String(i).padStart(2, "0")}.000Z`);
        const nextItem = {
          ...projection.turnItems[0]!,
          text: nextText,
          updatedAt: ts,
        };
        const nextMessage = {
          ...projection.messages[0]!,
          text: nextText,
          updatedAt: ts,
        };
        projection = {
          ...projection,
          thread: { ...projection.thread, updatedAt: ts },
          messages: [nextMessage],
          turnItems: [nextItem],
          visibleTurnItems: [
            {
              ...projection.visibleTurnItems[0]!,
              item: nextItem,
            },
          ],
          updatedAt: ts,
        };
        currentState = {
          ...currentState,
          sequence: 1000 + i,
          data: Option.some(projection),
        };
        const nextMeta = selectThreadDetailMeta(currentState, currentMeta);
        if (nextMeta !== currentMeta) {
          metaUpdates += 1;
          currentMeta = nextMeta;
        }
        registry.set(stateAtom, AsyncResult.success(currentState));
      }

      unsubQuiet();
      unsubTimeline();
      unsubLeaf();

      expect(metaUpdates).toBe(0);
      expect(quietThreadUpdates).toBe(0);
      expect(timelineItemsUpdates).toBe(0);
      expect(leafTextUpdates).toBe(20);
      expect(latestLeafText).toBe("Chunk 0..20");
    } finally {
      registry.dispose();
    }
  });
});
