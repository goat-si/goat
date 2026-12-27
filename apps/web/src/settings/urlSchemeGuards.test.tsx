// @vitest-environment jsdom
import type { ConnectorsSnapshot, StarterCatalogEntry } from "@goat2/contracts-rs";
import { EnvironmentId } from "@goat2/contracts";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { V1I18n } from "../i18n.tsx";

const mocks = vi.hoisted(() => ({
  localApiOverride: undefined as { shell: { openExternal: ReturnType<typeof vi.fn> } } | null | undefined,
  openExternalUrlReject: false,
}));

vi.mock("../localApi.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../localApi.ts")>();
  return {
    ...actual,
    readLocalApi: () =>
      mocks.localApiOverride !== undefined ? (mocks.localApiOverride ?? undefined) : actual.readLocalApi(),
  };
});

vi.mock("../surfaces.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../surfaces.ts")>();
  return {
    ...actual,
    openExternalUrl: async (url: string) => {
      if (mocks.openExternalUrlReject) throw new Error("bridge failed");
      return actual.openExternalUrl(url);
    },
  };
});

import { openEnvironmentUrlExternally } from "../browser/openEnvironmentUrl.ts";
import { openExternalUrl } from "../surfaces.shell.ts";
import { openSafeChannelUrl } from "./ChannelCommonParts.tsx";
import { ConnectorsHubSection, safeSameOriginSettingsPath } from "./connectors/ConnectorsHubSection.tsx";
import { StarterCatalogDialog } from "./connectors/StarterCatalogDialog.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

beforeEach(() => {
  mocks.localApiOverride = undefined;
  mocks.openExternalUrlReject = false;
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  mocks.localApiOverride = undefined;
  mocks.openExternalUrlReject = false;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("P1-6: URL scheme & navigation bypass guards", () => {
  it("openSafeChannelUrl validates safeHttpUrl upfront and never opens raw unsafe URL in .catch() fallback", async () => {
    const windowOpen = vi.spyOn(window, "open").mockReturnValue(null);
    mocks.openExternalUrlReject = true;

    for (const bad of [
      "javascript:alert(1)",
      "file:///etc/passwd",
      "data:text/html,<script>alert(1)</script>",
      "https://user:pass@evil.example/oauth",
      "vbscript:msgbox(1)",
    ]) {
      openSafeChannelUrl(bad);
    }
    await Promise.resolve();
    await Promise.resolve();
    expect(windowOpen).not.toHaveBeenCalled();

    // Valid https URL falls back cleanly to window.open with safe normalized URL when openExternalUrl rejects
    openSafeChannelUrl("https://slack.com/oauth/v2/authorize");
    await Promise.resolve();
    await Promise.resolve();
    expect(windowOpen).toHaveBeenCalledWith(
      "https://slack.com/oauth/v2/authorize",
      "_blank",
      "noopener,noreferrer",
    );
  });

  it("openEnvironmentUrlExternally and surfaces.shell openExternalUrl enforce safeHttpUrl even without localApi", async () => {
    const windowOpen = vi.spyOn(window, "open").mockReturnValue(null);
    mocks.localApiOverride = null;
    const envId = EnvironmentId.make("env-1");

    for (const bad of ["javascript:alert(1)", "file:///etc/passwd", "data:text/html,hi", "vbscript:x"]) {
      await expect(openEnvironmentUrlExternally(envId, bad)).rejects.toThrow();
      await expect(openExternalUrl(bad)).rejects.toThrow();
    }
    expect(windowOpen).not.toHaveBeenCalled();

    await openEnvironmentUrlExternally(envId, "https://example.com/docs");
    expect(windowOpen).toHaveBeenCalledWith("https://example.com/docs", "_blank", "noopener,noreferrer");
  });

  it("safeSameOriginSettingsPath rejects dot-segment double-slash normalization, protocol-relative, backslash, and scheme bypasses", () => {
    for (const bad of [
      "",
      "//evil.example",
      "/..//evil.example",
      "/a/..//evil.example",
      "/\\evil.example",
      "https://evil.example/settings",
      "javascript:alert(1)",
      "/settings\n/evil",
      "/settings/bots channels",
    ]) {
      expect(safeSameOriginSettingsPath(bad), `rejected: ${JSON.stringify(bad)}`).toBeNull();
    }
    expect(safeSameOriginSettingsPath("/settings/bots-channels?channel=slack")).toBe(
      "/settings/bots-channels?channel=slack",
    );
  });

  it("ConnectorsHubSection rejects non-same-origin, protocol-relative, and scheme settingsPath values", async () => {
    const assignSpy = vi.fn();
    const origLocation = window.location;
    Object.defineProperty(window, "location", {
      configurable: true,
      value: { ...origLocation, origin: "http://localhost", href: "http://localhost/", assign: assignSpy },
    });

    const snapshot = {
      machineId: "local",
      isLocal: true,
      botConnectorScopesSupported: true,
      needsReauthOrDisconnectPurge: [],
      googleDisconnectPurgeSupported: false,
      googleDataPendingPurge: [],
      connectors: [],
      catalog: [],
      channels: [
        { platform: "slack", displayName: "Slack", connected: true, settingsPath: "javascript:alert(1)" },
        { platform: "discord", displayName: "Discord", connected: false, settingsPath: "//evil.example/phish" },
        { platform: "telegram", displayName: "Telegram", connected: false, settingsPath: "/settings/bots-channels?channel=telegram" },
      ],
      standingGrants: [],
      toolTiers: [],
      botReadOnlyAllows: [],
      connectorTools: {},
      pendingApprovals: [],
    } as unknown as ConnectorsSnapshot;

    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(JSON.stringify(snapshot), { status: 200, headers: { "content-type": "application/json" } }),
    );

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
      Object.defineProperty(window, "location", { configurable: true, value: origLocation });
    };

    await act(async () => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(ConnectorsHubSection, { remoteMachineId: null, targetLabel: "This Mac", isLive: true }),
        ),
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    act(() => host.querySelector<HTMLButtonElement>('[data-connector-channel-open="slack"]')?.click());
    act(() => host.querySelector<HTMLButtonElement>('[data-connector-channel-open="discord"]')?.click());
    expect(assignSpy).not.toHaveBeenCalled();

    act(() => host.querySelector<HTMLButtonElement>('[data-connector-channel-open="telegram"]')?.click());
    expect(assignSpy).toHaveBeenCalledTimes(1);
    expect(assignSpy).toHaveBeenCalledWith("/settings/bots-channels?channel=telegram");
  });

  it("StarterCatalogDialog encodes platform with encodeURIComponent in window.location.assign", async () => {
    const assignSpy = vi.fn();
    const origLocation = window.location;
    Object.defineProperty(window, "location", {
      configurable: true,
      value: { ...origLocation, origin: "http://localhost", href: "http://localhost/", assign: assignSpy },
    });

    const entry = {
      id: "slack",
      displayName: "Slack",
      category: "first_party_channel",
      tier: "tier1_mcp",
      availability: "ready",
      authMode: "first_party_channel",
      requiresAppRegistration: false,
      description: "Slack channel",
      transport: "builtin",
      oauthSupported: false,
      byoClientIdSupported: false,
      requiresDraftToSendApproval: false,
      macosOnly: false,
      channelPlatform: "slack&redirect=https://evil.example#frag",
    } as unknown as StarterCatalogEntry;

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
      Object.defineProperty(window, "location", { configurable: true, value: origLocation });
    };

    await act(async () => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(StarterCatalogDialog, {
            open: true,
            onOpenChange: vi.fn(),
            catalog: [entry],
            installedIds: new Set<string>(),
            remoteMachineId: null,
            busyKey: null,
          }),
        ),
      );
    });

    // Type "slack" in search so first_party_channel entry becomes visible
    const input = document.querySelector<HTMLInputElement>("[data-connector-catalog-dialog] input");
    expect(input).not.toBeNull();
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "slack");
      input?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    act(() => document.querySelector<HTMLButtonElement>('[data-catalog-open-builtin="slack"]')?.click());
    expect(assignSpy).toHaveBeenCalledTimes(1);
    expect(assignSpy).toHaveBeenCalledWith(
      `/settings/bots-channels?channel=${encodeURIComponent("slack&redirect=https://evil.example#frag")}`,
    );
  });
});
