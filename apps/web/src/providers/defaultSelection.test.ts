// defaultSelection (ModelChip.tsx): what a new thread or bot runs until the person picks.
import { describe, expect, it } from "vitest";
import { DEFAULT_SELECTION, defaultSelection, modelsLoadingReason, noModelReason, startableSelection } from "./ModelChip.tsx";
import type { ServerProviderEntry } from "./wire.ts";

const entry = (instanceId: string, driver: string, slugs: Array<[string, boolean?]>, enabled = true) => ({
  instanceId, driver, enabled,
  probe: { installed: true, version: null, status: "ready", auth: { status: "authenticated" }, checkedAt: "2026-11-30T00:00:00.000Z",
    models: slugs.map(([slug, isDefault]) => ({ slug, name: slug, isCustom: false, ...(isDefault ? { isDefault: true } : {}), capabilities: null })) },
}) as unknown as ServerProviderEntry;

describe("defaultSelection", () => {
  it("leaves a fresh selection empty while loading and after catalog discovery", () => {
    expect(defaultSelection(null)).toBeNull();
    expect(defaultSelection([entry("codex", "codex", [["gpt-6.1-terra", true]])])).toBeNull();
  });

});

describe("startableSelection", () => {
  const list = [entry("codex", "codex", [["gpt-6.1-terra", true]]), entry("cursor", "cursor", [["composer-2"]], false)];
  it("starts only on a model an enabled provider lists now", () => {
    expect(startableSelection({ instanceId: "codex", model: "gpt-6.1-terra" }, list, null)).toEqual({ ok: true, selection: { instanceId: "codex", model: "gpt-6.1-terra" } });
    expect(startableSelection({ instanceId: "codex", model: "gpt-6.1-sol" }, list, null)).toMatchObject({ ok: false });
    expect(startableSelection({ instanceId: "cursor", model: "composer-2" }, list, null)).toMatchObject({ ok: false }); // turned off since the pick
    expect(startableSelection(null, list, null)).toEqual({ ok: false, reason: noModelReason });
  });
  it("refuses a missing CLI even when its fallback catalog lists the selected model", () => {
    const fx = entry("fx", "fx", [["default"]]);
    const missing = { ...fx, probe: { ...fx.probe, installed: false, status: "error" as const } };
    expect(startableSelection({ instanceId: "fx", model: "default" }, [missing], null)).toMatchObject({ ok: false });
  });
  it("waits for the provider list; a host that refused it decides itself", () => {
    expect(startableSelection(DEFAULT_SELECTION, null, null)).toEqual({ ok: false, reason: modelsLoadingReason });
    expect(startableSelection(DEFAULT_SELECTION, null, "not_available")).toEqual({ ok: true, selection: DEFAULT_SELECTION });
  });
  it("resolves catalog model aliases such as antigravity-default", () => {
    const antigravity = {
      instanceId: "antigravity",
      driver: "antigravity",
      enabled: true,
      probe: {
        installed: true,
        version: "1.6.0",
        status: "ready",
        auth: { status: "authenticated" },
        checkedAt: "2026-12-01T00:00:00.000Z",
        models: [
          {
            slug: "gemini-4-neon",
            name: "Gemini 4 Neon",
            aliases: ["antigravity-default"],
            isCustom: false,
            isDefault: true,
            capabilities: null,
          },
          {
            slug: "gemini-4-carbon",
            name: "Gemini 4 Carbon",
            isCustom: false,
            capabilities: null,
          },
        ],
      },
    } as unknown as ServerProviderEntry;
    expect(startableSelection({ instanceId: "antigravity", model: "antigravity-default" }, [antigravity], null)).toEqual({
      ok: true,
      selection: { instanceId: "antigravity", model: "antigravity-default" },
    });
  });

  it("refuses installed providers that need sign-in, expired auth, or repair (P1-AUTH-02)", () => {
    const loggedOutPi = {
      ...entry("pi", "pi", [["default", true]]),
      probe: {
        ...entry("pi", "pi", [["default", true]]).probe,
        status: "warning" as const,
        auth: { status: "unauthenticated" as const },
      },
    } as unknown as ServerProviderEntry;
    const expiredClaude = {
      ...entry("claudeAgent", "claudeAgent", [["claude-sonnet-5-5", true]]),
      probe: {
        ...entry("claudeAgent", "claudeAgent", [["claude-sonnet-5-5", true]]).probe,
        status: "warning" as const,
        auth: { status: "authenticated" as const, expired: true },
      },
    } as unknown as ServerProviderEntry;
    const brokenCodex = {
      ...entry("codex", "codex", [["gpt-6.1-terra", true]]),
      probe: {
        ...entry("codex", "codex", [["gpt-6.1-terra", true]]).probe,
        status: "error" as const,
        auth: { status: "unknown" as const },
      },
    } as unknown as ServerProviderEntry;

    const installingCursor = {
      ...entry("cursor", "cursor", [["default", true]]),
      install: { driver: "cursor", phase: "downloading" as const, operationId: "op-1", downloadedBytes: 10, totalBytes: 100 },
      probe: {
        ...entry("cursor", "cursor", [["default", true]]).probe,
        installed: false,
        status: "warning" as const,
        auth: { status: "unknown" as const },
      },
    } as unknown as ServerProviderEntry;

    expect(startableSelection({ instanceId: "pi", model: "default" }, [loggedOutPi], null)).toMatchObject({ ok: false });
    expect(startableSelection({ instanceId: "claudeAgent", model: "claude-sonnet-5-5" }, [expiredClaude], null)).toMatchObject({ ok: false });
    expect(startableSelection({ instanceId: "codex", model: "gpt-6.1-terra" }, [brokenCodex], null)).toMatchObject({ ok: false });
    expect(startableSelection({ instanceId: "cursor", model: "default" }, [installingCursor], null)).toMatchObject({ ok: false });
  });
});
