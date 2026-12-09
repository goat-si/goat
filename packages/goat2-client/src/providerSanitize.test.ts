import { describe, expect, it } from "vitest";
import {
  droppedProviderFieldsWarning,
  sanitizeProviderAuthFields,
  sanitizeProviderModel,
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
});
