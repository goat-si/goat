import { describe, expect, it, vi } from "vite-plus/test";

import { createColdLinkDeferral, isPairingSheetLink } from "./coldPairingLink";

// #5634: a pairing link opened while GOAT is stopped became the initial navigation state, so Android mounted the Pair
// form sheet in the first frame and left it below the screen (react-navigation/react-navigation#12911). Android now
// opens the normal launch screen first and hands the link to React Navigation's own link listener once the navigator
// is ready and a frame has drawn: the path a link takes while the app runs, which shows the sheet correctly.
const PAIR = "goat2://pair?pen=payload";
const LAUNCH = "goat2://threads";

function harness(platform: "android" | "ios", initialURL: string | null = PAIR) {
  const urlListeners = new Set<(url: string) => void>();
  const frames: Array<() => void> = [];
  // The navigation container's own readiness (navigationRef.isReady()), which a remount resets.
  let navigationReady = false;
  const deferral = createColdLinkDeferral({
    platform,
    isNavigationReady: () => navigationReady,
    readInitialURL: async () => initialURL,
    fallbackURL: async () => LAUNCH,
    addUrlListener: (listener) => {
      urlListeners.add(listener);
      return () => urlListeners.delete(listener);
    },
    afterFirstFrame: (run) => {
      let cancelled = false;
      frames.push(() => {
        if (!cancelled) run();
      });
      return () => {
        cancelled = true;
      };
    },
  });
  return {
    deferral,
    /** The container reports onReady. */
    ready: () => {
      navigationReady = true;
      deferral.markReady();
    },
    /** The container unmounts (activity recreated, dev reload); a new one is not ready yet. */
    unmountContainer: () => {
      navigationReady = false;
    },
    openWarm: (url: string) => {
      for (const listener of [...urlListeners]) listener(url);
    },
    drawFrames: () => {
      for (const frame of frames.splice(0)) frame();
    },
  };
}

describe("isPairingSheetLink", () => {
  it("matches the links that open the Pair a machine sheet", () => {
    expect(isPairingSheetLink(PAIR)).toBe(true);
    expect(isPairingSheetLink("goat2-dev://pair")).toBe(true);
    expect(isPairingSheetLink("goat2://connections/new?pairingUrl=x")).toBe(true);
    expect(isPairingSheetLink("exp://192.168.1.2:8081/--/pair?pen=x")).toBe(true);
    expect(isPairingSheetLink("goat2://settings/environment-new?pairingUrl=x")).toBe(false);
    expect(isPairingSheetLink("goat2://pairing-help")).toBe(false);
    expect(isPairingSheetLink(LAUNCH)).toBe(false);
  });
});

describe("createColdLinkDeferral", () => {
  it("opens the launch screen first and delivers a cold Android pairing link once, after ready and a frame", async () => {
    const app = harness("android");
    expect(await app.deferral.getInitialURL()).toBe(LAUNCH);
    const listener = vi.fn();
    app.deferral.subscribe(listener);
    app.drawFrames();
    expect(listener).not.toHaveBeenCalled();
    app.ready();
    expect(listener).not.toHaveBeenCalled();
    app.drawFrames();
    expect(listener.mock.calls).toEqual([[PAIR]]);
    app.drawFrames();
    app.ready();
    app.drawFrames();
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("delivers to a listener that attaches after the navigator is ready", async () => {
    const app = harness("android");
    await app.deferral.getInitialURL();
    app.ready();
    const listener = vi.fn();
    app.deferral.subscribe(listener);
    app.drawFrames();
    expect(listener.mock.calls).toEqual([[PAIR]]);
  });

  it("holds the same cold link once even when the initial URL is read again", async () => {
    const app = harness("android");
    expect(await app.deferral.getInitialURL()).toBe(LAUNCH);
    expect(await app.deferral.getInitialURL()).toBe(LAUNCH);
    const listener = vi.fn();
    app.deferral.subscribe(listener);
    app.ready();
    app.drawFrames();
    expect(listener.mock.calls).toEqual([[PAIR]]);
  });

  it("lets a newer pairing link replace the held one, so only one pairing starts", async () => {
    const app = harness("android");
    await app.deferral.getInitialURL();
    const listener = vi.fn();
    app.deferral.subscribe(listener);
    // Before the navigator is ready the newer link waits too.
    app.openWarm("goat2://pair?pen=newer");
    expect(listener).not.toHaveBeenCalled();
    app.ready();
    app.drawFrames();
    expect(listener.mock.calls).toEqual([["goat2://pair?pen=newer"]]);
  });

  it("passes a link straight through once the navigator is ready, dropping a held cold link", async () => {
    const app = harness("android");
    await app.deferral.getInitialURL();
    const listener = vi.fn();
    app.deferral.subscribe(listener);
    app.ready();
    app.openWarm("goat2://pair?pen=warm");
    expect(listener.mock.calls).toEqual([["goat2://pair?pen=warm"]]);
    app.drawFrames();
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("keeps a held link for the next listener when the first one unsubscribes before it is delivered", async () => {
    const app = harness("android");
    await app.deferral.getInitialURL();
    const first = vi.fn();
    const unsubscribe = app.deferral.subscribe(first);
    app.ready();
    unsubscribe();
    app.drawFrames();
    expect(first).not.toHaveBeenCalled();
    const second = vi.fn();
    app.deferral.subscribe(second);
    app.drawFrames();
    expect(second.mock.calls).toEqual([[PAIR]]);
  });

  it("leaves other links and other platforms as they were", async () => {
    const ios = harness("ios");
    expect(await ios.deferral.getInitialURL()).toBe(PAIR);
    const iosListener = vi.fn();
    ios.deferral.subscribe(iosListener);
    ios.openWarm("goat2://pair?pen=warm");
    expect(iosListener.mock.calls).toEqual([["goat2://pair?pen=warm"]]);
    ios.ready();
    ios.drawFrames();
    expect(iosListener).toHaveBeenCalledTimes(1);

    const thread = harness("android", "goat2://threads/env/thread-1");
    expect(await thread.deferral.getInitialURL()).toBe("goat2://threads/env/thread-1");
    const threadListener = vi.fn();
    thread.deferral.subscribe(threadListener);
    // A non-pairing link before ready goes straight to React Navigation, as before.
    thread.openWarm("goat2://settings");
    expect(threadListener.mock.calls).toEqual([["goat2://settings"]]);

    expect(await harness("android", null).deferral.getInitialURL()).toBe(LAUNCH);
  });

  it("waits for a remounted container to be ready again before delivering", async () => {
    const app = harness("android");
    await app.deferral.getInitialURL();
    const first = vi.fn();
    const unsubscribe = app.deferral.subscribe(first);
    app.ready();
    // The container goes away before the frame draws; the next one is not ready yet.
    app.unmountContainer();
    unsubscribe();
    app.drawFrames();
    const second = vi.fn();
    app.deferral.subscribe(second);
    app.drawFrames();
    expect(second).not.toHaveBeenCalled();
    app.ready();
    app.drawFrames();
    expect(first).not.toHaveBeenCalled();
    expect(second.mock.calls).toEqual([[PAIR]]);
  });
});
