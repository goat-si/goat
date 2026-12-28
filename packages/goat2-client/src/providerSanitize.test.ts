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

  it("preserves valid videoInput capabilities and drops only malformed videoInput", () => {
    const validDropped: DroppedProviderFields = [];
    const valid = sanitizeProviderModel(
      {
        slug: "gemini-4-neon",
        name: "Gemini 4 Neon",
        isCustom: false,
        capabilities: {
          optionDescriptors: [],
          videoInput: {
            maxBytes: 20 * 1024 * 1024,
            maxTotalBytes: 30 * 1024 * 1024,
            mimeTypes: ["video/mp4", "video/webm"],
          },
        },
      },
      validDropped,
    );
    expect(valid?.capabilities?.videoInput).toEqual({
      maxBytes: 20 * 1024 * 1024,
      maxTotalBytes: 30 * 1024 * 1024,
      mimeTypes: ["video/mp4", "video/webm"],
    });
    expect(validDropped).toEqual([]);

    const malformedDropped: DroppedProviderFields = [];
    const malformed = sanitizeProviderModel(
      {
        slug: "gemini-4-neon",
        name: "Gemini 4 Neon",
        isCustom: false,
        capabilities: {
          optionDescriptors: [],
          videoInput: {
            maxBytes: 0,
            maxTotalBytes: 100,
            mimeTypes: ["video/mp4"],
          },
        },
      },
      malformedDropped,
    );
    expect(malformed?.slug).toBe("gemini-4-neon");
    expect(malformed?.capabilities?.videoInput).toBeUndefined();
    expect(malformedDropped).toContain("models.capabilities.videoInput");
  });

  it("preserves valid audioInput capabilities and drops only malformed audioInput", () => {
    const validDropped: DroppedProviderFields = [];
    const valid = sanitizeProviderModel(
      {
        slug: "gpt-6.3-astra",
        name: "GPT-6.3-Astra",
        isCustom: false,
        capabilities: {
          optionDescriptors: [],
          audioInput: {
            maxBytes: 50 * 1024 * 1024,
            maxTotalBytes: 50 * 1024 * 1024,
            mimeTypes: ["audio/wav", "audio/mpeg", "audio/mp4", "audio/webm", "audio/ogg"],
          },
        },
      },
      validDropped,
    );
    expect(valid?.capabilities?.audioInput).toEqual({
      maxBytes: 50 * 1024 * 1024,
      maxTotalBytes: 50 * 1024 * 1024,
      mimeTypes: ["audio/wav", "audio/mpeg", "audio/mp4", "audio/webm", "audio/ogg"],
    });
    expect(validDropped).toEqual([]);

    const malformedDropped: DroppedProviderFields = [];
    const malformed = sanitizeProviderModel(
      {
        slug: "gpt-6.3-astra",
        name: "GPT-6.3-Astra",
        isCustom: false,
        capabilities: {
          optionDescriptors: [],
          audioInput: {
            maxBytes: 12.5,
            maxTotalBytes: 100,
            mimeTypes: ["audio/wav"],
          },
        },
      },
      malformedDropped,
    );
    expect(malformed?.slug).toBe("gpt-6.3-astra");
    expect(malformed?.capabilities?.audioInput).toBeUndefined();
    expect(malformedDropped).toContain("models.capabilities.audioInput");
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
