import { describe, expect, it } from "vitest";
import type { HostSettings } from "@goat2/contracts-rs";
import hostSettingsFileSchema from "@goat2/contracts-rs/schema/HostSettingsFile.schema.json" with { type: "json" };
import {
  DEFAULT_HOST_SETTINGS,
  HOST_SETTINGS_ABSENT_BY_DEFAULT,
  effectiveAutomaticAccountSwitching,
  effectiveComputerUseEnabled,
  effectiveRunningSessionSwitchPolicy,
  isBuiltInSkillDisabled,
  nextDisabledBuiltInSkills,
} from "./settings.ts";

// The schema is generated from crates/goat2-contracts (codegen.rs) and carries each field's serde
// default, the value the host reads for a missing field. A Rust-side test that pins
// HostSettings::default() to these schema defaults belongs in goat2-contracts (follow-up); until
// then a change made only to the manual Default impl is not caught here.
const rustHostSettings = (
  hostSettingsFileSchema as unknown as {
    $defs: { HostSettings: { properties: Record<string, { default?: unknown }> } };
  }
).$defs.HostSettings.properties;

function rustDefaults(): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, prop] of Object.entries(rustHostSettings)) {
    if (prop.default !== undefined) out[key] = prop.default;
  }
  return out;
}

describe("DEFAULT_HOST_SETTINGS", () => {
  it("sets computerUseEnabled true like Rust", () => {
    expect(DEFAULT_HOST_SETTINGS.computerUseEnabled).toBe(true);
  });

  it("equals HostSettings::default() from the generated schema", () => {
    expect(DEFAULT_HOST_SETTINGS).toEqual(rustDefaults());
  });

  it("lists exactly the Rust fields that have no serialized default as absent", () => {
    const absent = Object.keys(rustHostSettings).filter(
      (key) => rustHostSettings[key]?.default === undefined,
    );
    expect([...absent].sort()).toEqual([...HOST_SETTINGS_ABSENT_BY_DEFAULT].sort());
    for (const key of HOST_SETTINGS_ABSENT_BY_DEFAULT) {
      expect(key in DEFAULT_HOST_SETTINGS).toBe(false);
    }
  });
});

describe("effectiveComputerUseEnabled", () => {
  it("reads an absent flag as true, like an older settings file on the host", () => {
    expect(effectiveComputerUseEnabled({})).toBe(true);
    expect(effectiveComputerUseEnabled({ computerUseEnabled: true })).toBe(true);
    expect(effectiveComputerUseEnabled({ computerUseEnabled: false })).toBe(false);
  });
});

describe("effectiveAutomaticAccountSwitching", () => {
  it("is on while the host leaves it out and off only when a person turned it off", () => {
    expect(effectiveAutomaticAccountSwitching(DEFAULT_HOST_SETTINGS)).toBe(true);
    expect(effectiveAutomaticAccountSwitching({ automaticAccountSwitching: true })).toBe(true);
    expect(effectiveAutomaticAccountSwitching({ automaticAccountSwitching: false })).toBe(false);
  });
});

describe("effectiveRunningSessionSwitchPolicy", () => {
  it("moves threads while nobody chose, and keeps every choice", () => {
    expect(effectiveRunningSessionSwitchPolicy(DEFAULT_HOST_SETTINGS)).toBe("restart");
    for (const chosen of ["ask", "restart", "keep"] as const) {
      expect(effectiveRunningSessionSwitchPolicy({ runningSessionSwitchPolicy: chosen })).toBe(chosen);
    }
  });
});

describe("built-in skill toggles", () => {
  const settings = (disabledBuiltInSkills: string[]): Pick<HostSettings, "disabledBuiltInSkills"> => ({
    disabledBuiltInSkills,
  });

  it("reports a skill disabled only when the host lists it", () => {
    expect(isBuiltInSkillDisabled(settings(["goat-docs"]), "goat-docs")).toBe(true);
    expect(isBuiltInSkillDisabled(settings(["goat-docs"]), "browser")).toBe(false);
    expect(isBuiltInSkillDisabled(settings([]), "goat-docs")).toBe(false);
  });

  it("disabling appends once and keeps the existing order", () => {
    expect(nextDisabledBuiltInSkills(["browser"], "goat-docs", false)).toEqual(["browser", "goat-docs"]);
    expect(nextDisabledBuiltInSkills(["goat-docs", "browser"], "goat-docs", false)).toEqual([
      "goat-docs",
      "browser",
    ]);
  });

  it("enabling removes every copy of the name", () => {
    expect(nextDisabledBuiltInSkills(["goat-docs", "browser", "goat-docs"], "goat-docs", true)).toEqual([
      "browser",
    ]);
    expect(nextDisabledBuiltInSkills(["browser"], "goat-docs", true)).toEqual(["browser"]);
  });

  it("keeps names this client does not know and drops duplicates", () => {
    expect(
      nextDisabledBuiltInSkills(["future-skill", "browser", "future-skill"], "screen-code", false),
    ).toEqual(["future-skill", "browser", "screen-code"]);
  });

  it("never mutates the current list", () => {
    const current = Object.freeze(["browser"]);
    expect(nextDisabledBuiltInSkills(current, "goat-docs", false)).toEqual(["browser", "goat-docs"]);
    expect(current).toEqual(["browser"]);
  });
});
