// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children, ...props }: Record<string, unknown>) =>
    React.createElement("div", props, children as React.ReactNode),
  Pressable: ({ children, onPress, disabled, ...props }: Record<string, unknown>) =>
    React.createElement(
      "button",
      {
        type: "button",
        disabled: Boolean(disabled),
        onClick: disabled ? undefined : (onPress as (() => void) | undefined),
        ...props,
      },
      children as React.ReactNode,
    ),
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children, ...props }: Record<string, unknown>) =>
    React.createElement("span", props, children as React.ReactNode),
}));

const alertSpy = vi.fn();
vi.mock("../../components/ui/Dialog", () => ({
  alert: (...args: unknown[]) => alertSpy(...args),
}));

vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (template: string, vars?: Record<string, string | number>) =>
    template.replace(/\{(\w+)\}/g, (_, k) => String(vars?.[k] ?? "")),
}));

type FailoverSnapshot = {
  readonly preferredHubId: string | null;
  readonly activeHubId: string | null;
  readonly failedOver: boolean;
  readonly failbackProbeId: string | null;
};
const failoverState = vi.hoisted(() => ({
  current: {
    preferredHubId: null,
    activeHubId: null,
    failedOver: false,
    failbackProbeId: null,
  } as FailoverSnapshot,
}));
vi.mock("../../connection/one-hop-demand-instance", () => ({
  mobileOneHopDemand: {
    subscribe: () => () => {},
    hubFailover: () => failoverState.current,
  },
}));

import React from "react";
import { QUIET_RESUME_MS } from "../home/workspace-connection-status";
import { OfflineHubRecoveryBanner } from "./OfflineHubRecoveryBanner";

const roots: Root[] = [];
afterEach(() => {
  while (roots.length > 0) {
    const r = roots.pop()!;
    act(() => r.unmount());
  }
  alertSpy.mockReset();
  failoverState.current = {
    preferredHubId: null,
    activeHubId: null,
    failedOver: false,
    failbackProbeId: null,
  };
  vi.useRealTimers();
});

function renderBanner(node: React.ReactNode): HTMLElement {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  roots.push(root);
  act(() => {
    root.render(node);
  });
  return host;
}

describe("OfflineHubRecoveryBanner", () => {
  const hubId = EnvironmentId.make("env-hub");
  const studioId = EnvironmentId.make("env-studio");
  const airId = EnvironmentId.make("env-air");

  it("suppresses before catalogReady and respects QUIET_RESUME_MS (5s) before appearing", () => {
    vi.useFakeTimers();
    const onPromote = vi.fn().mockResolvedValue(undefined);

    const notReady = renderBanner(
      <OfflineHubRecoveryBanner
        catalogReady={false}
        preferredHubId={hubId}
        environments={[
          { environmentId: hubId, label: "MacBook Pro", connectionState: "error", isEnabled: true },
          { environmentId: studioId, label: "Mac Studio", connectionState: "connected", isEnabled: true },
        ]}
        onPromoteToHub={onPromote}
      />,
    );
    expect(notReady.querySelector('[testID="offline-hub-recovery-banner"]')).toBeNull();

    const ready = renderBanner(
      <OfflineHubRecoveryBanner
        catalogReady
        preferredHubId={hubId}
        environments={[
          { environmentId: hubId, label: "MacBook Pro", connectionState: "error", isEnabled: true },
          { environmentId: airId, label: "MacBook Air", connectionState: "connected", isEnabled: true, machineKind: "laptop" },
          { environmentId: studioId, label: "Mac Studio", connectionState: "connected", isEnabled: true, machineKind: "desktop" },
        ]}
        onPromoteToHub={onPromote}
      />,
    );
    // Inside 5s quiet window -> hidden!
    act(() => {
      vi.advanceTimersByTime(QUIET_RESUME_MS - 100);
    });
    expect(ready.textContent).toBe("");

    // After 5s quiet window -> appears recommending desktop Mac Studio over laptop Air!
    act(() => {
      vi.advanceTimersByTime(150);
    });
    expect(ready.textContent).toContain("Hub (MacBook Pro) is offline");
    expect(ready.textContent).toContain("Set Mac Studio as Hub");
  });

  it("opens sleep-prone warning confirmation when promoting a laptop standby and calls onPromoteToHub on confirm", () => {
    const onPromote = vi.fn().mockResolvedValue(undefined);
    const el = renderBanner(
      <OfflineHubRecoveryBanner
        catalogReady
        immediate
        preferredHubId={hubId}
        environments={[
          { environmentId: hubId, label: "Mac Studio", connectionState: "error", isEnabled: true, machineKind: "desktop" },
          { environmentId: airId, label: "MacBook Air", connectionState: "connected", isEnabled: true, machineKind: "laptop" },
        ]}
        onPromoteToHub={onPromote}
      />,
    );

    const btn = [...el.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Set MacBook Air as Hub"),
    );
    expect(btn).toBeDefined();
    act(() => btn?.click());

    expect(alertSpy).toHaveBeenCalledTimes(1);
    const [title, message, buttons] = alertSpy.mock.calls[0] as [
      string,
      string,
      Array<{ text: string; onPress?: () => void }>,
    ];
    expect(title).toBe("Set MacBook Air as Hub?");
    expect(message).toContain("Laptops sleep when closed");

    const confirmBtn = buttons.find((b) => b.text === "Set as Hub");
    act(() => confirmBtn?.onPress?.());
    expect(onPromote).toHaveBeenCalledWith(airId);
  });

  describe("while a standby Hub serves this phone", () => {
    const onPromote = vi.fn().mockResolvedValue(undefined);
    const banner = (hubState: string) => (
      <OfflineHubRecoveryBanner
        catalogReady
        preferredHubId={hubId}
        environments={[
          { environmentId: hubId, label: "MacBook Pro", connectionState: hubState, isEnabled: true },
          { environmentId: studioId, label: "Mac Studio", connectionState: "connected", isEnabled: true },
        ]}
        onSwitchToMachine={vi.fn()}
        onPromoteToHub={onPromote}
      />
    );

    it("names the standby it is connected through and says the Hub is offline", () => {
      failoverState.current = {
        preferredHubId: hubId,
        activeHubId: studioId,
        failedOver: true,
        failbackProbeId: null,
      };
      const el = renderBanner(banner("error"));
      expect(el.textContent).toContain("Connected through standby Hub Mac Studio");
      expect(el.textContent).toContain(
        "MacBook Pro is offline. This phone moves back to it automatically when it returns.",
      );
      // Already on the standby: no "switch to it" advice and no "Use" button.
      expect(el.textContent).not.toContain("Switch to");
      expect(el.textContent).not.toContain("Use Mac Studio");
      expect(el.textContent).toContain("Set Mac Studio as Hub");
    });

    it("says it is checking the Hub while the Hub is probed or redialed", () => {
      failoverState.current = {
        preferredHubId: hubId,
        activeHubId: studioId,
        failedOver: true,
        failbackProbeId: hubId,
      };
      const el = renderBanner(banner("connecting"));
      expect(el.textContent).toContain("Connected through standby Hub Mac Studio");
      expect(el.textContent).toContain("Checking whether MacBook Pro is back.");
    });

    it("says the Hub is back while the phone waits to move back, then goes away", () => {
      failoverState.current = {
        preferredHubId: hubId,
        activeHubId: studioId,
        failedOver: true,
        failbackProbeId: hubId,
      };
      const host = document.createElement("div");
      document.body.appendChild(host);
      const root = createRoot(host);
      roots.push(root);
      act(() => root.render(banner("connected")));
      expect(host.textContent).toContain("MacBook Pro is back. Moving back to it shortly.");
      expect(host.textContent).not.toContain("is offline");

      failoverState.current = {
        preferredHubId: hubId,
        activeHubId: hubId,
        failedOver: false,
        failbackProbeId: null,
      };
      act(() => root.render(banner("connected")));
      expect(host.querySelector('[testID="offline-hub-recovery-banner"]')).toBeNull();
    });
  });
});
