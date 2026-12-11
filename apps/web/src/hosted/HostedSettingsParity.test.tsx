// @vitest-environment jsdom
// Hosted Web parity tests for hostedHttp blob security gates, AccountSettings, MachineControls, and CodeCellApprovalContext.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetMachine } from "@goat2/contracts-rs";
import { generateEd25519, generateX25519 } from "@goat2/pen-protocol/client/crypto";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { fetchCodeCellScript } from "../requests/CodeCellApprovalContext.tsx";
import { AboutSettingsMain } from "../settings/AboutSettingsPage.tsx";
import { AccountSettingsMain } from "../settings/AccountSettingsPage.tsx";
import { MachineDetailsDisclosure } from "../settings/machines/MachineControls.tsx";
import { __resetHostedAuthStoreForTests, type HostedAuthSession } from "./hostedAuth.ts";
import {
  clearHostedAssetBlobs,
  fetchHostedAssetBlobUrl,
  HOSTED_ASSET_MAX_BYTES,
  setHostedHttpSource,
} from "./hostedHttp.ts";
import { checkHostedWebUpdate, resetHostedVersionStore } from "./hostedVersion.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

function deterministicRandom(seed: number): (length: number) => Uint8Array {
  let state = seed & 0xff;
  return (length: number) => {
    const out = new Uint8Array(length);
    for (let i = 0; i < length; i += 1) {
      state = (state * 31 + 17 + i) & 0xff;
      out[i] = state;
    }
    return out;
  };
}

function mount(node: React.ReactElement): HTMLDivElement {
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
  return container;
}

beforeEach(() => {
  setWebLocaleForTest("en");
  setHostedHttpSource(null);
  __resetHostedAuthStoreForTests();
  resetHostedVersionStore();
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  setHostedHttpSource(null);
  clearHostedAssetBlobs();
  __resetHostedAuthStoreForTests();
  resetHostedVersionStore();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
});

describe("Hosted asset blob tunneling & security gates", () => {
  it("fetches /api/assets/* via hostedAssetHttp into blob: URLs, enforces MIME/path/size allowlists, and revokes on clear/epoch", async () => {
    let seq = 0;
    const revoked: string[] = [];
    vi.spyOn(URL, "createObjectURL").mockImplementation(() => `blob:https://nightly.app.trygoat.ai/test-${++seq}`);
    vi.spyOn(URL, "revokeObjectURL").mockImplementation((url: string) => {
      revoked.push(url);
    });

    const fetchedUrls: string[] = [];
    let releaseSlowFetch: ((resp: Response) => void) | null = null;
    const penFetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      fetchedUrls.push(url);
      if (url.endsWith("/pic.png")) {
        return new Response(new Uint8Array([137, 80, 78, 71]), {
          status: 200,
          headers: { "Content-Type": "image/png; charset=binary" },
        });
      }
      if (url.endsWith("/evil.html")) {
        return new Response("<script>alert(1)</script>", {
          status: 200,
          headers: { "Content-Type": "text/html" },
        });
      }
      if (url.endsWith("/evil.svg")) {
        return new Response("<svg onload=alert(1)/>", {
          status: 200,
          headers: { "Content-Type": "image/svg+xml" },
        });
      }
      if (url.endsWith("/huge.mp4")) {
        return new Response(new Uint8Array([1, 2, 3]), {
          status: 200,
          headers: {
            "Content-Type": "video/mp4",
            "Content-Length": String(HOSTED_ASSET_MAX_BYTES + 1),
          },
        });
      }
      if (url.endsWith("/slow.png")) {
        return new Promise<Response>((resolve) => {
          releaseSlowFetch = resolve;
        });
      }
      return new Response(new Uint8Array([1, 2, 3, 4]), {
        status: 200,
        headers: { "Content-Type": "audio/mpeg" },
      });
    }) as unknown as typeof fetch;

    setHostedHttpSource(() => penFetch);

    expect(await fetchHostedAssetBlobUrl("/api/assets/t1/pic.png")).toBe("blob:https://nightly.app.trygoat.ai/test-1");
    expect(await fetchHostedAssetBlobUrl("/api/assets/t2/clip.mp3")).toBe("blob:https://nightly.app.trygoat.ai/test-2");
    expect(fetchedUrls).toContain("http://goat2.pen/api/assets/t1/pic.png");

    // Security negatives: HTML, SVG, oversized Content-Length, traversal, non-assets route all fail closed.
    expect(await fetchHostedAssetBlobUrl("/api/assets/t/evil.html")).toBeNull();
    expect(await fetchHostedAssetBlobUrl("/api/assets/t/evil.svg")).toBeNull();
    expect(await fetchHostedAssetBlobUrl("/api/assets/t/huge.mp4")).toBeNull();
    expect(await fetchHostedAssetBlobUrl("/api/account/status")).toBeNull();
    expect(await fetchHostedAssetBlobUrl("/api/assets/../secret")).toBeNull();
    expect(fetchedUrls.some((u) => u.includes("/api/account/status"))).toBe(false);

    // Epoch guard: clearing hosted blobs mid-flight revokes existing blobs and discards stale in-flight completion.
    const slowPromise = fetchHostedAssetBlobUrl("/api/assets/t/slow.png");
    await Promise.resolve();
    clearHostedAssetBlobs();
    expect(revoked).toHaveLength(2);

    const resolveSlow = releaseSlowFetch as ((resp: Response) => void) | null;
    resolveSlow?.(new Response(new Uint8Array([1, 2]), { status: 200, headers: { "Content-Type": "image/png" } }));
    expect(await slowPromise).toBeNull();
    // Stale completion must never allocate a new object URL or repopulate the cache.
    expect(seq).toBe(2);
  });
});

describe("Hosted Settings & Dialog parity", () => {
  it("renders signed-in hosted account profile in AccountSettingsPage without polling loopback /api/account/*", () => {
    vi.stubEnv("VITE_GOAT2_HOSTED", "1");
    const fetchSpy = vi.spyOn(globalThis, "fetch");
    const session: HostedAuthSession = {
      account: {
        accountId: "acct_hosted_99",
        email: "owner@trygoat.ai",
        name: "Hosted Owner",
        tier: "ultra",
        browserWorkspace: true,
        relayAllowed: true,
        maxHosts: 100,
      },
      entitlement: "ent_jwt",
      entitlementExpiresAt: Date.now() + 3600_000,
      assertion: { body: "Ym9keQ", sig: "c2ln" },
      relayUrl: "https://158-180-76-7.sslip.io",
      hosts: [],
      localSign: generateEd25519(deterministicRandom(61)),
      localNoise: generateX25519(deterministicRandom(67)),
    };
    __resetHostedAuthStoreForTests({
      bootstrapped: true,
      snapshot: { status: "authenticated", session, activeNodeId: null, error: null },
    });

    const container = mount(<AccountSettingsMain cloudAuthEnabled />);
    expect(container.textContent).toContain("Hosted Owner");
    expect(container.textContent).toContain("owner@trygoat.ai");
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("hides bogus hosted-origin /mcp endpoint and displays E2EE Relay route in MachineDetailsDisclosure", () => {
    vi.stubEnv("VITE_GOAT2_HOSTED", "1");
    setHostedHttpSource(() => null);
    const machine = {
      status: {
        machine: { nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa", name: "mbp-hub" },
        state: "online",
        path: "local",
      },
    } as unknown as FleetMachine;

    const container = mount(<MachineDetailsDisclosure machine={machine} current />);
    const toggle = container.querySelector<HTMLButtonElement>("button");
    act(() => {
      toggle?.click();
    });
    expect(container.textContent).toContain("E2EE Relay");
    expect(container.textContent).not.toContain("/mcp");
  });

  it("returns null cleanly in fetchCodeCellScript on hosted web instead of fetching SPA fallback HTML", async () => {
    vi.stubEnv("VITE_GOAT2_HOSTED", "1");
    const fetchSpy = vi.spyOn(globalThis, "fetch");
    const script = await fetchCodeCellScript("thr-1", "blob-1");
    expect(script).toBeNull();
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("checks /version.json with cache:no-store, preserves updateAvailable across 5xx/HTML, and wires AboutSettingsMain reload on hosted web", async () => {
    vi.stubEnv("VITE_GOAT2_HOSTED", "1");
    const reload = vi.fn();
    let mode: "html" | "newer" | "error" = "html";
    const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      expect(String(input)).toBe("/version.json");
      expect(init?.cache).toBe("no-store");
      if (mode === "html") {
        return new Response("<!doctype html><html><body>Cloudflare Access</body></html>", {
          status: 200,
          headers: { "Content-Type": "text/html; charset=utf-8" },
        });
      }
      if (mode === "error") {
        return new Response("Service Unavailable", { status: 503 });
      }
      return new Response(
        JSON.stringify({
          commit: "3aaaf1a367ffbcca143b21259acb17186612971a",
          shortCommit: "3aaaf1a",
          channel: "nightly",
          builtAt: "2026-12-11T00:00:00Z",
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    });

    resetHostedVersionStore({
      running: {
        commit: "8e553ac400000000000000000000000000000000",
        shortCommit: "8e553ac",
        channel: "nightly",
        builtAt: "2026-12-07T03:19:00Z",
      },
      snapshot: { lastCheckedAt: Date.now() },
      fetchImpl,
      reload,
    });

    // HTML response (e.g. Cloudflare Access interstitial or SPA fallback) is safely ignored.
    const htmlSnap = await checkHostedWebUpdate();
    expect(htmlSnap.updateAvailable).toBe(false);
    expect(htmlSnap.latest).toBeNull();
    expect(htmlSnap.error).toBeNull();

    // Real newer JSON triggers updateAvailable.
    mode = "newer";
    const container = mount(<AboutSettingsMain />);
    await vi.waitFor(async () => {
      await act(async () => {
        await Promise.resolve();
      });
      expect(container.querySelector("#app-updates")?.textContent).toContain("8e553ac");
    }, { timeout: 10_000 });

    await act(async () => {
      await checkHostedWebUpdate();
    });
    expect(container.querySelector("#app-updates")?.textContent).toContain("3aaaf1a");

    // Transient 503 reports check_failed without discarding the already-detected update.
    mode = "error";
    const errSnap = await act(async () => checkHostedWebUpdate());
    expect(errSnap.error).toBe("check_failed");
    expect(errSnap.updateAvailable).toBe(true);

    // Subsequent HTML interstitial clears transient error while preserving updateAvailable.
    mode = "html";
    const laterHtmlSnap = await act(async () => checkHostedWebUpdate());
    expect(laterHtmlSnap.error).toBeNull();
    expect(laterHtmlSnap.updateAvailable).toBe(true);

    const actionBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("#app-updates button"))
      .find((b) => b.textContent?.includes("Reload to update"));
    expect(actionBtn).toBeDefined();
    act(() => {
      actionBtn?.click();
    });
    expect(reload).toHaveBeenCalledTimes(1);
  });
});
