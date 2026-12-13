import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native-reanimated", () => ({
  makeMutable: (value: unknown) => ({ value }),
  withSpring: (toValue: number) => ({ spring: toValue }),
}));
vi.mock("react-native-worklets", () => ({
  // The UI queue runs each request in order; the tests run it at once.
  scheduleOnUI: (worklet: (...args: unknown[]) => void, ...args: unknown[]) => worklet(...args),
}));

type Module = typeof import("./workspace-dock-indicator");
let indicatorModule: Module;
const tapOnUI = (slot: number, liftSlot = slot, finger = 1) => {
  const state = indicatorModule.dockIndicator();
  indicatorModule.dockTouchDown(state, finger, slot);
  indicatorModule.dockTouchUp(state, finger, liftSlot, true);
};
const position = () => indicatorModule.dockIndicator().position.value;

describe("dock selection indicator", () => {
  beforeEach(async () => {
    vi.resetModules();
    vi.useFakeTimers();
    vi.setSystemTime(1_000_000);
    indicatorModule = await import("./workspace-dock-indicator");
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("places the first position without animating, then springs to each later tab", () => {
    indicatorModule.syncDockIndicator(1, { animate: true });
    expect(position()).toBe(1);
    indicatorModule.pressDockIndicator(3, { animate: true });
    expect(position()).toEqual({ spring: 3 });
    indicatorModule.pressDockIndicator(0, { animate: true });
    expect(position()).toEqual({ spring: 0 });
  });

  it("jumps under Reduce Motion and ignores Settings (no tab)", () => {
    indicatorModule.syncDockIndicator(2, { animate: false });
    indicatorModule.pressDockIndicator(0, { animate: false });
    expect(position()).toBe(0);
    indicatorModule.syncDockIndicator(-1, { animate: true });
    expect(position()).toBe(0);
  });

  it("moves on the UI thread at touch-up, and a JS thread catching up on queued taps never pulls it back", () => {
    indicatorModule.syncDockIndicator(0, { animate: true });
    tapOnUI(2);
    expect(position()).toEqual({ spring: 2 });
    tapOnUI(3);
    expect(position()).toEqual({ spring: 3 });
    // The busy JS thread now delivers both presses, oldest first.
    indicatorModule.pressDockIndicator(2, { animate: true });
    indicatorModule.pressDockIndicator(3, { animate: true });
    expect(position()).toEqual({ spring: 3 });
  });

  it("leaves a finger that slid to another tab to the JS press, which still lands", () => {
    indicatorModule.syncDockIndicator(0, { animate: true });
    tapOnUI(1, 2);
    expect(position()).toBe(0);
    // The Pressable kept the touch (within its retention area) and selects tab 1.
    indicatorModule.pressDockIndicator(1, { animate: true });
    expect(position()).toEqual({ spring: 1 });
    // Counting stays aligned: the next UI tap moves at once and its own JS press changes nothing.
    tapOnUI(3);
    indicatorModule.pressDockIndicator(3, { animate: true });
    expect(position()).toEqual({ spring: 3 });
  });

  it("moves for a press with no touch (screen reader activation)", () => {
    indicatorModule.syncDockIndicator(0, { animate: true });
    indicatorModule.pressDockIndicator(2, { animate: true });
    expect(position()).toEqual({ spring: 2 });
  });

  it("keeps a UI-thread tap over an older tab's commit until JS catches up, for a bounded time", () => {
    indicatorModule.syncDockIndicator(0, { animate: true });
    tapOnUI(2);
    // An earlier switch commits before JS has run the press for this tap: the newer tap wins.
    indicatorModule.syncDockIndicator(1, { animate: true });
    expect(position()).toEqual({ spring: 2 });
    // A counted tap whose press never arrives (a cancelled touch) stops holding the pill after a second.
    vi.setSystemTime(1_000_000 + 1_500);
    indicatorModule.syncDockIndicator(1, { animate: true });
    expect(position()).toEqual({ spring: 1 });
    // Counting is realigned, so a screen reader press moves the pill again.
    indicatorModule.pressDockIndicator(3, { animate: true });
    expect(position()).toEqual({ spring: 3 });
  });

  it("ignores a second finger lifting during a tap", () => {
    indicatorModule.syncDockIndicator(0, { animate: true });
    const state = indicatorModule.dockIndicator();
    indicatorModule.dockTouchDown(state, 1, 2);
    indicatorModule.dockTouchUp(state, 7, 3, true);
    expect(position()).toBe(0);
    indicatorModule.dockTouchUp(state, 1, 2, true);
    expect(position()).toEqual({ spring: 2 });
  });

  it("finds the tab slot under a touch, mirrored right to left, and nothing outside the row", () => {
    const { dockSlotAt } = indicatorModule;
    expect(dockSlotAt(10, 400, 4, false)).toBe(0);
    expect(dockSlotAt(250, 400, 4, false)).toBe(2);
    expect(dockSlotAt(399.9, 400, 4, false)).toBe(3);
    expect(dockSlotAt(10, 400, 4, true)).toBe(3);
    expect(dockSlotAt(-1, 400, 4, false)).toBe(-1);
    expect(dockSlotAt(400, 400, 4, false)).toBe(-1);
    expect(dockSlotAt(10, 0, 4, false)).toBe(-1);
  });
});
