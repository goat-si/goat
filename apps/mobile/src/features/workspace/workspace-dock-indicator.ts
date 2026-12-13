import { makeMutable, withSpring, type SharedValue } from "react-native-reanimated";
import { scheduleOnUI } from "react-native-worklets";

/**
 * The bottom dock's selection pill. Its state lives in UI-thread values shared by every dock instance (iOS keeps one
 * retained dock per native tab slot), so the pill keeps moving across the native slot switch, and every decision about
 * it runs on the UI thread in the order touches and JS requests arrive there.
 *
 * Two paths move it. A touch that lifts in the slot where it went down moves it at once on the UI thread, even while
 * JS is busy. The JS press moves it only when the UI thread did not already handle that tap (a screen reader
 * activation, a finger that slid off its tab), so a JS thread catching up on queued taps never pulls it backwards.
 */
export interface DockIndicatorState {
  /** Where the pill is drawn, in tab slots (0 = first tab); springs between slots. */
  readonly position: SharedValue<number>;
  /** The slot the pill is heading to; -1 before the first placement. */
  readonly target: SharedValue<number>;
  /** The slot the current touch went down in; -1 with no touch or outside the row. */
  readonly touchSlot: SharedValue<number>;
  /** The finger that went down there, so a second finger cannot end the tap. */
  readonly touchId: SharedValue<number>;
  /** Taps handled so far on either thread; JS presses are numbered on the same scale. */
  readonly taps: SharedValue<number>;
  /** When the UI thread last handled a tap (ms since epoch). */
  readonly tappedAt: SharedValue<number>;
}

const DOCK_INDICATOR_SPRING = { damping: 24, stiffness: 340, mass: 0.8 } as const;
/**
 * How long a UI-thread tap may run ahead of the JS presses before a commit-time sync wins again. Covers a busy JS
 * thread catching up; past it, a counted tap whose press never came (a cancelled touch) stops holding the pill.
 */
const UI_TAP_LEAD_MS = 1000;

let state: DockIndicatorState | null = null;
let jsPresses = 0;

/** The shared pill state; created on first use, off the startup path. */
export function dockIndicator(): DockIndicatorState {
  state ??= {
    position: makeMutable(-1),
    target: makeMutable(-1),
    touchSlot: makeMutable(-1),
    touchId: makeMutable(-1),
    taps: makeMutable(0),
    tappedAt: makeMutable(0),
  };
  return state;
}

/**
 * The tab slot under a touch at `x` in a row of `count` equal slots, or -1 outside the row (or before layout).
 * Mirrored for right-to-left layouts, where the first tab sits at the right edge.
 */
export function dockSlotAt(x: number, rowWidth: number, count: number, rtl: boolean): number {
  "worklet";
  if (rowWidth <= 0 || count <= 0 || x < 0 || x >= rowWidth) return -1;
  const slot = Math.floor((x / rowWidth) * count);
  return rtl ? count - 1 - slot : slot;
}

/**
 * Sends the pill to a slot. A running spring is retargeted with its velocity, so rapid taps bend the motion instead
 * of queueing it; the first placement (and Reduce Motion) jumps.
 */
function placeDockIndicator(indicator: DockIndicatorState, index: number, animate: boolean): void {
  "worklet";
  if (index < 0 || index === indicator.target.value) return;
  const placed = indicator.target.value >= 0;
  indicator.target.value = index;
  indicator.position.value = animate && placed ? withSpring(index, DOCK_INDICATOR_SPRING) : index;
}

/** The first finger of a touch went down on the tab row (UI thread); later fingers are ignored. */
export function dockTouchDown(indicator: DockIndicatorState, touchId: number, slot: number): void {
  "worklet";
  indicator.touchSlot.value = slot;
  indicator.touchId.value = touchId;
}

/** A touch lifted from the tab row (UI thread): a tap on the slot it went down in moves the pill now. */
export function dockTouchUp(
  indicator: DockIndicatorState,
  touchId: number,
  slot: number,
  animate: boolean,
): void {
  "worklet";
  if (touchId !== indicator.touchId.value) return;
  const started = indicator.touchSlot.value;
  indicator.touchSlot.value = -1;
  indicator.touchId.value = -1;
  if (slot < 0 || slot !== started) return;
  indicator.taps.value += 1;
  indicator.tappedAt.value = Date.now();
  placeDockIndicator(indicator, slot, animate);
}

function pressOnUI(indicator: DockIndicatorState, press: number, index: number, animate: boolean): void {
  "worklet";
  if (press <= indicator.taps.value) return;
  indicator.taps.value = press;
  placeDockIndicator(indicator, index, animate);
}

function syncOnUI(indicator: DockIndicatorState, presses: number, index: number, animate: boolean): void {
  "worklet";
  if (indicator.taps.value > presses) {
    // The UI thread handled a tap whose press JS has not run yet: that tap's pill position is newer.
    if (Date.now() - indicator.tappedAt.value < UI_TAP_LEAD_MS) return;
    indicator.taps.value = presses;
  }
  placeDockIndicator(indicator, index, animate);
}

/** A dock tab press (JS thread, every press, a re-tap included): moves the pill unless the UI thread already did. */
export function pressDockIndicator(index: number, options: { readonly animate: boolean }): void {
  jsPresses += 1;
  scheduleOnUI(pressOnUI, dockIndicator(), jsPresses, index, options.animate);
}

/** The selected tab changed without a dock press (deep link, Back, another tab bar): follow it. */
export function syncDockIndicator(index: number, options: { readonly animate: boolean }): void {
  scheduleOnUI(syncOnUI, dockIndicator(), jsPresses, index, options.animate);
}
