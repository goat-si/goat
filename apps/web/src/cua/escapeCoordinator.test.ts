// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { ESCAPE_TIERS, registerEscapeLayer } from "./escapeCoordinator.ts";

const cleanups: Array<() => void> = [];
afterEach(() => { while (cleanups.length) cleanups.pop()?.(); });
const press = (init: KeyboardEventInit, target: EventTarget = document.body) => {
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(event);
  return event;
};

it("names nine tiers, emergency stop first", () => {
  expect(ESCAPE_TIERS).toHaveLength(9);
  expect(ESCAPE_TIERS[0]).toBe("emergencyStop");
  expect(ESCAPE_TIERS[4]).toBe("liveDeviceControl");
});

it("gives one Escape to the strongest claiming layer and stops it there", () => {
  const order: string[] = [];
  const bubble = vi.fn();
  window.addEventListener("keydown", bubble);
  cleanups.push(() => window.removeEventListener("keydown", bubble));
  cleanups.push(registerEscapeLayer({ tier: "overlayPanel", claims: () => true, onEscape: () => order.push("panel") }));
  cleanups.push(registerEscapeLayer({ tier: "liveDeviceControl", claims: () => true, onEscape: () => order.push("device") }));
  const event = press({ key: "Escape" });
  expect(order).toEqual(["device"]);
  expect(event.defaultPrevented).toBe(true);
  expect(bubble).not.toHaveBeenCalled();
});

it("skips layers that do not claim, ignores repeats, and lets unclaimed keys through", () => {
  const device = vi.fn();
  const panel = vi.fn();
  cleanups.push(registerEscapeLayer({ tier: "liveDeviceControl", claims: () => false, onEscape: device }));
  cleanups.push(registerEscapeLayer({ tier: "overlayPanel", claims: (e) => e.key === "Escape", onEscape: panel }));
  press({ key: "Escape" });
  press({ key: "Escape", repeat: true });
  const other = press({ key: "a" });
  expect(device).not.toHaveBeenCalled();
  expect(panel).toHaveBeenCalledTimes(1);
  expect(other.defaultPrevented).toBe(false);
});

it("leaves an IME composition alone unless a layer opts in", () => {
  const plain = vi.fn();
  const optIn = vi.fn();
  cleanups.push(registerEscapeLayer({ tier: "overlayPanel", claims: () => true, onEscape: plain }));
  press({ key: "Process", code: "Escape", keyCode: 229 });
  expect(plain).not.toHaveBeenCalled();
  cleanups.push(registerEscapeLayer({ tier: "liveDeviceControl", claims: () => true, onEscape: optIn, duringComposition: true }));
  press({ key: "Escape", code: "Escape", isComposing: true });
  expect(optIn).toHaveBeenCalledTimes(1);
  expect(plain).not.toHaveBeenCalled();
});

it("emergency stop chords outrank every other layer; removal detaches the listener", () => {
  const stop = vi.fn();
  const device = vi.fn();
  const removeStop = registerEscapeLayer({ tier: "emergencyStop", claims: (e) => e.metaKey && e.shiftKey && e.key === "Escape", onEscape: stop });
  cleanups.push(registerEscapeLayer({ tier: "liveDeviceControl", claims: () => true, onEscape: device }));
  press({ key: "Escape", metaKey: true, shiftKey: true });
  expect(stop).toHaveBeenCalledTimes(1);
  expect(device).not.toHaveBeenCalled();
  removeStop();
  press({ key: "Escape", metaKey: true, shiftKey: true });
  expect(stop).toHaveBeenCalledTimes(1);
  expect(device).toHaveBeenCalledTimes(1);
});

it("never hands a non-Escape key to a tier below emergency stop", () => {
  const device = vi.fn();
  const stop = vi.fn();
  cleanups.push(registerEscapeLayer({ tier: "liveDeviceControl", claims: () => true, onEscape: device }));
  cleanups.push(registerEscapeLayer({ tier: "emergencyStop", claims: (e) => e.metaKey && e.key === ".", onEscape: stop }));
  const typed = press({ key: "a" });
  press({ key: ".", metaKey: true });
  expect(device).not.toHaveBeenCalled();
  expect(typed.defaultPrevented).toBe(false);
  expect(stop).toHaveBeenCalledTimes(1);
});
