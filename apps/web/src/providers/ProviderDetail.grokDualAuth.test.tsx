// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProviderDetail } from "./ProviderDetail.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-06T12:00:00.000Z");
const AT = "2026-12-06T11:55:00.000Z";

function makePort(callImpl: (method: string, payload: unknown) => Promise<unknown>): HostProviderPort {
  return {
    subscribe: () => () => {},
    onRefused: () => () => {},
    watchState: () => () => {},
    call: callImpl as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

function grokEntry(config: string[] = []): ServerProviderEntry {
  const base = demoProviderEntries(AT).find((entry) => entry.driver === "grok");
  if (!base) {
    throw new Error("expected grok entry in demoProviderEntries");
  }
  return {
    ...base,
    enabled: true,
    config,
  };
}

let activeRoot: Root | null = null;
let activeHost: HTMLDivElement | null = null;

afterEach(() => {
  if (activeRoot) {
    const root = activeRoot;
    act(() => root.unmount());
    activeRoot = null;
  }
  if (activeHost) {
    activeHost.remove();
    activeHost = null;
  }
});

function mountDetail(entry: ServerProviderEntry, port: HostProviderPort): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  act(() => {
    root.render(
      <ProvidersProvider port={port}>
        <ProviderDetail
          entry={entry}
          now={NOW}
          onKeptOff={() => {}}
          onRemoved={() => {}}
          onSelect={() => {}}
        />
      </ProvidersProvider>,
    );
  });
  return container;
}

describe("ProviderDetail Grok Dual-Slot Auth & Private Inference", () => {
  it("shows independent sign-in status for both Unified and Legacy Grok Subscription slots", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const dom = mountDetail(
      grokEntry(["grokSlotUnifiedSignedIn", "grokSlotLegacySubSignedIn", "grokOcxDetected"]),
      makePort(call),
    );

    const unified = dom.querySelector('[data-grok-slot-status="unified"]');
    const legacy = dom.querySelector('[data-grok-slot-status="legacy-sub"]');
    expect(unified?.getAttribute("data-signed-in")).toBe("true");
    expect(unified?.getAttribute("data-active")).toBe("true");
    expect(legacy?.getAttribute("data-signed-in")).toBe("true");
    expect(legacy?.getAttribute("data-active")).toBe("false");
    expect(dom.querySelector("[data-grok-ocx-detected]")).not.toBeNull();
  });

  it("toggles legacy Grok subscription via setProviderInstance without re-login and supports per-slot sign-in", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const dom = mountDetail(grokEntry(["grokSlotUnifiedSignedIn"]), makePort(call));

    const toggle = dom.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Use legacy Grok subscription"]',
    );
    expect(toggle).not.toBeNull();
    expect(toggle?.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      toggle?.click();
    });

    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "grok",
        driver: "grok",
        config: { grokLegacySub: "true" },
      }),
    );

    const legacySignInBtn = dom.querySelector<HTMLButtonElement>(
      'button[data-provider-action="grok-signin-legacy-sub"]',
    );
    expect(legacySignInBtn).not.toBeNull();
    await act(async () => {
      legacySignInBtn?.click();
    });

    expect(call).toHaveBeenCalledWith("providerAuth.start", {
      instanceId: "grok",
      methodId: "grok-legacy-sub-oauth",
    });
  });

  it("toggles Private Inference / Bedrock mode via setProviderInstance", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const dom = mountDetail(grokEntry(["grokLegacySub"]), makePort(call));

    const piToggle = dom.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Private Inference / Bedrock mode"]',
    );
    expect(piToggle).not.toBeNull();
    expect(piToggle?.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      piToggle?.click();
    });

    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "grok",
        driver: "grok",
        config: { grokPrivateInference: "true" },
      }),
    );
  });

  it("signs a Grok slot in through the account flow: a running sign-in is cancelled first", async () => {
    const calls: string[] = [];
    const call = vi.fn().mockImplementation(async (method: string) => {
      calls.push(method);
      return method === "providerAuth.start" ? { flowId: "flow-new", authorizationUrl: null } : {};
    });
    const entry: ServerProviderEntry = {
      ...grokEntry(["grokSlotUnifiedSignedIn"]),
      authFlow: {
        instanceId: "grok",
        phase: "waiting",
        flowId: "flow-old",
        authorizationUrl: null,
        expiresAt: null,
        message: null,
      },
    };
    const dom = mountDetail(entry, makePort(call));
    const unifiedSignIn = dom.querySelector<HTMLButtonElement>(
      'button[data-provider-action="grok-signin-unified"]',
    );
    expect(unifiedSignIn).not.toBeNull();
    await act(async () => {
      unifiedSignIn?.click();
    });
    expect(calls).toEqual(["providerAuth.cancel", "providerAuth.start"]);
    expect(call).toHaveBeenCalledWith("providerAuth.cancel", { instanceId: "grok", flowId: "flow-old" });
    expect(call).toHaveBeenCalledWith("providerAuth.start", { instanceId: "grok", methodId: "grok-unified-oauth" });
  });

  it("does not render Grok dual-slot section for non-Grok providers", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const codex = demoProviderEntries(AT).find((entry) => entry.driver === "codex");
    if (!codex) throw new Error("expected codex entry");
    const dom = mountDetail(codex, makePort(call));
    expect(dom.querySelector('[data-grok-slot-status="unified"]')).toBeNull();
  });
});
