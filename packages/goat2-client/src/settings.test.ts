import { describe, expect, it } from "vitest";
import hostSettingsFileSchema from "@goat2/contracts-rs/schema/HostSettingsFile.schema.json" with { type: "json" };
import {
  DEFAULT_HOST_SETTINGS,
  HOST_SETTINGS_ABSENT_BY_DEFAULT,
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
