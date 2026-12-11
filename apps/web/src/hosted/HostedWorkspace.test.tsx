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
import { HostedConnectionPill, HostedHostSwitcher, HostedUpdatePill, PrimaryHubOfflineBanner } from "./HostedConnectionPill.tsx";
import { resetHostedVersionStore } from "./hostedVersion.ts";
import {
  AllHostsOfflineScreen,
  HostedSessionRevokedDialog,
  HostedTierGatedScreen,
} from "./AllHostsOfflineScreen.tsx";
import { MobileHandoffBanner } from "./MobileHandoffBanner.tsx";
import { MobileLiteWorkspace } from "./MobileLiteWorkspace.tsx";

vi.mock("../surfaces.ts", async (importOriginal) => {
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
  resetHostedVersionStore();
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

describe("M6 Hosted Workspace UI Components", () => {
  it("renders TopBar connection pill popover with build stamp, sign-out, Escape-close, update pill, and Step 4 offline banner", () => {
    const snap = buildFakeHostedSnapshot("hosted-workspace");
    const onSelectNode = vi.fn();
    const onSignOut = vi.fn();
    const onReload = vi.fn();
    resetHostedVersionStore({
      running: {
        commit: "8e553ac400000000000000000000000000000000",
        shortCommit: "8e553ac",
        channel: "nightly",
        builtAt: "2026-12-07T03:19:00Z",
      },
      snapshot: {
        updateAvailable: true,
        lastCheckedAt: Date.now(),
        latest: {
          commit: "3aaaf1a367ffbcca143b21259acb17186612971a",
          shortCommit: "3aaaf1a",
          channel: "nightly",
          builtAt: "2026-12-10T15:00:00Z",
        },
      },
    });
    const { container } = mountNode(
      <div>
        <HostedUpdatePill onReload={onReload} />
        <HostedHostSwitcher hosts={snap.hosts} activeNodeId={snap.activeNodeId} onSelectNode={onSelectNode} />
        <HostedConnectionPill path={snap.path} relayHost={snap.relayHost} activeNodeId={snap.activeNodeId} onSignOut={onSignOut} />
        <PrimaryHubOfflineBanner hosts={snap.hosts} activeNodeId={snap.activeNodeId} onSelectNode={onSelectNode} />
      </div>,
    );

    const updatePill = container.querySelector<HTMLButtonElement>("[data-hosted-update-pill]");
    expect(updatePill?.textContent).toContain("Update available · Reload");
    act(() => {
      updatePill?.click();
    });
    expect(onReload).toHaveBeenCalledTimes(1);

    expect(container.querySelector("[data-hosted-primary-offline-banner]")?.textContent).toContain("mbp-hub");
    const failoverBtn = container.querySelector<HTMLButtonElement>('[data-hosted-failover-btn="node-mac-studio"]');
    expect(failoverBtn).not.toBeNull();
    act(() => {
      failoverBtn?.click();
    });
    expect(onSelectNode).toHaveBeenCalledWith("node-mac-studio");

    // Open connection path popover and verify E2EE copy, build stamp, native app deep link, Escape close, and Sign out.
    const pillBtn = container.querySelector<HTMLButtonElement>("[data-hosted-path-trigger]");
    act(() => {
      pillBtn?.click();
    });
    const popover = container.querySelector("[data-hosted-path-popover]");
    expect(popover?.textContent).toContain("relay.trygoat.ai");
    expect(popover?.querySelector("[data-hosted-build-stamp]")?.textContent).toContain("nightly · 8e553ac");
    expect(popover?.querySelector<HTMLAnchorElement>("[data-hosted-open-native-app]")?.getAttribute("href")).toBe(
      "goat2://open?node=node-mbp-hub",
    );

    act(() => {
      popover?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(container.querySelector("[data-hosted-path-popover]")).toBeNull();

    act(() => {
      pillBtn?.click();
    });
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-hosted-popover-signout]")?.click();
    });
    expect(onSignOut).toHaveBeenCalledTimes(1);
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
