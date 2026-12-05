import { describe, expect, it } from "vite-plus/test";
import { ProviderDriverKind } from "@goat/contracts";

import {
  PLAN_MODE_ENABLED,
  resolveLegacyPlanModeEnabled,
  resolvePendingTaskInteractionMode,
  resolveProviderInteractionMode,
} from "./legacy-plan-mode";

// Owner 2026-12-05: Plan mode is off on every surface. A saved Plan preference, draft, queued message or thread
// resolves to default, so nothing the phone sends asks the host for Plan.
describe("Plan mode switch (off)", () => {
  const codex = { driver: ProviderDriverKind.make("codex"), showInteractionModeToggle: true };

  it("is off", () => {
    expect(PLAN_MODE_ENABLED).toBe(false);
  });

  it("ignores a saved Plan Mode preference", () => {
    expect(resolveLegacyPlanModeEnabled({ loaded: true, preference: true })).toBe(false);
  });

  it("resolves a plan draft, queued message or saved plan thread to default", () => {
    expect(resolveProviderInteractionMode(codex, "plan")).toBe("default");
    for (const preferenceLoaded of [false, true]) {
      expect(
        resolvePendingTaskInteractionMode({
          preferenceLoaded,
          planModeEnabled: true,
          draftInteractionMode: "plan",
          queuedInteractionMode: "plan",
          provider: codex,
        }),
      ).toBe("default");
    }
  });
});

