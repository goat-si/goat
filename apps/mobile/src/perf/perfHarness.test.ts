import { expect, it, vi } from "vite-plus/test";

import { installMobilePerfHarness } from "./perfHarness";

vi.mock("react-native", () => ({ AppState: { currentState: "background" }, Platform: { OS: "ios", Version: "18" } }));
vi.mock("../lib/rootNavigation", () => ({ rootNavigationRef: { addListener: () => () => {} } }));
const read = vi.hoisted(() => vi.fn(() => JSON.stringify({ trace: true })));
vi.mock("../persistence/hot-shell-store", () => ({ defaultHotShellKvStore: { getStringSync: read } }));

it("ignores stale launch preferences and only traces when enabled for this session", () => {
  vi.stubGlobal("requestAnimationFrame", vi.fn());
  try {
    const harness = installMobilePerfHarness();
    expect(read).not.toHaveBeenCalled();
    expect(harness.isEnabled()).toBe(false);
    harness.enable();
    expect(harness.isEnabled()).toBe(true);
    harness.disable();
    expect(harness.isEnabled()).toBe(false);
  } finally {
    vi.unstubAllGlobals();
  }
});
