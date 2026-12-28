import { describe, expect, it } from "vitest";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import {
  includeActiveRuntimeMode,
  resolveProviderSupportedRuntimeModes,
} from "./providerExecutionModes.ts";

describe("resolveProviderSupportedRuntimeModes", () => {
  it("reads capabilityManifest.supportedRuntimeModes for Aside and ACP drivers instead of falling back to the static map", () => {
    const asideEntry = {
      instanceId: "aside",
      driver: "aside",
      capabilityManifest: {
        supportedRuntimeModes: ["approval-required", "full-access"],
      },
      probe: { models: [] },
    } as unknown as ServerProviderEntry;

    expect(
      resolveProviderSupportedRuntimeModes({
        providerDriver: "aside",
        providerEntry: asideEntry,
      }),
    ).toEqual(["approval-required", "full-access"]);

    const acpEntry = {
      instanceId: "acp:goose",
      driver: "acpRegistry",
      capabilityManifest: {
        supportedRuntimeModes: ["approval-required", "auto-accept-edits"],
      },
      probe: { models: [] },
    } as unknown as ServerProviderEntry;

    expect(
      resolveProviderSupportedRuntimeModes({
        providerDriver: "acpRegistry",
        providerEntry: acpEntry,
      }),
    ).toEqual(["approval-required", "auto-accept-edits"]);
  });

  it("prioritizes explicit prop > capabilityManifest > legacy entry/probe fields > static driver matrix", () => {
    const entryWithBoth = {
      instanceId: "codex",
      driver: "codex",
      capabilityManifest: {
        supportedRuntimeModes: ["approval-required", "auto"],
      },
      supportedRuntimeModes: ["full-access"],
      probe: { supportedRuntimeModes: ["auto-accept-edits"], models: [] },
    } as unknown as ServerProviderEntry;

    expect(
      resolveProviderSupportedRuntimeModes({
        supportedRuntimeModes: ["full-access"],
        providerEntry: entryWithBoth,
      }),
    ).toEqual(["full-access"]);

    expect(
      resolveProviderSupportedRuntimeModes({
        providerEntry: entryWithBoth,
      }),
    ).toEqual(["approval-required", "auto"]);
  });

  it("falls back safely when capabilityManifest.supportedRuntimeModes is empty or contains unknown entries", () => {
    const emptyManifest = {
      instanceId: "muse",
      driver: "muse",
      capabilityManifest: {
        supportedRuntimeModes: ["unknown-future-mode"],
      },
      probe: { models: [] },
    } as unknown as ServerProviderEntry;

    expect(
      resolveProviderSupportedRuntimeModes({
        providerEntry: emptyManifest,
      }),
    ).toEqual(["approval-required", "full-access"]);
  });

  it("preserves the active runtime mode in selectable options when outside the supported set", () => {
    expect(includeActiveRuntimeMode("full-access", ["approval-required"])).toEqual([
      "approval-required",
      "full-access",
    ]);
  });
});
