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
  it("takes the Codex catalog's default model, never a slug the catalog does not list", () => {
    expect(defaultSelection([entry("codex", "codex", [["gpt-6.1-terra"], ["gpt-6.2-astra", true]])])).toEqual({ instanceId: "codex", model: "gpt-6.2-astra" });
    expect(defaultSelection([entry("codex", "codex", [["gpt-6.1-terra"], ["gpt-6.2-sol"]])])).toEqual({ instanceId: "codex", model: "gpt-6.1-terra" });
  });
  it("falls back to another provider when Codex is off or empty, and to the built-in default only before the list arrives", () => {
    expect(defaultSelection([entry("codex", "codex", [["x", true]], false), entry("claudeAgent", "claudeAgent", [["opus", true]])]))
      .toEqual({ instanceId: "claudeAgent", model: "opus" });
    expect(defaultSelection(null)).toEqual(DEFAULT_SELECTION);
  });
  it("finds nothing to run once the list has arrived without an enabled provider that reports a model", () => {
    expect(defaultSelection([])).toBeNull();
    expect(defaultSelection([entry("codex", "codex", [["x", true]], false)])).toBeNull();
    expect(defaultSelection([entry("codex", "codex", [])])).toBeNull();
  });
  it("picks the first enabled ready provider without a Codex-first bias", () => {
    const claudeFirst = [
      entry("claudeAgent", "claudeAgent", [["claude-opus-5-5", true]]),
      entry("codex", "codex", [["gpt-6.1-sol", true]]),
    ];
    expect(defaultSelection(claudeFirst)).toEqual({ instanceId: "claudeAgent", model: "claude-opus-5-5" });

    // A ready non-Codex provider is chosen over a warning/unauthenticated Codex entry.
    const unreadyCodex = {
      ...entry("codex", "codex", [["gpt-6.1-sol", true]]),
      probe: {
        ...entry("codex", "codex", [["gpt-6.1-sol", true]]).probe,
        status: "warning",
      },
    } as unknown as ServerProviderEntry;
    expect(defaultSelection([unreadyCodex, entry("grok", "grok", [["grok-code", true]])])).toEqual({
      instanceId: "grok",
      model: "grok-code",
    });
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
});
