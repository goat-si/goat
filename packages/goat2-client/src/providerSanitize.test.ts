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
});
