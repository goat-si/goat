// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetUsageFeed } from "@goat2/client";
import type { BotProfile, FleetMachineUsage, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { BotChat } from "../app/BotChat.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { BotRowData } from "../host/store.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort } from "../providers/hostProviderPort.ts";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: { data: readonly unknown[]; renderItem: (info: { item: unknown; index: number }) => React.ReactNode }) => (
    <div>{props.data.map((item, index) => <div key={index}>{props.renderItem({ item, index })}</div>)}</div>
  ),
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  uploadHttpBase: string | null = null;
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() {}
}

const origMatchMedia = window.matchMedia;
const origRAF = globalThis.requestAnimationFrame;
const origRO = globalThis.ResizeObserver;
let cleanup: (() => void) | null = null;

beforeEach(() => {
  window.localStorage.clear();
  window.matchMedia = vi.fn((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(() => false),
  })) as unknown as typeof window.matchMedia;
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => { cb(0); return 1; }) as typeof requestAnimationFrame;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  window.matchMedia = origMatchMedia;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.ResizeObserver = origRO;
});

function exhaustedPrimaryEntries(): ServerProviderEntry[] {
  const base = demoProviderEntries("2026-12-13T12:00:00.000Z");
  const primaryCodex = base.find((e) => e.instanceId === "codex")!;
  const secondaryCodex: ServerProviderEntry = {
    ...primaryCodex,
    instanceId: "codex-work",
    displayName: "Codex Work",
    usage: {
      providerInstanceId: "codex-work",
      checkedAt: "2026-12-13T12:00:00.000Z",
      windows: [{ id: "5h", kind: "session", label: "5-hour", usedPercent: 10, resetsAt: "2026-12-13T17:00:00.000Z" }],
    },
  };
  return [
    ...base.map((entry) =>
      entry.instanceId === "codex"
        ? {
            ...entry,
            usage: {
              providerInstanceId: "codex",
              checkedAt: "2026-12-13T12:00:00.000Z",
              windows: [{ id: "5h", kind: "session" as const, label: "5-hour", usedPercent: 100, exhausted: true, resetsAt: "2026-12-13T17:00:00.000Z" }],
            },
          }
        : entry,
    ),
    secondaryCodex,
  ];
}

function mountBot(input: {
  readonly bot: BotRowData;
  readonly botProfiles?: readonly BotProfile[];
  readonly fleetFeed?: FleetUsageFeed;
}) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  if (input.fleetFeed) {
    const feed = input.fleetFeed;
    client.watchFleetUsage = (cb: (f: FleetUsageFeed) => void) => {
      cb(feed);
      return () => {};
    };
  }
  const port = hostProviderPort(client);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => {
    act(() => root.unmount());
    port.dispose();
    client.close();
    host.remove();
  };
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date("2026-12-13T12:00:00.000Z"), desktop: false, build: null }}>
        <ProvidersProvider port={port}>
          <BotChat bot={input.bot} onOpenTask={vi.fn()} />
        </ProvidersProvider>
      </HostProvider>,
    );
  });
  act(() => {
    const providersSub = transport.sent.find((f) => f.type === "subscribe_providers");
    if (providersSub && providersSub.type === "subscribe_providers") {
      transport.emit({ type: "providers", subId: providersSub.subId, providers: exhaustedPrimaryEntries() });
    }
    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
    if (cardsSub && cardsSub.type === "subscribe_cards" && input.botProfiles) {
      for (const profile of input.botProfiles) {
        transport.emit({ type: "bot_changed", subId: cardsSub.subId, bot: profile } as unknown as HostFrame);
      }
    }
  });
  return { host };
}

describe("BotChat multi-account & remote usage isolation", () => {
  it("uses the bot profile's defaultModelSelection before DEFAULT_SELECTION so an unstarted secondary-account bot never leaks primary quota", () => {
    const botProfile = {
      botId: "bot-work",
      name: "Work Bot",
      purpose: "Work",
      role: "custom",
      face: { shape: "squircle", color: "cobalt" },
      defaultModelSelection: { instanceId: "codex-work", model: "gpt-6.1-sol" },
      createdAt: "2026-12-13T00:00:00.000Z",
      updatedAt: "2026-12-13T00:00:00.000Z",
    } as unknown as BotProfile;
    const bot: BotRowData = {
      botId: "bot-work",
      name: "Work Bot",
      purpose: "Work",
      role: "member",
      face: { shape: "squircle", color: "cobalt", goat: false },
      threadId: null,
      card: null,
      state: "idle",
      line: "",
      updatedAt: "2026-12-13T12:00:00.000Z",
    };

    const { host } = mountBot({ bot, botProfiles: [botProfile] });
    expect(host.querySelector("[data-composer-usage-chip]")).toBeNull();
    expect(host.textContent).not.toContain("Usage limit reached");
  });

  it("never leaks local primary exhausted quota onto a remote bot", () => {
    const remoteMachine = { nodeId: "node-studio", name: "Mac Studio" };
    const remoteCard = {
      id: "t-remote-bot",
      kind: "bot",
      title: "Studio Bot",
      projectId: null,
      botId: "bot-remote",
      parent: null,
      machine: remoteMachine,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
        runtimeMode: "full-access",
        cwd: "/tmp/remote",
      },
      engineRef: { driver: "codex", id: "sess-1" },
      status: "idle",
      needsYou: null,
      latestAnswerExcerpt: "Ready.",
      latestRunCompletedAt: "2026-12-13T11:59:00.000Z",
      children: { running: 0, total: 0 },
      followUpMode: "steer",
      archivedAt: null,
      updatedAt: "2026-12-13T12:00:00.000Z",
      epoch: "e1",
      appliedSeq: 1,
      cardSeq: 1,
    } as unknown as ThreadCard;
    const remoteHealthyRow: FleetMachineUsage = {
      machine: remoteMachine,
      state: "online",
      lastSeenAt: "2026-12-13T12:00:00.000Z",
      providers: [
        {
          instanceId: "codex",
          driver: "codex",
          usage: {
            providerInstanceId: "codex",
            checkedAt: "2026-12-13T12:00:00.000Z",
            windows: [{ id: "5h", kind: "session", label: "5-hour", usedPercent: 15, resetsAt: "2026-12-13T17:00:00.000Z" }],
          },
        },
      ],
    };
    const bot: BotRowData = {
      botId: "bot-remote",
      name: "Studio Bot",
      purpose: "Remote",
      role: "member",
      face: { shape: "squircle", color: "cobalt", goat: false },
      threadId: "t-remote-bot",
      card: remoteCard,
      state: "idle",
      line: "Ready.",
      updatedAt: "2026-12-13T12:00:00.000Z",
    };

    const { host } = mountBot({
      bot,
      fleetFeed: { supported: true, live: true, machines: [remoteHealthyRow], refusal: null },
    });
    expect(host.querySelector("[data-composer-usage-chip]")).toBeNull();
    expect(host.textContent).not.toContain("Usage limit reached");
  });
});
