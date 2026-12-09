import { describe, expect, it } from "vitest";
import { createDemoHost } from "./demoHost.ts";
import { DEMO_PRESET_NAMES, parseDemoPresets } from "./demoPresets.ts";
import type { FakeHost } from "./fakeHost.ts";

const demoHost = (query: string) => createDemoHost(new URLSearchParams(query), new URLSearchParams(query).get("fake"));

describe("demo presets (?demo=, #4675)", () => {
  it("reads a comma list of known presets in order, once each", () => {
    expect(parseDemoPresets(null)).toEqual({ presets: [], unknown: [] });
    expect(parseDemoPresets("")).toEqual({ presets: [], unknown: [] });
    expect(parseDemoPresets(" lan-off , phones,lan-off")).toEqual({ presets: ["lan-off", "phones"], unknown: [] });
  });

  it("names every unknown preset", () => {
    expect(parseDemoPresets("phones,nope,Lan")).toEqual({ presets: ["phones"], unknown: ["nope", "Lan"] });
  });

  it("refuses an unknown preset with the valid names, never the default state", () => {
    expect(() => demoHost("fake=1&demo=lan,nope")).toThrow(/Unknown demo preset "nope".*phones/);
  });

  it("refuses presets that would hide each other or the scene's own fleet", () => {
    expect(() => demoHost("fake=1&demo=fleet,identity-alerts")).toThrow('Demo presets "fleet" and "identity-alerts" cannot be combined');
    expect(() => demoHost("fake=1&demo=lan,lan-off")).toThrow(/cannot be combined/);
    expect(() => demoHost("fake=1&demo=phones,phone-scan")).toThrow(/cannot be combined/);
    expect(() => demoHost("fake=machine-picker&demo=fleet-rows")).toThrow('cannot be used on the "machine-picker" scene');
    expect(() => demoHost("fake=machine-picker&demo=lan,phones")).not.toThrow();
  });

  it("needs a ?fake= scene", () => {
    expect(() => createDemoHost(new URLSearchParams("demo=phones"), null)).toThrow(/need a fake host scene/);
    expect(() => createDemoHost(new URLSearchParams("demo="), null)).not.toThrow();
  });

  it("puts the demo host into the preset's state", () => {
    expect(DEMO_PRESET_NAMES).toContain("lan-off");
    const plain = demoHost("fake=1").rawTransport as FakeHost;
    const lanOff = demoHost("fake=1&demo=lan-off").rawTransport as FakeHost;
    const lanOn = demoHost("fake=1&demo=lan").rawTransport as FakeHost;
    expect(plain.settingsSnapshot().lanConnections).not.toBe(false);
    expect(lanOff.settingsSnapshot().lanConnections).toBe(false);
    expect(lanOn.settingsSnapshot().lanConnections).not.toBe(false);
  });
});
