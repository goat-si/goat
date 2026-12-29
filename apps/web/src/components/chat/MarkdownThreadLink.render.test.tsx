// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { HostSnapshot } from "@goat2/client";
import { act, Profiler } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { blankCard } from "../../host/fakeHost.ts";
import type { ThreadCard } from "../../host/wire.ts";
import { MarkdownThreadLink } from "./MarkdownThreadLink.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("~/npm-shims/tanstack-react-router.tsx", () => ({
  useNavigate: () => vi.fn(),
}));
vi.mock("../../state/entities.ts", () => ({
  useThreadShell: () => null,
}));
vi.mock("../../host/botIdentity.ts", () => ({
  useBotOfThread: () => null,
}));

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
});

describe("MarkdownThreadLink performance invariants", () => {
  it("does not re-render MarkdownConversationLink when unrelated cards update and shares one WeakMap index across many links", () => {
    const cardMap: Record<string, ThreadCard> = {};
    for (let i = 0; i < 100; i += 1) {
      cardMap[`t-${i}`] = blankCard(`t-${i}`, "user", `Thread ${i}`, "2026-12-01", {
        botId: null,
        parent: null,
        model: "m",
        cwd: "/w",
      });
    }
    const targetId = "11111111-1111-4111-8111-111111111111";
    cardMap[targetId] = blankCard(targetId, "user", "Target Conversation", "2026-12-01", {
      botId: null,
      parent: null,
      model: "m",
      cwd: "/w",
    });

    let snapshot = {
      connection: "open",
      fromCache: false,
      outbox: [],
      state: { threads: {}, cards: cardMap, bots: {} },
    } as unknown as HostSnapshot;
    const cardListeners = new Set<() => void>();
    const client = {
      getSnapshot: () => snapshot,
      setDocumentHidden: () => {},
      subscribe: () => () => {},
      subscribeCards: (fn: () => void) => {
        cardListeners.add(fn);
        return () => cardListeners.delete(fn);
      },
    } as unknown as HostClient;

    let conversationRenders = 0;
    const container = document.createElement("div");
    document.body.append(container);
    const root: Root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <Profiler
            id="conv-link"
            onRender={() => {
              conversationRenders += 1;
            }}
          >
            <MarkdownThreadLink
              environmentId={EnvironmentId.make("local")}
              threadId={ThreadId.make(`conversation://${targetId}`)}
              label=""
              markdown={`[link](conversation://${targetId})`}
            />
          </Profiler>
          {Array.from({ length: 15 }, (_, idx) => (
            <MarkdownThreadLink
              key={idx}
              environmentId={EnvironmentId.make("local")}
              threadId={ThreadId.make(`missing-thread-${idx}`)}
              label={`Thread ${idx}`}
              markdown={`[Thread ${idx}](goat-thread://v1/missing-thread-${idx})`}
            />
          ))}
        </HostProvider>,
      );
    });

    expect(conversationRenders).toBe(1);
    expect(container.textContent).toContain("Target Conversation");

    // Update an unrelated card behind an ownKeys-tracking Proxy; all 15 standard links + 1 conversation link
    // must share a single index build for the new cards map, and MarkdownConversationLink must render 0 extra times.
    let ownKeysCount = 0;
    const nextCards = new Proxy(
      { ...cardMap, "t-42": { ...cardMap["t-42"]!, title: "Updated Unrelated" } },
      {
        ownKeys(target) {
          ownKeysCount += 1;
          return Reflect.ownKeys(target);
        },
      },
    );
    snapshot = { ...snapshot, state: { ...snapshot.state, cards: nextCards } };
    act(() => {
      for (const listener of cardListeners) listener();
    });

    expect(conversationRenders).toBe(1);
    // At most 1 enumeration for the standard-link WeakMap index (conversation link hit direct Object.hasOwn!).
    expect(ownKeysCount).toBeLessThanOrEqual(1);
  });
});
