// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import type { LabsAvailability } from "./labsFeatures";

// What the build links: the GoatThreadFeed module, its view, the conversation cache module, and GoatPenRs.
const build = vi.hoisted(() => ({ module: true, view: true, cache: true, clientCore: true }));

vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) => (build.module && name === "GoatThreadFeed" ? {} : null),
}));
vi.mock("../../../connection/conversation-cache", () => ({ conversationCacheInBuild: async () => build.cache }));
vi.mock("../../../connection/client-core", () => ({ clientCoreInBuild: async () => build.clientCore }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** What Labs offers, next to what the thread and GOAT Bot screens decide, with fresh modules (the check is cached). */
async function ask(): Promise<{ readonly labs: LabsAvailability; readonly thread: boolean; readonly bot: boolean }> {
  vi.resetModules();
  const { useLabsAvailability } = await import("./labsAvailability");
  const { goatThreadFeedLinked } = await import("../../../native/goatThreadFeedLinked");
  const { goatBotNativeFeedViewAvailable } = await import("../../goat-bot/goatBotNativeFeedView");
  let labs: LabsAvailability | null = null;
  function Probe() {
    labs = useLabsAvailability();
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => {
    root.render(<Probe />);
  });
  act(() => root.unmount());
  return { labs: labs!, thread: goatThreadFeedLinked(), bot: goatBotNativeFeedViewAvailable() };
}

beforeEach(() => {
  Object.assign(build, { module: true, view: true, cache: true, clientCore: true });
  vi.stubGlobal("expo", {
    getViewConfig: (name: string) => (build.view && name === "GoatThreadFeed" ? { validAttributes: {} } : null),
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("Labs availability", () => {
  it("offers the native feeds exactly when the thread and GOAT Bot screens would use them", async () => {
    for (const linked of [
      { module: true, view: true },
      { module: true, view: false },
      { module: false, view: true },
      { module: false, view: false },
    ]) {
      Object.assign(build, linked);
      const { labs, thread, bot } = await ask();
      expect({ linked, threadFeed: labs.threadFeed, botFeed: labs.botFeed }).toEqual({
        linked,
        threadFeed: thread,
        botFeed: bot,
      });
    }
  });

  it("needs the view as well as the module for the thread feed", async () => {
    build.view = false;
    expect((await ask()).labs).toMatchObject({ threadFeed: false, botFeed: false });
    build.view = true;
    build.module = false;
    expect((await ask()).labs).toMatchObject({ threadFeed: false, botFeed: true });
  });

  it("asks the build for the conversation cache and the Rust client core", async () => {
    expect((await ask()).labs).toMatchObject({ conversationCache: true, clientCore: true });
    build.cache = false;
    build.clientCore = false;
    expect((await ask()).labs).toMatchObject({ conversationCache: false, clientCore: false });
  });
});
