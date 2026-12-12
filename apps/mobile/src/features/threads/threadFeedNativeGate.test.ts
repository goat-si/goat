import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const build = vi.hoisted(() => ({ flag: "native" as "rn" | "native", module: true as boolean, view: true as boolean }));

vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) => (build.module && name === "GoatThreadFeed" ? {} : null),
}));
vi.mock("../../perf/part12Flags", () => ({ part12Flags: () => ({ "mobile.feedThread": build.flag }) }));

/** A fresh module per case: the linked check is cached for the process. */
async function gate() {
  vi.resetModules();
  const { nativeThreadFeedEnabled } = await import("./threadFeedNativeGate");
  const { goatThreadFeedLinked } = await import("../../native/goatThreadFeedLinked");
  return { nativeThreadFeedEnabled, threadFeedNativeLinked: goatThreadFeedLinked };
}

beforeEach(() => {
  build.flag = "native";
  build.module = true;
  build.view = true;
  vi.stubGlobal("expo", {
    getViewConfig: (moduleName: string) => (build.view && moduleName === "GoatThreadFeed" ? { validAttributes: {} } : null),
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("native thread feed gate", () => {
  it("uses the native feed when the flag asks for it and the module and its view are linked", async () => {
    const { nativeThreadFeedEnabled, threadFeedNativeLinked } = await gate();
    expect(threadFeedNativeLinked()).toBe(true);
    expect(nativeThreadFeedEnabled()).toBe(true);
  });

  it("keeps the RN feed on the safe flag value", async () => {
    build.flag = "rn";
    const { nativeThreadFeedEnabled } = await gate();
    expect(nativeThreadFeedEnabled()).toBe(false);
  });

  it("keeps the RN feed in a build without the module", async () => {
    build.module = false;
    const { nativeThreadFeedEnabled, threadFeedNativeLinked } = await gate();
    expect(threadFeedNativeLinked()).toBe(false);
    expect(nativeThreadFeedEnabled()).toBe(false);
  });

  // The adapter draws through requireNativeView("GoatThreadFeed"), which needs the view config: without it React
  // Native warns and renders an unknown host component, a blank feed in place of the thread.
  it("keeps the RN feed when the module is registered without its view", async () => {
    build.view = false;
    const { nativeThreadFeedEnabled, threadFeedNativeLinked } = await gate();
    expect(threadFeedNativeLinked()).toBe(false);
    expect(nativeThreadFeedEnabled()).toBe(false);
  });
});
