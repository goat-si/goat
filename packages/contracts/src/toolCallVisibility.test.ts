import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";
import { ClientSettingsSchema, DEFAULT_CLIENT_SETTINGS } from "./settings.ts";

const decode = Schema.decodeUnknownSync(ClientSettingsSchema);
const encode = Schema.encodeSync(ClientSettingsSchema);

describe("tool-call visibility client setting", () => {
  it("defaults to showing every tool call, also for settings stored before the setting", () => {
    expect(DEFAULT_CLIENT_SETTINGS.toolCallVisibility).toBe("showAll");
    const stored = { ...encode(DEFAULT_CLIENT_SETTINGS) } as Record<string, unknown>;
    delete stored.toolCallVisibility;
    expect(decode(stored).toolCallVisibility).toBe("showAll");
  });

  it("keeps other settings when a newer client stored an unknown visibility", () => {
    const stored = {
      ...encode({ ...DEFAULT_CLIENT_SETTINGS, chatWidth: "wide" }),
      toolCallVisibility: "summaries",
    };
    const settings = decode(stored);
    expect(settings.toolCallVisibility).toBe("showAll");
    expect(settings.chatWidth).toBe("wide");
  });
});
