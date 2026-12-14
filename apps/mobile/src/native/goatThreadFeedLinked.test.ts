import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const build = vi.hoisted(() => ({ module: true, view: true }));

vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) => (build.module && name === "GoatThreadFeed" ? {} : null),
}));

/** The module caches the linked check for the process, so load a fresh copy for each build. */
async function linked() {
  vi.resetModules();
  const { goatThreadFeedLinked } = await import("./goatThreadFeedLinked");
  return goatThreadFeedLinked();
}

beforeEach(() => {
  build.module = true;
  build.view = true;
  vi.stubGlobal("expo", {
    getViewConfig: (moduleName: string) => (build.view && moduleName === "GoatThreadFeed" ? { validAttributes: {} } : null),
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("goatThreadFeedLinked", () => {
  it("uses the native feed only with both the module and the view", async () => {
    expect(await linked()).toBe(true);
  });

  it("keeps the RN feed in a build without the module", async () => {
    build.module = false;
    expect(await linked()).toBe(false);
  });

  // The adapter draws through requireNativeView("GoatThreadFeed"), which needs the view config: without it React
  // Native warns and renders an unknown host component, a blank feed in place of the thread.
  it("keeps the RN feed when the module is registered without its view", async () => {
    build.view = false;
    expect(await linked()).toBe(false);
  });
});
