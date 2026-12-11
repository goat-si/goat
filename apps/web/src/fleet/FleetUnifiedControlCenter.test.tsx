// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { V1Boundary, V1FleetScreen, V1FleetSidebar } from "../surfaces.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { buildFakeAccountSnapshot } from "../auth/cloudAccountClient.ts";
import { AccountSettingsMain } from "../settings/AccountSettingsPage.tsx";
import { FleetControlBand } from "./FleetControlBand.tsx";
import {
  __resetFleetRuntimeStoreForTests,
  buildFakeFleetRuntimeStatus,
  validateCliProxyEndpoint,
  type FleetRuntimeStoreSnapshot,
} from "./fleetRuntimeClient.ts";
import { TailscaleProxyRoutingSection } from "./TailscaleProxyRoutingSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

beforeEach(() => {
  __resetFleetRuntimeStoreForTests();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  __resetFleetRuntimeStoreForTests();
  document.body.innerHTML = "";
  document.documentElement.lang = "en";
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

function makeRuntimeSnap(variant: "ready" | "unavailable" | "blocked"): FleetRuntimeStoreSnapshot {
  return {
    phase: "ready",
    data: buildFakeFleetRuntimeStatus(variant),
    error: null,
    saving: false,
    fakeMode: true,
  };
}

// The surfaces these tests render are deferred chunks (P4-C); production preloads them after the first frame.
beforeAll(loadDeferredSurfaces);

describe("validateCliProxyEndpoint fail-closed security rules", () => {
  it("allows loopback endpoints regardless of Tailscale state", () => {
    const off = { tailscaleProxyRouting: false, tailscaleRunning: false };
    expect(validateCliProxyEndpoint("http://127.0.0.1:8317", off)).toEqual({
      ok: true,
      normalized: "http://127.0.0.1:8317",
      routeClass: "loopback",
    });
    expect(validateCliProxyEndpoint("http://localhost:8317/", off)).toEqual({
      ok: true,
      normalized: "http://localhost:8317",
      routeClass: "loopback",
    });
    expect(validateCliProxyEndpoint("http://[::1]:8317", off)).toEqual({
      ok: true,
      normalized: "http://[::1]:8317",
      routeClass: "loopback",
    });
  });

  it("allows Tailscale 100.64.0.0/10 and *.ts.net ONLY when Tailscale Proxy Routing is enabled AND running", () => {
    const active = { tailscaleProxyRouting: true, tailscaleRunning: true };
    expect(validateCliProxyEndpoint("http://100.88.12.4:8317", active)).toEqual({
      ok: true,
      normalized: "http://100.88.12.4:8317",
      routeClass: "tailnet",
    });
    expect(validateCliProxyEndpoint("https://mac-studio.tailnet.ts.net:8317", active)).toEqual({
      ok: true,
      normalized: "https://mac-studio.tailnet.ts.net:8317",
      routeClass: "tailnet",
    });

    // Fail-closed when opt-in toggle is off OR tailnet is stopped
    expect(
      validateCliProxyEndpoint("http://100.88.12.4:8317", {
        tailscaleProxyRouting: false,
        tailscaleRunning: true,
      }),
    ).toEqual({ ok: false, reason: "tailscale_required" });
    expect(
      validateCliProxyEndpoint("https://mac-studio.tailnet.ts.net", {
        tailscaleProxyRouting: true,
        tailscaleRunning: false,
      }),
    ).toEqual({ ok: false, reason: "tailscale_required" });
  });

  it("rejects arbitrary public hosts, non-CGNAT 100.x, bad schemes, credentials/query/fragment, and >256 chars", () => {
    const active = { tailscaleProxyRouting: true, tailscaleRunning: true };
    expect(validateCliProxyEndpoint("https://evil.example/proxy", active)).toEqual({
      ok: false,
      reason: "host_not_allowed",
    });
    expect(validateCliProxyEndpoint("http://8.8.8.8:8317", active)).toEqual({
      ok: false,
      reason: "host_not_allowed",
    });
    expect(validateCliProxyEndpoint("http://100.63.255.255:8317", active)).toEqual({
      ok: false,
      reason: "host_not_allowed",
    });
    expect(validateCliProxyEndpoint("http://100.128.0.1:8317", active)).toEqual({
      ok: false,
      reason: "host_not_allowed",
    });
    expect(validateCliProxyEndpoint("ftp://127.0.0.1:8317", active)).toEqual({
      ok: false,
      reason: "unsupported_scheme",
    });
    expect(validateCliProxyEndpoint("http://user:pass@127.0.0.1:8317", active)).toEqual({
      ok: false,
      reason: "userinfo_or_query_disallowed",
    });
    expect(validateCliProxyEndpoint("http://127.0.0.1:8317?foo=1", active)).toEqual({
      ok: false,
      reason: "userinfo_or_query_disallowed",
    });
    expect(validateCliProxyEndpoint("http://127.0.0.1:8317?", active)).toEqual({
      ok: false,
      reason: "userinfo_or_query_disallowed",
    });
    expect(validateCliProxyEndpoint("http://127.0.0.1:8317#", active)).toEqual({
      ok: false,
      reason: "userinfo_or_query_disallowed",
    });
    expect(validateCliProxyEndpoint("http://127.0.0.1:8317?#", active)).toEqual({
      ok: false,
      reason: "userinfo_or_query_disallowed",
    });
    expect(validateCliProxyEndpoint("http://127.0.0.1:8317#frag", active)).toEqual({
      ok: false,
      reason: "userinfo_or_query_disallowed",
    });
    expect(validateCliProxyEndpoint(`http://127.0.0.1:8317/${"a".repeat(250)}`, active)).toEqual({
      ok: false,
      reason: "too_long",
    });
  });
});

describe("TailscaleProxyRoutingSection component", () => {
  it("renders Managed Relay allow_proxy=false invariant, Tailscale telemetry, OpenCodex Primary, and collapsed CLI Proxy Optional", () => {
    const { container } = mountNode(<TailscaleProxyRoutingSection runtimeOverride={makeRuntimeSnap("ready")} />);

    expect(container.querySelector("[data-managed-relay-invariant]")?.textContent).toContain("allow_proxy=false");
    expect(container.querySelector("[data-tailscale-ip]")?.textContent).toBe("100.88.12.4");
    expect(container.querySelector("[data-tailscale-dns]")?.textContent).toBe("mbp-hub.tailnet.ts.net");
    expect(container.querySelector("[data-runtime-opencodex]")?.textContent).toContain("OpenCodex");
    expect(container.querySelector("[data-runtime-opencodex]")?.textContent).toContain("Env-isolated");

    // CLI Proxy Optional starts collapsed
    expect(container.querySelector("[data-cliproxy-panel]")).toBeNull();
    const toggleBtn = container.querySelector<HTMLButtonElement>("[data-cliproxy-disclosure]");
    expect(toggleBtn).not.toBeNull();
    act(() => {
      toggleBtn?.click();
    });
    expect(container.querySelector("[data-cliproxy-panel]")).not.toBeNull();

    // Entering an arbitrary public host produces inline fail-closed error
    const input = container.querySelector<HTMLInputElement>("[data-cliproxy-endpoint-input]");
    const form = container.querySelector<HTMLFormElement>("[data-cliproxy-panel] form");
    act(() => {
      if (input) {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
        setter?.call(input, "https://evil.example/proxy");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
    });
    act(() => {
      form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    expect(container.querySelector("[data-cliproxy-endpoint-error]")?.textContent).toContain("100.64.0.0/10");
  });

  it("renders Tailscale unavailable disabled state and fail-closed blocked alert", () => {
    const { container, rerender } = mountNode(
      <TailscaleProxyRoutingSection runtimeOverride={makeRuntimeSnap("unavailable")} />,
    );
    const tsSwitch = container.querySelector<HTMLButtonElement>("[data-tailscale-proxy-switch]");
    expect(tsSwitch?.disabled).toBe(true);
    expect(container.textContent).toContain("Tailscale CLI not installed");

    rerender(<TailscaleProxyRoutingSection runtimeOverride={makeRuntimeSnap("blocked")} />);
    expect(container.querySelector("[data-tailscale-fail-closed]")?.textContent).toContain(
      "never fall back to relay.trygoat.ai",
    );

    // Configured CLI Proxy starts expanded and collapses cleanly when clicking Hide options
    expect(container.querySelector("[data-cliproxy-panel]")).not.toBeNull();
    const hideBtn = container.querySelector<HTMLButtonElement>("[data-cliproxy-disclosure]");
    expect(hideBtn?.getAttribute("aria-expanded")).toBe("true");
    act(() => {
      hideBtn?.click();
    });
    expect(container.querySelector("[data-cliproxy-panel]")).toBeNull();
    expect(hideBtn?.getAttribute("aria-expanded")).toBe("false");
  });
});

describe("FleetControlBand & unified FleetScreen 4-tab layout", () => {
  it("renders compact Control Band with account, Tailscale status, and runtime tiers", () => {
    const onOpenAccount = vi.fn();
    const onOpenRouting = vi.fn();
    const { container } = mountNode(
      <FleetControlBand
        accountOverride={buildFakeAccountSnapshot("fleet-unified")}
        runtimeOverride={makeRuntimeSnap("ready")}
        onOpenAccount={onOpenAccount}
        onOpenRouting={onOpenRouting}
      />,
    );

    expect(container.querySelector("[data-fleet-control-band]")).not.toBeNull();
    expect(container.textContent).toContain("jun@lidgeai.com");
    expect(container.textContent).toContain("Tailscale Proxy On (100.88.12.4)");
    expect(container.textContent).toContain("OpenCodex · Primary");
    expect(container.textContent).toContain("CLI Proxy · Optional");

    act(() => {
      container.querySelector<HTMLButtonElement>("[data-control-band-account-btn]")?.click();
      container.querySelector<HTMLButtonElement>("[data-control-band-routing-btn]")?.click();
    });
    expect(onOpenAccount).toHaveBeenCalledTimes(1);
    expect(onOpenRouting).toHaveBeenCalledTimes(1);
  });

  it("renders 4 tabs (Table, Devices, Routing, Analysis), mounts controlBand and panels, and shows Devices entry in FleetSidebar", () => {
    const origMatchMedia = window.matchMedia;
    const origResizeObserver = globalThis.ResizeObserver;
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
    if (typeof globalThis.ResizeObserver === "undefined") {
      Object.defineProperty(globalThis, "ResizeObserver", {
        configurable: true,
        value: class {
          observe() {}
          unobserve() {}
          disconnect() {}
        },
      });
    }
    cleanups.push(() => {
      Object.defineProperty(window, "matchMedia", { configurable: true, value: origMatchMedia });
      Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: origResizeObserver });
    });
    const onTabChange = vi.fn();
    const emptySnapshot = { machines: [] };
    const { container, rerender } = mountNode(
      <V1Boundary>
        <V1FleetScreen
          snapshot={emptySnapshot}
          live={true}
          unavailable={null}
          selectedMachineId={null}
          onSelectMachine={() => {}}
          onOpenSettings={() => {}}
          tab="table"
          onTab={onTabChange}
          controlBand={<div data-test-control-band="">Control Band</div>}
          devicesPanel={<div data-test-devices-panel="">Devices Panel</div>}
          routingPanel={<div data-test-routing-panel="">Routing Panel</div>}
          tableFooter={<div data-test-table-footer="">Devices Footer</div>}
        />
      </V1Boundary>,
    );

    expect(container.querySelector("[data-test-control-band]")).not.toBeNull();
    expect(container.querySelector("[data-test-table-footer]")).not.toBeNull();
    expect(container.querySelector("#fleet-tab-table")).not.toBeNull();
    expect(container.querySelector("#fleet-tab-devices")).not.toBeNull();
    expect(container.querySelector("#fleet-tab-routing")).not.toBeNull();
    expect(container.querySelector("#fleet-tab-analysis")).not.toBeNull();

    act(() => {
      container.querySelector<HTMLButtonElement>("#fleet-tab-devices")?.click();
      container.querySelector<HTMLButtonElement>("#fleet-tab-routing")?.click();
    });
    expect(onTabChange).toHaveBeenNthCalledWith(1, "devices");
    expect(onTabChange).toHaveBeenNthCalledWith(2, "routing");

    rerender(
      <V1Boundary>
        <V1FleetScreen
          snapshot={emptySnapshot}
          live={true}
          unavailable={null}
          selectedMachineId={null}
          onSelectMachine={() => {}}
          onOpenSettings={() => {}}
          tab="devices"
          onTab={onTabChange}
          devicesPanel={<div data-test-devices-panel="">Devices Panel</div>}
        />
      </V1Boundary>,
    );
    expect(container.querySelector("[data-test-devices-panel]")).not.toBeNull();

    rerender(
      <V1Boundary>
        <V1FleetScreen
          snapshot={emptySnapshot}
          live={true}
          unavailable={null}
          selectedMachineId={null}
          onSelectMachine={() => {}}
          onOpenSettings={() => {}}
          tab="routing"
          onTab={onTabChange}
          routingPanel={<div data-test-routing-panel="">Routing Panel</div>}
        />
      </V1Boundary>,
    );
    expect(container.querySelector("[data-test-routing-panel]")).not.toBeNull();

    const onOpenDevices = vi.fn();
    const sidebar = mountNode(
      <V1Boundary>
        <V1FleetSidebar
          snapshot={emptySnapshot}
          live={true}
          selectedMachineId={null}
          onSelectMachine={() => {}}
          onOpenSettings={() => {}}
          onOpenDevices={onOpenDevices}
          devicesActive={false}
        />
      </V1Boundary>,
    );
    const devicesBtn = sidebar.container.querySelector<HTMLButtonElement>("[data-fleet-sidebar-devices]");
    expect(devicesBtn).not.toBeNull();
    act(() => {
      devicesBtn?.click();
    });
    expect(onOpenDevices).toHaveBeenCalledTimes(1);
  });

  it("renders Open in Fleet Control Center button on AccountSettingsMain when provided", () => {
    const onOpenFleet = vi.fn();
    const { container } = mountNode(
      <AccountSettingsMain cloudAuthEnabled={false} onOpenFleetControlCenter={onOpenFleet} />,
    );
    const btn = container.querySelector<HTMLButtonElement>("[data-settings-open-fleet-control-center]");
    expect(btn).not.toBeNull();
    expect(btn?.textContent).toBe("Open in Fleet Control Center");
    act(() => {
      btn?.click();
    });
    expect(onOpenFleet).toHaveBeenCalledTimes(1);
  });
});
