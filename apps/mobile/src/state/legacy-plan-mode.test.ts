import { describe, expect, it, vi } from "vite-plus/test";
import { ProviderDriverKind } from "@goat/contracts";

const planSwitch = vi.hoisted(() => ({ on: false }));
vi.mock("@goat/client-runtime/goat2/plan-mode-switch", () => ({
  get GOAT2_PLAN_MODE_ENABLED() {
    return planSwitch.on;
  },
}));

import { PLAN_MODE_ENABLED, providerOffersPlan, resolveProviderInteractionMode } from "./legacy-plan-mode";

const codex = { driver: ProviderDriverKind.make("codex"), showInteractionModeToggle: true };

// Owner 2026-12-05: Plan mode is off on every surface. A Plan draft, queued message or saved Plan thread resolves to
// default, so nothing the phone sends asks the host for Plan.
describe("Plan mode switch (off)", () => {
  it("is off", async () => {
    const actual = await vi.importActual<typeof import("@goat/client-runtime/goat2/plan-mode-switch")>(
      "@goat/client-runtime/goat2/plan-mode-switch",
    );
    expect(actual.GOAT2_PLAN_MODE_ENABLED).toBe(false);
    expect(PLAN_MODE_ENABLED).toBe(false);
  });

  it("offers Plan for no provider and resolves a Plan draft to default", () => {
    expect(providerOffersPlan(codex)).toBe(false);
    expect(resolveProviderInteractionMode(codex, "plan")).toBe("default");
  });
});

// Switch on: Plan follows the host's per-provider capability (ServerProviderEntry.planMode).
describe("Plan mode switch (on)", () => {
  it("offers Plan only for a provider the host says supports it", () => {
    planSwitch.on = true;
    try {
      expect(PLAN_MODE_ENABLED).toBe(true);
      expect(providerOffersPlan(codex)).toBe(true);
      expect(resolveProviderInteractionMode(codex, "plan")).toBe("plan");
      expect(resolveProviderInteractionMode(codex, undefined)).toBe("default");
      for (const provider of [{}, { showInteractionModeToggle: false }, null, undefined]) {
        expect(providerOffersPlan(provider)).toBe(false);
        expect(resolveProviderInteractionMode(provider, "plan")).toBe("default");
      }
    } finally {
      planSwitch.on = false;
    }
  });
});
