// @vitest-environment jsdom
// Managed Slack/channel settings refresh while transitional (`connecting`/`reconnecting`) and stop
// once settled, without letting a stale load overwrite a newer mutation (#5818).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChannelConnectionConfig } from "@goat2/client/bot-channels";
import {
  type BotChannelHostPort,
  type BotChannelHostState,
  type UseBotChannelsHostResult,
  useBotChannelsHost,
} from "./botChannelHostAdapter.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function managedSlack(status: ChannelConnectionConfig["status"]): ChannelConnectionConfig {
  return {
    platform: "slack",
    connectionId: "slack-managed-1",
    mode: "managed",
    enabled: true,
    status,
    workspaceId: "T3333333333",
    botUserId: "U3333333333",
    authMode: "linked",
    unlinkedRuntimeModeCeiling: "read-only",
    scope: "all",
    allowedScopeIds: [],
    botBindings: [],
    hasAppToken: false,
    hasBotToken: true,
    hasSigningSecret: false,
    hasUserToken: false,
    toolOptIns: { searchMessages: false, readThreadHistory: false, listChannels: false },
    linkedUserCount: 0,
    lastError: null,
    lastDeliveryError: null,
  } as unknown as ChannelConnectionConfig;
}

function makePort(load: () => Promise<BotChannelHostState>): BotChannelHostPort {
  return {
    load,
    configureByob: vi.fn(),
    startOAuth: vi.fn(),
    completeOAuth: vi.fn(),
    setEnabled: vi.fn(),
    reconnect: vi.fn(),
    remove: vi.fn(),
    updatePolicy: vi.fn(),
    updateToolOptIns: vi.fn(),
    testPing: vi.fn(),
    listScopes: vi.fn(),
    issueLinkCode: vi.fn(),
    listLinkCodes: vi.fn(),
    revokeLinkCode: vi.fn(),
    listLinkedUsers: vi.fn(),
    unlinkUser: vi.fn(),
  } as unknown as BotChannelHostPort;
}

describe("useBotChannelsHost (#5818)", () => {
  let hostEl: HTMLDivElement;

  beforeEach(() => {
    vi.useFakeTimers();
    hostEl = document.createElement("div");
    document.body.appendChild(hostEl);
  });

  afterEach(() => {
    vi.useRealTimers();
    hostEl.remove();
  });

  it("polls while reconnecting and stops once settled to connected", async () => {
    let calls = 0;
    const load = vi.fn(async (): Promise<BotChannelHostState> => {
      calls += 1;
      return {
        kind: "ready",
        connections: [managedSlack(calls === 1 ? "reconnecting" : "connected")],
      };
    });
    const port = makePort(load);
    const latest: { current: UseBotChannelsHostResult | null } = { current: null };
    function Harness() {
      latest.current = useBotChannelsHost(port);
      return null;
    }

    const root = createRoot(hostEl);
    await act(async () => {
      root.render(<Harness />);
    });
    expect(load).toHaveBeenCalledTimes(1);
    expect(latest.current?.state).toMatchObject({
      kind: "ready",
      connections: [{ status: "reconnecting" }],
    });

    // Advance one transitional interval -> reloads and observes `connected`.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(load).toHaveBeenCalledTimes(2);
    expect(latest.current?.state).toMatchObject({
      kind: "ready",
      connections: [{ status: "connected" }],
    });

    // Advance well past several intervals -> polling MUST have stopped.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(load).toHaveBeenCalledTimes(2);

    await act(async () => {
      root.unmount();
    });
  });

  it("ignores stale load responses when a mutation occurs while loading", async () => {
    let resolveLoad!: (s: BotChannelHostState) => void;
    const load = vi.fn(
      () =>
        new Promise<BotChannelHostState>((resolve) => {
          resolveLoad = resolve;
        }),
    );
    const port = makePort(load);
    const latest: { current: UseBotChannelsHostResult | null } = { current: null };
    function Harness() {
      latest.current = useBotChannelsHost(port);
      return null;
    }

    const root = createRoot(hostEl);
    await act(async () => {
      root.render(<Harness />);
    });

    const edited = managedSlack("connected");
    await act(async () => {
      latest.current?.upsertConnection(edited);
    });

    await act(async () => {
      resolveLoad({ kind: "ready", connections: [managedSlack("reconnecting")] });
    });

    expect(latest.current?.state).toMatchObject({
      kind: "ready",
      connections: [{ status: "connected" }],
    });

    await act(async () => {
      root.unmount();
    });
  });
});
