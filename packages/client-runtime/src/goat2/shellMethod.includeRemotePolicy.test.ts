import { ORCHESTRATION_V2_WS_METHODS } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { Effect, Fiber, Queue, Stream } from "effect";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  createGoat2ShellCursorStore,
  notifyGoat2ShellIncludeRemotePolicyChanged,
  registerGoat2Methods,
  setGoat2ShellIncludeRemotePolicy,
  subscribeGoat2Shell,
} from "./shellMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const makeCard = (
  id: string,
  cardSeq: number,
  machine?: { readonly nodeId: string; readonly name: string },
): ThreadCard =>
  ({
    id,
    kind: "human",
    title: `Thread ${id}`,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "model" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { total: 0, running: 0, needsYou: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-21T00:00:00Z",
    epoch: "ep",
    appliedSeq: cardSeq,
    cardSeq,
    ...(machine ? { machine } : {}),
  }) as ThreadCard;

const hello = (environmentId: string) => ({
  type: "phone_hello" as const,
  hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
  environmentId,
  label: "Machine",
  phoneId: "abcdefghijklmnopqrstuvwxyz",
});

describe("subscribeGoat2Shell includeRemote policy & failover promotion", () => {
  afterEach(() => {
    setGoat2ShellIncludeRemotePolicy(null);
  });

  it("subscribes Home/Hub with includeRemote:true and direct peer with includeRemote:false, then promotes peer on failover", async () => {
    let activeHome = "env-hub";
    setGoat2ShellIncludeRemotePolicy((envId) => envId === activeHome);

    const makePeerHost = (envId: string) =>
      makeHostDouble({
        hello: hello(envId),
        subscriptions: {
          subscribe_cards: (frame) => {
            const includeRemote = (frame as { includeRemote?: boolean }).includeRemote === true;
            const local = makeCard(`${envId}-local`, 1);
            const remote = makeCard("remote-worker", 2, {
              nodeId: "node-remote",
              name: "Remote Box",
            });
            return [
              { type: "card_changed", card: local },
              ...(includeRemote ? [{ type: "card_changed", card: remote }] : []),
              {
                type: "cards_caught_up",
                cursor: { epoch: `${envId}-ep`, cardSeq: includeRemote ? 2 : 1 },
              },
            ] as never;
          },
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
        },
      });

    const hubHost = makePeerHost("env-hub");
    const peerHost = makePeerHost("env-peer");
    const cursorStore = createGoat2ShellCursorStore();

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const hubWire = yield* makeGoat2Wire(hubHost.socket);
          const peerWire = yield* makeGoat2Wire(peerHost.socket);

          // Hub subscribes via policy -> includeRemote: true (receives local + remote)
          const hubItems = yield* registerGoat2Methods()
            [ORCHESTRATION_V2_WS_METHODS.subscribeShell](hubWire, {})
            .pipe(Stream.take(2), Stream.runCollect);
          const hubCardSubs = hubHost.sent.filter((f) => f.type === "subscribe_cards");
          expect(hubCardSubs).toHaveLength(1);
          expect((hubCardSubs[0] as { includeRemote?: boolean }).includeRemote).toBe(true);
          const hubSnap = Array.from(hubItems).find((item) => item.kind === "snapshot");
          expect(hubSnap?.kind === "snapshot" && hubSnap.snapshot.threads.length).toBe(2);

          // Direct peer subscribes via policy -> includeRemote: false (no 2x fleet relay flood!)
          // Wire a persisted local-only baseline/cursor to prove failover promotion bypasses it.
          const staleLocalBaseline = {
            cursor: { epoch: "env-peer-ep", cardSeq: 1 },
            cards: [makeCard("env-peer-local", 1)],
          };
          const peerQueue = yield* Queue.unbounded<unknown>();
          const peerFiber = yield* subscribeGoat2Shell(
            peerWire,
            {},
            {
              cursorStore,
              includeRemote: "policy",
              cardUpdateBatchMs: 0,
              loadBaseline: () => staleLocalBaseline,
              loadCursor: () => staleLocalBaseline.cursor,
            },
          ).pipe(
            Stream.runForEach((item) => Queue.offer(peerQueue, item)),
            Effect.forkScoped,
          );

          const initialSnap = (yield* Queue.take(peerQueue)) as {
            kind: string;
            snapshot?: { threads: unknown[] };
          };
          yield* Queue.take(peerQueue); // synchronized
          const peerCardSubsBefore = peerHost.sent.filter((f) => f.type === "subscribe_cards");
          expect(peerCardSubsBefore).toHaveLength(1);
          expect((peerCardSubsBefore[0] as { includeRemote?: boolean }).includeRemote).toBe(false);
          expect(initialSnap.kind).toBe("snapshot");
          expect(initialSnap.snapshot?.threads).toHaveLength(1);

          // Hub fails over to env-peer -> policy promotes peer to includeRemote: true,
          // bypassing both in-memory and disk local-only baselines with after: null!
          activeHome = "env-peer";
          notifyGoat2ShellIncludeRemotePolicyChanged();

          const promotedSnap = (yield* Queue.take(peerQueue)) as {
            kind: string;
            snapshot?: { threads: unknown[] };
          };
          yield* Queue.take(peerQueue); // synchronized
          const peerCardSubsAfter = peerHost.sent.filter((f) => f.type === "subscribe_cards");
          expect(peerCardSubsAfter).toHaveLength(2);
          expect(peerCardSubsAfter[1]).toMatchObject({ includeRemote: true, after: null });
          expect(promotedSnap.kind).toBe("snapshot");
          expect(promotedSnap.snapshot?.threads).toHaveLength(2);

          // Hub fails back to env-hub -> policy demotes peer to includeRemote: false,
          // performing a clean local-only resync (after: null) and dropping remote cards!
          activeHome = "env-hub";
          notifyGoat2ShellIncludeRemotePolicyChanged();

          const demotedSnap = (yield* Queue.take(peerQueue)) as {
            kind: string;
            snapshot?: { threads: unknown[] };
          };
          yield* Queue.take(peerQueue); // synchronized
          const peerCardSubsDemoted = peerHost.sent.filter((f) => f.type === "subscribe_cards");
          expect(peerCardSubsDemoted).toHaveLength(3);
          expect(peerCardSubsDemoted[2]).toMatchObject({ includeRemote: false, after: null });
          expect(demotedSnap.kind).toBe("snapshot");
          expect(demotedSnap.snapshot?.threads).toHaveLength(1);

          yield* Fiber.interrupt(peerFiber);
        }),
      ),
    );
  });
});
