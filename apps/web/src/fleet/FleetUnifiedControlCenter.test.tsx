// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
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
