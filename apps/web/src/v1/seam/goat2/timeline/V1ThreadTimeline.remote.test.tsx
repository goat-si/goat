// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId } from "@goat/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

interface CapturedTimelineProps {
  readonly activeThreadEnvironmentId: EnvironmentId;
  readonly markdownCwd: string | undefined;
  readonly workspaceRoot: string | undefined;
}

const capturedProps: CapturedTimelineProps[] = [];

vi.mock("../../../components/chat/MessagesTimeline.tsx", () => ({
  MessagesTimeline: (props: CapturedTimelineProps) => {
    capturedProps.push({
      activeThreadEnvironmentId: props.activeThreadEnvironmentId,
      markdownCwd: props.markdownCwd,
      workspaceRoot: props.workspaceRoot,
    });
    return createElement("div", { "data-testid": "mock-timeline" });
  },
}));

import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

function makeCard(id: string, machine: ThreadCard["machine"]): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    kind: "user",
    machine,
    sideChatOf: undefined,
  };
}

let cleanup: (() => void) | null = null;

beforeEach(() => {
  capturedProps.length = 0;
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

async function mountWithCard(card: ThreadCard, cwd: string) {
  const world = demoWorld();
  world.threads[card.id] = { card, lines: [] };
  const fake = new FakeHost(world, { connect: "open" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(V1ThreadTimeline, {
          threadId: card.id,
          lines: [],
          streaming: {},
          cwd,
          onOpenThread: () => {},
        }),
      }),
    );
    await new Promise((r) => setTimeout(r, 20));
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
}

describe("V1ThreadTimeline remote environment & workspaceRoot", () => {
  it("passes remote activeThreadEnvironmentId and undefined markdownCwd/workspaceRoot for remote threads", async () => {
    const remoteCard = makeCard("t-remote-env", { nodeId: "node-remote-42", name: "build-box" });
    await mountWithCard(remoteCard, "/remote/repo");

    const latest = capturedProps.at(-1);
    expect(latest).toBeDefined();
    expect(latest?.activeThreadEnvironmentId).toBe(EnvironmentId.make("node-remote-42"));
    expect(latest?.markdownCwd).toBeUndefined();
    expect(latest?.workspaceRoot).toBeUndefined();
  });

  it("passes GOAT2_ENVIRONMENT_ID and cwd for local threads", async () => {
    const localCard = makeCard("t-local-env", null);
    await mountWithCard(localCard, "/local/repo");

    const latest = capturedProps.at(-1);
    expect(latest).toBeDefined();
    expect(latest?.activeThreadEnvironmentId).toBe(GOAT2_ENVIRONMENT_ID);
    expect(latest?.markdownCwd).toBe("/local/repo");
    expect(latest?.workspaceRoot).toBe("/local/repo");
  });
});
