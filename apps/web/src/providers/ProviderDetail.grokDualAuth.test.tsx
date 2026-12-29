// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { click } from "./__tests__/accountsTestHost.tsx";
import { defaultInstanceConfig, DetailView, driverEntry } from "./__tests__/providerFixtures.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-06T12:00:00.000Z");
const AT = "2026-12-06T11:55:00.000Z";

let view: DetailView;
beforeEach(() => { view = new DetailView(NOW); });
afterEach(() => view.cleanup());

const grokEntry = (config: string[] = []): ServerProviderEntry =>
  ({ ...driverEntry(AT, "grok"), enabled: true, config });

describe("ProviderDetail Grok Dual-Slot Auth & Private Inference", () => {
  it("shows independent sign-in status for both Unified and Legacy Grok Subscription slots", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container: dom } = view.mountDetail(
      grokEntry(["grokSlotUnifiedSignedIn", "grokSlotLegacySubSignedIn", "grokOcxDetected"]),
      call,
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
    const { container: dom } = view.mountDetail(grokEntry(["grokSlotUnifiedSignedIn"]), call);

    const toggle = dom.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Use legacy Grok subscription"]',
    );
    expect(toggle).not.toBeNull();
    expect(toggle?.getAttribute("aria-checked")).toBe("false");

    await click(toggle);

    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", defaultInstanceConfig("grok", { grokLegacySub: "true" }));

    const legacySignInBtn = dom.querySelector<HTMLButtonElement>(
      'button[data-provider-action="grok-signin-legacy-sub"]',
    );
    expect(legacySignInBtn).not.toBeNull();
    await click(legacySignInBtn);

    expect(call).toHaveBeenCalledWith("providerAuth.start", {
      instanceId: "grok",
      methodId: "grok-legacy-sub-oauth",
    });
  });

  it("toggles Private Inference / Bedrock mode via setProviderInstance", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container: dom } = view.mountDetail(grokEntry(["grokLegacySub"]), call);

    const piToggle = dom.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Private Inference / Bedrock mode"]',
    );
    expect(piToggle).not.toBeNull();
    expect(piToggle?.getAttribute("aria-checked")).toBe("false");

    await click(piToggle);

    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", defaultInstanceConfig("grok", { grokPrivateInference: "true" }));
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
    const { container: dom } = view.mountDetail(entry, call);
    const unifiedSignIn = dom.querySelector<HTMLButtonElement>(
      'button[data-provider-action="grok-signin-unified"]',
    );
    expect(unifiedSignIn).not.toBeNull();
    await click(unifiedSignIn);
    expect(calls).toEqual(["providerAuth.cancel", "providerAuth.start"]);
    expect(call).toHaveBeenCalledWith("providerAuth.cancel", { instanceId: "grok", flowId: "flow-old" });
    expect(call).toHaveBeenCalledWith("providerAuth.start", { instanceId: "grok", methodId: "grok-unified-oauth" });
  });

  it("does not render Grok dual-slot section for non-Grok providers", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const codex = driverEntry(AT, "codex");
    const { container: dom } = view.mountDetail(codex, call);
    expect(dom.querySelector('[data-grok-slot-status="unified"]')).toBeNull();
  });
});
