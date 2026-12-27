// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { HostProvider } from "../host/HostProvider.tsx";
import { emptyState } from "../host/store.ts";
import { NativeAppIcon } from "../components/chat/TimelineToolActivityIcon.tsx";
import { clearAssetUrlCache } from "../assets/assetUrls.ts";
import {
  buildNativeAppIconRef,
  clearLoadedNativeAppLogoCache,
  NativeAppLogo,
} from "../assets/NativeAppLogo.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let mountedRoot: Root | null = null;
let mountedContainer: HTMLDivElement | null = null;

function mount(node: ReturnType<typeof createElement>): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(node);
  });
  mountedRoot = root;
  mountedContainer = container;
  return container;
}

afterEach(() => {
  if (mountedRoot) {
    act(() => {
      mountedRoot?.unmount();
    });
    mountedRoot = null;
  }
  mountedContainer?.remove();
  mountedContainer = null;
  clearAssetUrlCache();
  clearLoadedNativeAppLogoCache();
});

function makeFakeClient(commandImpl: (body: Record<string, unknown>) => Promise<unknown>): HostClient {
  const snapshot: HostSnapshot = {
    state: emptyState(),
    connection: "open",
    everConnected: true,
    disconnectCount: 0,
    fromCache: false,
    outbox: [],
    demo: null,
  };
  return {
    command: vi.fn(commandImpl),
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    setDocumentHidden: () => {},
  } as unknown as HostClient;
}

describe("TimelineToolActivityIcon NativeAppIcon & NativeAppLogo", () => {
  it("resolves native-app-icon for TimelineToolActivityIcon NativeAppIcon and swaps fallback to img on load", async () => {
    const client = makeFakeClient(async (body) => {
      if (body.type === "native_app_icon_url") {
        return {
          ok: true,
          value: {
            assetUrl: {
              relativeUrl: "/api/assets/facefeed/native-app-icon.png",
              expiresAt: Date.now() + 300_000,
            },
          },
        };
      }
      return { ok: false };
    });

    const host = mount(
      createElement(
        HostProvider,
        { value: { client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(NativeAppIcon, {
          environmentId: EnvironmentId.make("goat2-local"),
          app: { _tag: "app-id", appId: "com.apple.Safari" },
          className: "size-4",
          fallback: createElement("span", { "data-fallback": "true" }, "fallback"),
        }),
      ),
    );

    for (let i = 0; i < 6; i += 1) {
      await act(async () => {
        await Promise.resolve();
      });
    }

    const preloader = host.querySelector("img");
    expect(preloader?.getAttribute("src")).toContain("/api/assets/facefeed/native-app-icon.png");

    act(() => {
      preloader?.dispatchEvent(new Event("load"));
    });

    const visibleImg = host.querySelector("img");
    expect(visibleImg?.getAttribute("src")).toContain("/api/assets/facefeed/native-app-icon.png");
    expect(host.querySelector('[data-fallback="true"]')).toBeNull();
  });

  it("renders pre-minted iconUrl in NativeAppLogo without RPC and falls back to RPC if direct URL fails", async () => {
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "native_app_icon_url") {
        return {
          ok: true,
          value: {
            assetUrl: {
              relativeUrl: "/api/assets/reminted/native-app-icon.png",
              expiresAt: Date.now() + 300_000,
            },
          },
        };
      }
      return { ok: false };
    });
    const client = makeFakeClient(command);

    const host = mount(
      createElement(
        HostProvider,
        { value: { client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(NativeAppLogo, {
          app: buildNativeAppIconRef({
            bundlePath: "/Applications/Safari.app",
            bundleId: "com.apple.Safari",
            name: "Safari",
          }),
          iconUrl: "/api/assets/preminted/native-app-icon.png",
          fallback: createElement("span", { "data-monitor-fallback": "true" }, "monitor"),
        }),
      ),
    );

    // Pre-minted URL used directly with zero RPCs
    expect(command).not.toHaveBeenCalled();
    const preload = host.querySelector('img[data-native-app-logo-preload="true"]');
    expect(preload?.getAttribute("src")).toContain("/api/assets/preminted/native-app-icon.png");

    // Simulate expired/broken pre-minted URL -> triggers on-demand native_app_icon_url RPC
    act(() => {
      preload?.dispatchEvent(new Event("error"));
    });

    for (let i = 0; i < 6; i += 1) {
      await act(async () => {
        await Promise.resolve();
      });
    }

    expect(command).toHaveBeenCalledTimes(1);
    const remintedPreload = host.querySelector('img[data-native-app-logo-preload="true"]');
    expect(remintedPreload?.getAttribute("src")).toContain("/api/assets/reminted/native-app-icon.png");

    act(() => {
      remintedPreload?.dispatchEvent(new Event("load"));
    });

    expect(host.querySelector('img[data-native-app-logo="true"]')).not.toBeNull();
    expect(host.querySelector('[data-monitor-fallback="true"]')).toBeNull();
  });

  it("keeps MonitorIcon fallback gracefully when host has no native app icon", async () => {
    const client = makeFakeClient(async () => ({ ok: false }));
    const host = mount(
      createElement(
        HostProvider,
        { value: { client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(NativeAppLogo, {
          app: buildNativeAppIconRef({ bundleId: "com.example.Unknown", name: "Unknown" }),
          fallback: createElement("span", { "data-monitor-fallback": "true" }, "monitor"),
        }),
      ),
    );

    for (let i = 0; i < 6; i += 1) {
      await act(async () => {
        await Promise.resolve();
      });
    }

    expect(host.querySelector('[data-monitor-fallback="true"]')).not.toBeNull();
    expect(host.querySelector('img[data-native-app-logo="true"]')).toBeNull();
  });

  it("does not flip-flop when both direct iconUrl and minted URL fail, and ignores untrusted https iconUrl", async () => {
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "native_app_icon_url") {
        return {
          ok: true,
          value: {
            assetUrl: {
              relativeUrl: "/api/assets/broken-minted/native-app-icon.png",
              expiresAt: Date.now() + 300_000,
            },
          },
        };
      }
      return { ok: false };
    });
    const client = makeFakeClient(command);

    const host = mount(
      createElement(
        HostProvider,
        { value: { client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(NativeAppLogo, {
          app: buildNativeAppIconRef({ bundleId: "com.apple.Safari", name: "Safari" }),
          iconUrl: "/api/assets/broken-direct/native-app-icon.png",
          fallback: createElement("span", { "data-monitor-fallback": "true" }, "monitor"),
        }),
      ),
    );

    const directPreload = host.querySelector('img[data-native-app-logo-preload="true"]');
    expect(directPreload?.getAttribute("src")).toContain("/api/assets/broken-direct/native-app-icon.png");

    // Fail direct URL -> mints once
    act(() => {
      directPreload?.dispatchEvent(new Event("error"));
    });
    for (let i = 0; i < 6; i += 1) {
      await act(async () => {
        await Promise.resolve();
      });
    }
    expect(command).toHaveBeenCalledTimes(1);
    const mintedPreload = host.querySelector('img[data-native-app-logo-preload="true"]');
    expect(mintedPreload?.getAttribute("src")).toContain("/api/assets/broken-minted/native-app-icon.png");

    // Fail minted URL too -> must settle cleanly on fallback without flipping back to direct URL
    act(() => {
      mintedPreload?.dispatchEvent(new Event("error"));
    });
    expect(host.querySelector('img[data-native-app-logo-preload="true"]')).toBeNull();
    expect(host.querySelector('img[data-native-app-logo="true"]')).toBeNull();
    expect(host.querySelector('[data-monitor-fallback="true"]')).not.toBeNull();
    expect(command).toHaveBeenCalledTimes(1);

    // Untrusted external https:// iconUrl is ignored (never rendered as <img>)
    const externalHost = mount(
      createElement(
        HostProvider,
        { value: { client: makeFakeClient(async () => ({ ok: false })), now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(NativeAppLogo, {
          app: null,
          iconUrl: "https://evil.example/tracker.png",
          fallback: createElement("span", { "data-monitor-fallback": "true" }, "monitor"),
        }),
      ),
    );
    expect(externalHost.querySelector("img")).toBeNull();
    expect(externalHost.querySelector('[data-monitor-fallback="true"]')).not.toBeNull();
    externalHost.remove();
  });
});
