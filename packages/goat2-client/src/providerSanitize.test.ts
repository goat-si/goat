import { describe, expect, it } from "vitest";
import {
  droppedProviderFieldsWarning,
  sanitizeProviderAuthFields,
  sanitizeProviderModel,
  sanitizeProviderModelSource,
  sanitizeProviderSkill,
  sanitizeProviderSlashCommand,
  type DroppedProviderFields,
} from "./providerSanitize.ts";

// Before the web host feed, the web v1 seam and the phone shared this module, the web dropped wrong-typed optional
// booleans, lists and objects without naming them, while the phone named them. The values are the same either way;
// every client now names them in its one warning.
describe("providerSanitize", () => {
  it("drops wrong-typed optional fields and names each one in the entry's single warning", () => {
    const dropped: DroppedProviderFields = [];
    const auth = sanitizeProviderAuthFields({ email: " a@b.c ", canLogout: "yes", subscriptionSharing: 1 }, dropped);
    const model = sanitizeProviderModel(
      {
        slug: "m",
        name: " ",
        isCustom: false,
        aliases: "m2",
        capabilities: {
          optionDescriptors: [{ type: "boolean", id: "fast", label: "Fast", currentValue: "on" }],
        },
      },
      dropped,
    );
    const command = sanitizeProviderSlashCommand({ name: "review", input: "hint" }, dropped);

    expect(auth).toEqual({ email: "a@b.c" });
    expect(model).toEqual({
      slug: "m",
      name: "m",
      isCustom: false,
      capabilities: { optionDescriptors: [{ type: "boolean", id: "fast", label: "Fast" }] },
    });
    expect(command).toEqual({ name: "review" });
    expect(droppedProviderFieldsWarning("codex\u0000x", dropped)).toBe(
      "[goat2] Dropped invalid optional field(s) on provider codex x (auth.canLogout, auth.subscriptionSharing, " +
        "models.name, models.aliases, models.capabilities.optionDescriptors.currentValue, slashCommands.input)",
    );
    expect(droppedProviderFieldsWarning("codex", [])).toBeNull();
  });

  it("sanitizes providerSources, clamps remainingPercent, and drops malformed sources", () => {
    const dropped: DroppedProviderFields = [];
    expect(
      sanitizeProviderModelSource(
        { id: "aside", label: "Aside Free", status: "100%", remainingPercent: 100, available: true },
        dropped,
      ),
    ).toEqual({ id: "aside", label: "Aside Free", status: "100%", remainingPercent: 100, available: true });
    expect(dropped).toEqual([]);

    expect(
      sanitizeProviderModelSource({ id: "", label: "Bad", available: true }, dropped),
    ).toBeNull();
    expect(dropped).toContain("providerSources");
  });

  it("keeps a skill's harness metadata and reads a source from a newer host as agents", () => {
    const dropped: DroppedProviderFields = [];
    const skill = {
      name: "lint",
      path: "/skills/lint",
      enabled: true,
      source: "builtin",
      harnessId: "grok",
      alsoIn: ["codex", "claude"],
      alsoInHarnesses: ["codex", "claude", "pi"],
      pluginName: "quality-tools",
      aliases: ["quality-tools:lint"],
    };
    expect(sanitizeProviderSkill(skill, dropped)).toEqual(skill);
    expect(sanitizeProviderSkill({ ...skill, source: "mars", alsoIn: ["mars", "agents", "codex"] }, dropped)).toMatchObject({
      source: "agents",
      alsoIn: ["codex"],
    });
    expect(dropped).toEqual([]);

    const legacy = { name: "lint", path: "/skills/lint", enabled: true };
    expect(sanitizeProviderSkill(legacy, dropped)).toEqual(legacy);
    expect(sanitizeProviderSkill({ ...legacy, source: 7, harnessId: " ", alsoIn: "codex", alsoInHarnesses: 1 }, dropped)).toEqual(legacy);
    expect(dropped).toEqual(["skills.source", "skills.harnessId", "skills.alsoIn", "skills.alsoInHarnesses"]);
  });
});
