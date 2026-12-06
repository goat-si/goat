// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  __resetHostedWorkspaceStoreForTests,
  buildFakeHostedSnapshot,
  buildNativeAppDeepLink,
  consumePendingPairingFragment,
  extractAndStripPairingFragment,
  resolveRuntimeSurfaceProfile,
} from "./hostedRuntime.ts";
import {
  buildRelayTunnelWsUrl,
  buildRelayWsSubprotocols,
  PenBrowserTransport,
  requestRelayWsTicket,
} from "./penBrowserTransport.ts";
import { HostedConnectionPill, HostedHostSwitcher, PrimaryHubOfflineBanner } from "./HostedConnectionPill.tsx";
import {
  AllHostsOfflineScreen,
  HostedSessionRevokedDialog,
  HostedTierGatedScreen,
} from "./AllHostsOfflineScreen.tsx";
import { MobileHandoffBanner } from "./MobileHandoffBanner.tsx";
import { MobileLiteWorkspace } from "./MobileLiteWorkspace.tsx";

vi.mock("@v1/surfaces", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  return {
    ...actual,
    confirmDialog: vi.fn(async () => true),
  };
});

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

beforeEach(() => {
  __resetHostedWorkspaceStoreForTests();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  __resetHostedWorkspaceStoreForTests();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mountNode(node: React.ReactElement): {
  readonly container: HTMLDivElement;
  readonly rerender: (next: React.ReactElement) => void;
} {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(node);
  });
  return {
    container,
    rerender: (next) => {
      act(() => {
        root.render(next);
      });
    },
  };
}

describe("M6 Hosted Runtime & #fragment Hygiene", () => {
  it("extracts pairing secret strictly from #fragment and scrubs URL via history.replaceState", () => {
    const validNodeId = "a2b3c4d5e6f7g2h3i4j5k6l7m2";
    const replaceState = vi.fn();
    const extracted = extractAndStripPairingFragment(
      {
        pathname: "/workspace",
        search: "?host=mbp",
        hash: `#node=${validNodeId}&pair=sec_98765&relay=https%3A%2F%2Frelay.trygoat.ai`,
      },
      { replaceState },
    );
    expect(extracted).toEqual({
      nodeId: validNodeId,
      secret: "sec_98765",
      relayUrl: "https://relay.trygoat.ai",
    });
    expect(replaceState).toHaveBeenCalledWith(null, "", "/workspace?host=mbp");
    expect(consumePendingPairingFragment()).toEqual(extracted);
    expect(consumePendingPairingFragment()).toBeNull();

    // Secrets in query string (no #fragment) are ignored.
    const ignored = extractAndStripPairingFragment(
      { pathname: "/workspace", search: `?node=${validNodeId}&pair=leak`, hash: "" },
      { replaceState },
    );
    expect(ignored).toBeNull();
  });

  it("resolves declarative surface profile and builds token-free Universal Links", () => {
    expect(resolveRuntimeSurfaceProfile({ isDesktopElectron: true, viewportWidth: 390 })).toBe("desktop-electron");
    expect(resolveRuntimeSurfaceProfile({ isDesktopElectron: false, viewportWidth: 1440 })).toBe("web-desktop");
    expect(resolveRuntimeSurfaceProfile({ isDesktopElectron: false, viewportWidth: 390 })).toBe("web-mobile-lite");
    expect(buildNativeAppDeepLink("node-mac-studio", "thr-1")).toBe("goat2://open?node=node-mac-studio&thread=thr-1");
  });
});

describe("M6 PenBrowserTransport (Ticket Exchange + Subprotocol Auth + Wake Reconnect)", () => {
  it("acquires /v2/ws-ticket via Bearer header and opens WebSocket with pen-ticket subprotocol (zero query secrets)", async () => {
    const fetchMock = vi.fn(async () =>
      new Response(
        JSON.stringify({
          ticket: "tkt_opaque_abc123",
          expiresAtMs: Date.now() + 30_000,
          tunnelPath: "/v2/tunnel/node-mac-studio",
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );
    const ticket = await requestRelayWsTicket({
      relayHttpBase: "https://relay.trygoat.ai",
      nodeId: "node-mac-studio",
      entitlementJwt: "jwt_ultra_token",
      fetchImpl: fetchMock,
    });
    expect(ticket.ticket).toBe("tkt_opaque_abc123");
    expect(buildRelayTunnelWsUrl("https://relay.trygoat.ai", ticket.tunnelPath)).toBe(
      "wss://relay.trygoat.ai/v2/tunnel/node-mac-studio",
    );
    expect(buildRelayWsSubprotocols(ticket.ticket)).toEqual(["pen-v2", "pen-ticket.tkt_opaque_abc123"]);

    const openedSockets: Array<{
      url: string;
      protocols: ReadonlyArray<string>;
      close: ReturnType<typeof vi.fn>;
      triggerOpen: () => void;
    }> = [];
    const transport = new PenBrowserTransport({
      relayHttpBase: "https://relay.trygoat.ai",
      nodeId: "node-mac-studio",
      getEntitlementJwt: () => "jwt_ultra_token",
      encodeFrame: (frame) => new TextEncoder().encode(JSON.stringify(frame)),
      decodeFrame: () => null,
      fetchImpl: fetchMock,
      webSocketFactory: (url, protocols) => {
        const listeners = new Map<string, Array<(ev: unknown) => void>>();
        const fakeWs = {
          readyState: 1,
          binaryType: "arraybuffer",
          protocol: "pen-v2",
          send: vi.fn(),
          close: vi.fn(),
          addEventListener: vi.fn((type: string, cb: (ev: unknown) => void) => {
            const list = listeners.get(type) ?? [];
            list.push(cb);
            listeners.set(type, list);
          }),
        };
        openedSockets.push({
          url,
          protocols,
          close: fakeWs.close,
          triggerOpen: () => {
            for (const cb of listeners.get("open") ?? []) cb({});
          },
        });
        return fakeWs as unknown as WebSocket;
      },
    });

    await vi.waitFor(() => {
      expect(openedSockets.length).toBe(1);
    });
    expect(openedSockets[0]?.url).toBe("wss://relay.trygoat.ai/v2/tunnel/node-mac-studio");
    expect(openedSockets[0]?.url).not.toContain("tkt_opaque");
    expect(openedSockets[0]?.protocols).toEqual(["pen-v2", "pen-ticket.tkt_opaque_abc123"]);
    openedSockets[0]?.triggerOpen();
    expect(transport.state).toBe("open");

    // Wake reconnect aborts previous socket and mints a fresh ticket.
    transport.forceReconnect();
    await vi.waitFor(() => {
      expect(openedSockets.length).toBe(2);
    });
    expect(openedSockets[0]?.close).toHaveBeenCalled();
    transport.close();
  });

  it("refuses connection with 4402 if a misbehaving server echoes pen-ticket.* subprotocol", async () => {
    const refused = vi.fn();
    const opener: { fn: (() => void) | null } = { fn: null };
    const closeSpy = vi.fn();
    const transport = new PenBrowserTransport({
      relayHttpBase: "https://relay.trygoat.ai",
      nodeId: "node-mac-studio",
      getEntitlementJwt: () => "jwt_ultra_token",
      encodeFrame: (frame) => new TextEncoder().encode(JSON.stringify(frame)),
      decodeFrame: () => null,
      fetchImpl: vi.fn(async () =>
        new Response(
          JSON.stringify({
            ticket: "tkt_secret_xyz123456",
            expiresAtMs: Date.now() + 30_000,
            tunnelPath: "/v2/tunnel/node-mac-studio",
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        ),
      ),
      webSocketFactory: () => {
        const listeners = new Map<string, Array<(ev: unknown) => void>>();
        const fakeWs = {
          readyState: 1,
          protocol: "pen-ticket.tkt_secret_xyz123456",
          send: vi.fn(),
          close: closeSpy,
          addEventListener: vi.fn((type: string, cb: (ev: unknown) => void) => {
            const list = listeners.get(type) ?? [];
            list.push(cb);
            listeners.set(type, list);
          }),
        };
        opener.fn = () => {
          for (const cb of listeners.get("open") ?? []) cb({});
        };
        return fakeWs as unknown as WebSocket;
      },
    });
    transport.onRefusal(refused);
    await vi.waitFor(() => {
      expect(opener.fn).not.toBeNull();
    });
    opener.fn?.();
    expect(closeSpy).toHaveBeenCalledWith(4402, "unexpected websocket subprotocol");
    expect(refused).toHaveBeenCalledWith("authentication");
    expect(transport.state).toBe("closed");
    transport.close();
  });

  it("enforces wss for non-loopback relay hosts and exact /v2/tunnel/<nodeId> ticket path", async () => {
    expect(() => buildRelayTunnelWsUrl("http://relay.trygoat.ai", "/v2/tunnel/node-1")).toThrow(
      "relay_insecure_scheme",
    );
    expect(buildRelayTunnelWsUrl("http://127.0.0.1:8080", "/v2/tunnel/node-1")).toBe(
      "ws://127.0.0.1:8080/v2/tunnel/node-1",
    );

    await expect(
      requestRelayWsTicket({
        relayHttpBase: "https://relay.trygoat.ai",
        nodeId: "node-mac-studio",
        entitlementJwt: "jwt_ultra_token",
        fetchImpl: vi.fn(async () =>
          new Response(
            JSON.stringify({
              ticket: "tkt_good_1234567890",
              expiresAtMs: Date.now() + 30_000,
              tunnelPath: "/v2/tunnel/other-node",
            }),
            { status: 200, headers: { "Content-Type": "application/json" } },
          ),
        ),
      }),
    ).rejects.toThrow("ws_ticket_malformed");
  });

  it("emits authentication access refusal when /v2/ws-ticket returns 401", async () => {
    const refused = vi.fn();
    const transport = new PenBrowserTransport({
      relayHttpBase: "https://relay.trygoat.ai",
      nodeId: "node-mac-studio",
      getEntitlementJwt: () => "expired_jwt",
      encodeFrame: (frame) => new TextEncoder().encode(JSON.stringify(frame)),
      decodeFrame: () => null,
      fetchImpl: vi.fn(async () => new Response("unauthorized", { status: 401 })),
    });
    transport.onRefusal(refused);
    await vi.waitFor(() => {
      expect(refused).toHaveBeenCalledWith("authentication");
    });
    transport.close();
  });
});

describe("M6 Hosted Workspace UI Components", () => {
  it("renders TopBar connection pill popover, host switcher online-first, and Step 4 offline banner", () => {
    const snap = buildFakeHostedSnapshot("hosted-workspace");
    const onSelectNode = vi.fn();
    const { container } = mountNode(
      <div>
        <HostedHostSwitcher hosts={snap.hosts} activeNodeId={snap.activeNodeId} onSelectNode={onSelectNode} />
        <HostedConnectionPill path={snap.path} relayHost={snap.relayHost} activeNodeId={snap.activeNodeId} />
        <PrimaryHubOfflineBanner hosts={snap.hosts} activeNodeId={snap.activeNodeId} onSelectNode={onSelectNode} />
      </div>,
    );

    expect(container.querySelector("[data-hosted-primary-offline-banner]")?.textContent).toContain("mbp-hub");
    const failoverBtn = container.querySelector<HTMLButtonElement>('[data-hosted-failover-btn="node-mac-studio"]');
    expect(failoverBtn).not.toBeNull();
    act(() => {
      failoverBtn?.click();
    });
    expect(onSelectNode).toHaveBeenCalledWith("node-mac-studio");

    // Open connection path popover and verify E2EE copy + native app deep link.
    const pillBtn = container.querySelector<HTMLButtonElement>("[data-hosted-path-trigger]");
    act(() => {
      pillBtn?.click();
    });
    const popover = container.querySelector("[data-hosted-path-popover]");
    expect(popover?.textContent).toContain("relay.trygoat.ai");
    expect(popover?.querySelector<HTMLAnchorElement>("[data-hosted-open-native-app]")?.getAttribute("href")).toBe(
      "goat2://open?node=node-mbp-hub",
    );
  });

  it("renders AllHostsOfflineScreen, HostedTierGatedScreen, and focus-trapped HostedSessionRevokedDialog", () => {
    const offlineSnap = buildFakeHostedSnapshot("hosted-all-offline");
    const onRetry = vi.fn();
    const onSignOut = vi.fn();
    const { container, rerender } = mountNode(
      <AllHostsOfflineScreen hosts={offlineSnap.hosts} onRetry={onRetry} onSignOut={onSignOut} />,
    );
    expect(container.querySelectorAll("[data-hosted-offline-host]").length).toBe(3);
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-hosted-bring-online-toggle]")?.click();
    });
    expect(container.querySelector("[data-hosted-bring-online-steps]")?.textContent).toContain("goat2-host status");
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-hosted-all-offline-retry]")?.click();
    });
    expect(onRetry).toHaveBeenCalledTimes(1);

    rerender(<HostedTierGatedScreen activeNodeId="node-mac-studio" onSignOut={onSignOut} />);
    expect(container.querySelector("[data-hosted-tier-gated]")?.textContent).toContain("GOAT 2 Ultra");

    const onSignInAgain = vi.fn();
    rerender(<HostedSessionRevokedDialog onSignInAgain={onSignInAgain} activeNodeId="node-mac-studio" />);
    const dialog = container.querySelector<HTMLDivElement>('[role="dialog"]');
    expect(dialog?.getAttribute("aria-modal")).toBe("true");
    const signInBtn = container.querySelector<HTMLButtonElement>("[data-hosted-session-signin]");
    const openAppLink = container.querySelector<HTMLAnchorElement>("[data-hosted-session-open-app]");
    expect(document.activeElement).toBe(signInBtn);

    // Shift+Tab from first button wraps focus to last focusable link inside dialog.
    act(() => {
      dialog?.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true }));
    });
    expect(document.activeElement).toBe(openAppLink);

    // Tab from last link wraps back to first button.
    act(() => {
      dialog?.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    });
    expect(document.activeElement).toBe(signInBtn);
  });

  it("renders MobileHandoffBanner and MobileLiteWorkspace with 3 thumb-zone tabs", () => {
    const onContinueLite = vi.fn();
    const { container, rerender } = mountNode(
      <MobileHandoffBanner activeNodeId="node-mac-studio" onContinueLite={onContinueLite} />,
    );
    expect(container.querySelector<HTMLAnchorElement>("[data-hosted-handoff-open-app]")?.getAttribute("href")).toBe(
      "goat2://open?node=node-mac-studio",
    );
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-hosted-handoff-continue-lite]")?.click();
    });
    expect(onContinueLite).toHaveBeenCalledTimes(1);

    const liteSnap = buildFakeHostedSnapshot("hosted-mobile-lite");
    __resetHostedWorkspaceStoreForTests(liteSnap);
    rerender(
      <MobileLiteWorkspace
        path={liteSnap.path}
        relayHost={liteSnap.relayHost}
        activeNodeId={liteSnap.activeNodeId}
        hosts={liteSnap.hosts}
        threads={liteSnap.liteThreads}
        approvals={liteSnap.liteApprovals}
      />,
    );

    expect(container.querySelector("[data-hosted-mobile-chat]")).not.toBeNull();
    expect(container.querySelector("[data-hosted-mobile-approvals-badge]")?.textContent).toBe("2");

    // Switch to Approvals tab and verify approve/deny controls.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-hosted-mobile-tab="approvals"]')?.click();
    });
    expect(container.querySelectorAll("[data-hosted-mobile-approval]").length).toBe(2);

    // Switch to Fleet tab and verify host cards.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-hosted-mobile-tab="fleet"]')?.click();
    });
    expect(container.querySelectorAll("[data-hosted-mobile-host]").length).toBe(3);
  });
});
