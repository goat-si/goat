import { describe, expect, it, vi } from "vitest";
import type { EnvironmentId } from "@goat2/contracts";

const getPreviewConfig = vi.fn(
  async (_environmentId: string, _profileId?: string, options?: { readonly tabNonce?: string }) => ({
    partition: options?.tabNonce !== undefined ? `ephemeral-${options.tabNonce}` : "persist:goat2-browser",
    webPreferences: {},
  }),
);
vi.mock("../components/preview/previewBridge", () => ({ previewBridge: { getPreviewConfig } }));

const { loadPreviewWebviewConfig } = await import("./previewWebviewConfigState");
const env = "goat2-local" as EnvironmentId;

describe("loadPreviewWebviewConfig per incognito tab", () => {
  it("asks for and caches each incognito tab's own partition", async () => {
    const a = await loadPreviewWebviewConfig(env, "incognito", "tab-a");
    const b = await loadPreviewWebviewConfig(env, "incognito", "tab-b");
    const again = await loadPreviewWebviewConfig(env, "incognito", "tab-a");
    expect(a.partition).toBe("ephemeral-tab-a");
    expect(b.partition).toBe("ephemeral-tab-b");
    expect(again).toBe(a);
    expect(getPreviewConfig).toHaveBeenCalledTimes(2);
    expect(getPreviewConfig).toHaveBeenNthCalledWith(1, env, "incognito", { tabNonce: "tab-a" });
  });

  it("keeps the default and named profiles on their shared configuration", async () => {
    getPreviewConfig.mockClear();
    await loadPreviewWebviewConfig(env, "work");
    await loadPreviewWebviewConfig(env, "work");
    expect(getPreviewConfig).toHaveBeenCalledTimes(1);
    expect(getPreviewConfig).toHaveBeenCalledWith(env, "work");
  });

  it("forgets the oldest tab configurations so closed incognito tabs do not accumulate", async () => {
    getPreviewConfig.mockClear();
    for (let i = 0; i < 70; i += 1) await loadPreviewWebviewConfig(env, "incognito", `old-${i}`);
    expect(getPreviewConfig).toHaveBeenCalledTimes(70);
    await loadPreviewWebviewConfig(env, "incognito", "old-0");
    expect(getPreviewConfig).toHaveBeenCalledTimes(71);
    await loadPreviewWebviewConfig(env, "incognito", "old-69");
    expect(getPreviewConfig).toHaveBeenCalledTimes(71);
  });
});
