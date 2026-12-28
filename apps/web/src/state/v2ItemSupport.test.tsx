// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { Transport } from "../host/transport.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { TimelineProjectedItemsContext, TimelineThreadContext } from "../timeline/threadContext.ts";
import {
  makeProviderSession,
  resetProviderSessionCacheForTests,
  resolveProviderDriver,
  useV2ItemSupport,
} from "./v2ItemSupport.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(providerInstanceId: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id: `thr-${providerInstanceId || "empty"}`,
    kind: "user",
    sideChatOf: undefined,
    engine: {
      ...base.engine,
      providerInstanceId,
      cwd: "/repo/app",
      modelSelection: { instanceId: providerInstanceId || "codex", model: "test-model" },
    },
    ...overrides,
  } as ThreadCard;
}

describe("v2ItemSupport provider driver classification & memoization", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    resetProviderSessionCacheForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    resetProviderSessionCacheForTests();
  });

  it("uses the inspector environment when thread ids collide", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const local = makeCard("codex", { id: "same" });
    const remote = makeCard("cursor", { id: "same", machine });
    const cards = { same: local, [threadKey(remote.id, machine)]: remote };
    const transport: Transport = { state: "open", send() {}, close() {}, onState: () => () => {}, onFrame: () => () => {} };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards, bots: {} }), save() {} }, demo: null });
    let driver: string | undefined;
    function Probe() {
      driver = useV2ItemSupport({ environmentId: EnvironmentId.make("peer"), sourceThreadId: ThreadId.make("same"), sourceItemId: "item" }).providerSession?.driver;
      return null;
    }
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0], createElement(Probe))));
    expect(driver).toBe("cursor");
    client.close();
  });

  it("never reads a remote card for a local inspector whose local card is absent", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const remote = makeCard("cursor", { id: "same", machine });
    const cards = { [threadKey(remote.id, machine)]: remote };
    const transport: Transport = { state: "open", send() {}, close() {}, onState: () => () => {}, onFrame: () => () => {} };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards, bots: {} }), save() {} }, demo: null });
    let driver: string | undefined = "unset";
    function Probe() {
      driver = useV2ItemSupport({ environmentId: GOAT2_ENVIRONMENT_ID, sourceThreadId: ThreadId.make("same"), sourceItemId: "item" }).providerSession?.driver;
      return null;
    }
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0], createElement(Probe))));
    // No local card: the inspector keeps its no-card default and never shows the remote card's provider.
    expect(driver).not.toBe("cursor");
    client.close();
  });

  it("classifies Antigravity, Grok, Cursor, Pi, OpenCode, Muse, ClaudeAgent, Codex, and custom slugs accurately", () => {
    const cases: ReadonlyArray<readonly [string, string]> = [
      ["antigravity", "antigravity"],
      ["antigravity-pro", "antigravity"],
      ["grok", "grok"],
      ["grok_fast", "grok"],
      ["cursor", "cursor"],
      ["cursor-agent", "cursor"],
      ["pi", "pi"],
      ["pi-local", "pi"],
      ["opencode", "opencode"],
      ["opencode-main", "opencode"],
      ["muse", "muse"],
      ["omo", "omo"],
      ["claudeAgent", "claudeAgent"],
      ["claude-work", "claudeAgent"],
      ["codex", "codex"],
      ["codex-1", "codex"],
      ["aside", "aside"],
      ["aside-work", "aside"],
      ["fx", "fx"],
      ["fx-2", "fx"],
      ["acpRegistry_kimi", "acpRegistry"],
      ["claude-cloud-1", "claudeCloud"],
      ["devinCloud", "devinCloud"],
      ["devin-work", "devinCloud"],
      ["customEngine_v2", "customEngine_v2"],
    ];

    for (const [instanceId, expectedDriver] of cases) {
      const card = makeCard(instanceId);
      expect(resolveProviderDriver(card), instanceId).toBe(expectedDriver);
      const session = (makeProviderSession as unknown as (card: ThreadCard, flag: boolean) => ReturnType<typeof makeProviderSession>)(card, true);
      expect(session.driver, instanceId).toBe(expectedDriver);
      expect(session.providerInstanceId, instanceId).toBe(instanceId);
    }

    // Prefer explicit card.engineRef.driver (string or ACP object) over providerInstanceId prefix heuristics,
    // and ensure makeProviderSession cache refreshes when engineRef.driver arrives.
    const beforeRefCard = makeCard("custom-alias-1");
    expect(makeProviderSession(beforeRefCard, true, false).driver).toBe("custom-alias-1");
    const explicitDriverCard = makeCard("custom-alias-1", {
      engineRef: { driver: "aside", externalId: "ext-1" } as unknown as ThreadCard["engineRef"],
    });
    expect(resolveProviderDriver(explicitDriverCard)).toBe("aside");
    expect(makeProviderSession(explicitDriverCard, true, false).driver).toBe("aside");
    const acpObjDriverCard = makeCard("custom-alias-1", {
      engineRef: { driver: { acpRegistry: { agentId: "kimi" } }, externalId: "ext-2" } as unknown as ThreadCard["engineRef"],
    });
    expect(resolveProviderDriver(acpObjDriverCard)).toBe("acpRegistry");
    expect(makeProviderSession(acpObjDriverCard, true, false).driver).toBe("acpRegistry");

    // Only missing or invalid slug values fall back to "codex".
    expect(resolveProviderDriver(null)).toBe("codex");
    expect(resolveProviderDriver(makeCard(""))).toBe("codex");
    expect(resolveProviderDriver(makeCard("123 invalid!"))).toBe("codex");
  });

  it("memoizes makeProviderSession so streaming ticks never allocate fresh providerSession objects", async () => {
    const world = demoWorld();
    const card = makeCard("antigravity-main");
    world.threads[card.id] = { card, lines: [] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });

    const seenSessions: Array<unknown> = [];
    const projectedItems = new Map();

    function Harness({ tick }: { readonly tick: number }) {
      const support = useV2ItemSupport({
        environmentId: GOAT2_ENVIRONMENT_ID,
        sourceThreadId: ThreadId.make(card.id),
        sourceItemId: "item-1",
      });
      seenSessions.push(support.providerSession);
      return createElement("div", { "data-tick": String(tick) });
    }

    const renderTick = (tick: number) =>
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(TimelineThreadContext.Provider, {
          value: card.id,
          children: createElement(TimelineProjectedItemsContext.Provider, {
            value: projectedItems,
            children: createElement(Harness, { tick }),
          }),
        }),
      });

    await act(async () => {
      root.render(renderTick(1));
      await new Promise((r) => setTimeout(r, 25));
    });
    const sessionAfterConnect = seenSessions.at(-1) as { driver: string } | null;
    expect(sessionAfterConnect).not.toBeNull();
    expect(sessionAfterConnect?.driver).toBe("antigravity");

    // Re-render across streaming ticks -> identical object reference.
    await act(async () => {
      root.render(renderTick(2));
    });
    await act(async () => {
      root.render(renderTick(3));
    });
    const latestSession = seenSessions.at(-1);
    expect(latestSession).toBe(sessionAfterConnect);
  });
});
