import { ProviderDriverKind, ProviderInstanceId } from "@goat2/contracts";
import { describe, expect, it } from "vitest";

import {
  supportsProviderHome,
  resolveProviderInstanceDisplayName,
  openCodexRouteSummary,
  normalizeProviderAccentColor,
  providerAccentForegroundColor,
  providerInstanceInitials,
  shouldShowInstanceBadge,
} from "./providerInstanceDisplay.ts";

const codex = ProviderDriverKind.make("codex");
const acpRegistry = ProviderDriverKind.make("acpRegistry");

it("uses the typed name, then the automatic name, then the slot", () => {
  const entry = { instanceId: ProviderInstanceId.make("codex-2"), driver: codex };
  expect(resolveProviderInstanceDisplayName(entry)).toBe("Codex 2");
  expect(resolveProviderInstanceDisplayName({ ...entry, accountName: "a•••@example.com" })).toBe("a•••@example.com");
  expect(resolveProviderInstanceDisplayName({ ...entry, displayName: "Work", accountName: "a•••@example.com" })).toBe("Work");
  expect(resolveProviderInstanceDisplayName({ ...entry, displayName: "Codex" })).toBe("Codex 2");
});

describe("providerInstanceInitials", () => {
  it("treats punctuation and camel-case humps as word breaks but keeps apostrophes between letters", () => {
    expect(providerInstanceInitials("Codex (hub)")).toBe("CH");
    expect(providerInstanceInitials("work_codex")).toBe("WC");
    expect(providerInstanceInitials("Sam's Codex")).toBe("SC");
    expect(providerInstanceInitials("Codex 'hub'")).toBe("CH");
    expect(providerInstanceInitials("‘hub’")).toBe("HU");
    expect(providerInstanceInitials("(hub)")).toBe("HU");
    expect(providerInstanceInitials("ClaudeProx")).toBe("CP");
    expect(providerInstanceInitials("ClaudeAPI")).toBe("CA");
    expect(providerInstanceInitials("API")).toBe("AP");
    expect(providerInstanceInitials("ClaudeProx Work")).toBe("CW");
    expect(providerInstanceInitials("(ClaudeProx)")).toBe("CP");
  });

  it("keeps an emoji whole instead of splitting its surrogate pair", () => {
    expect(providerInstanceInitials("😀 Work")).toBe("😀W");
    expect(providerInstanceInitials("😀")).toBe("😀");
  });
});

describe("normalizeProviderAccentColor", () => {
  // regression: #9899 a non-hex accent must not render as the account badge color
  it("rejects a non-hex value", () => {
    expect(normalizeProviderAccentColor("blue")).toBeUndefined();
  });
});

describe("providerAccentForegroundColor", () => {
  it.each([
    ["#b5f23d", "#000000"],
    ["#2563eb", "#ffffff"],
    ["#777777", "#000000"],
  ])("chooses the higher WCAG contrast foreground for %s", (accent, foreground) => {
    expect(providerAccentForegroundColor(accent)).toBe(foreground);
  });
});

describe("shouldShowInstanceBadge", () => {
  it("ignores invalid accent colors for a single account (#24898)", () => {
    const entry = { driverKind: codex, accentColor: "  invalid  ", enabled: true };
    expect(shouldShowInstanceBadge(entry, [entry])).toBe(false);
  });
  it("hides badges for distinct ACP agents sharing the registry driver", () => {
    const mistral = { driverKind: acpRegistry, acpRegistryAgentId: "mistral-vibe", enabled: true };
    const devin = { driverKind: acpRegistry, acpRegistryAgentId: "devin", enabled: true };
    expect(shouldShowInstanceBadge(mistral, [mistral, devin])).toBe(false);
    expect(shouldShowInstanceBadge(devin, [mistral, devin])).toBe(false);
  });

  it("distinguishes registry instances whose agent identity is unavailable", () => {
    const entry = { driverKind: acpRegistry, enabled: true };
    expect(shouldShowInstanceBadge(entry, [entry, { ...entry }])).toBe(true);
  });

  it("shows the badge when the entry has an accent color", () => {
    const entry = { driverKind: codex, accentColor: "#ff8800", enabled: true };
    expect(shouldShowInstanceBadge(entry, [entry])).toBe(true);
  });

  it("shows the badge when two entries share a driver, even without an accent", () => {
    const first = { driverKind: codex, accentColor: undefined, enabled: true };
    const second = { driverKind: codex, accentColor: undefined, enabled: true };
    expect(shouldShowInstanceBadge(first, [first, second])).toBe(true);
  });

  it("ignores disabled siblings for enabled instances while distinguishing historical owners", () => {
    const enabled = { driverKind: codex, enabled: true };
    const disabled = { driverKind: codex, enabled: false };

    expect(shouldShowInstanceBadge(enabled, [enabled, disabled])).toBe(false);
    expect(shouldShowInstanceBadge(disabled, [enabled, disabled])).toBe(true);
    expect(shouldShowInstanceBadge(disabled, [disabled, { ...disabled }])).toBe(true);
    expect(shouldShowInstanceBadge(disabled, [disabled])).toBe(false);
  });
});

describe("OpenCodex Home routing", () => {
  it("keeps the Home route visible beside a custom name", () => {
    expect(
      resolveProviderInstanceDisplayName({
        instanceId: ProviderInstanceId.make("codex_work"),
        driver: codex,
        displayName: "Work",
        codexRoute: { modelRoute: "opencodex", state: "connected" },
      }),
    ).toBe("Work · OpenCodex Home");
  });
  it("does not duplicate the Home suffix", () => {
    expect(
      resolveProviderInstanceDisplayName({
        instanceId: ProviderInstanceId.make("codex_home"),
        driver: codex,
        displayName: "Codex · OpenCodex Home",
        codexRoute: { modelRoute: "opencodex" },
      }),
    ).toBe("Codex · OpenCodex Home");
  });
  it.each([
    ["connected", "Home connected (home-mac)"],
    ["home", "This machine is your OpenCodex Home."],
    ["reconnecting", "Reconnecting to Home…"],
    ["failed", "Home link failed: Login required"],
    ["not_linked", "Not linked to Home."],
    ["not_running", "OpenCodex isn't running on this machine."],
  ] as const)("uses the adopted status copy: %s", (state, copy) => {
    expect(
      openCodexRouteSummary({
        modelRoute: "opencodex",
        state,
        homeLabel: "home-mac",
        reason: "Login required",
      }),
    ).toBe(copy);
  });
  it("shows the actual endpoint with Codex own settings", () => {
    expect(
      openCodexRouteSummary({
        modelRoute: "default",
        effectiveBaseUrl: "http://127.0.0.1:10100/v1",
      }),
    ).toBe("Uses Codex's own settings · http://127.0.0.1:10100/v1");
    expect(openCodexRouteSummary({ modelRoute: "default" })).toContain("Endpoint not verified");
  });
  it("does not infer connected from a missing observation", () => {
    expect(openCodexRouteSummary({ modelRoute: "opencodex" })).toBe(
      "OpenCodex Home status not checked. Check status.",
    );
    expect(openCodexRouteSummary(undefined)).toBeUndefined();
  });
  it("offers Home routing only to the four adapters", () => {
    expect(["codex", "claudeAgent", "opencode", "pi", "cursor"].map(supportsProviderHome)).toEqual([
      true,
      true,
      true,
      true,
      false,
    ]);
  });
});
