import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createKeepOnTop } from "./keepOnTop.ts";

class FakeWindow {
  onTop = false;
  destroyed = false;
  readonly calls: Array<readonly [boolean, string | undefined]> = [];
  readonly listeners = new Map<string, Array<() => void>>();
  isDestroyed() { return this.destroyed; }
  isAlwaysOnTop() { return this.onTop; }
  setAlwaysOnTop(flag: boolean, level?: string) { this.onTop = flag; this.calls.push([flag, level]); }
  on(event: string, listener: () => void) { this.listeners.set(event, [...(this.listeners.get(event) ?? []), listener]); return this; }
  emit(event: string) { for (const listener of this.listeners.get(event) ?? []) listener(); }
}

const setup = () => {
  const popouts = new Set<FakeWindow>();
  let front: FakeWindow | null = null;
  const item = { checked: false, enabled: false };
  let menu: typeof item | null = item;
  const keep = createKeepOnTop<FakeWindow>({ frontPopout: () => (front !== null && popouts.has(front) ? front : undefined), menuItem: () => menu });
  const open = () => { const win = new FakeWindow(); popouts.add(win); keep.watch(win); return win; };
  return { item, keep, open, focus: (win: FakeWindow | null) => { front = win; win?.emit("focus"); }, blur: (win: FakeWindow) => { front = null; win.emit("blur"); },
    rebuild: (next: typeof item | null) => { menu = next; }, forget: (win: FakeWindow) => popouts.delete(win) };
};

describe("Keep on Top for a thread window", () => {
  it("is off until the person turns it on, for that window alone", () => {
    const { item, keep, open, focus } = setup();
    const [first, second] = [open(), open()];
    assert.deepEqual([first.calls, second.calls], [[], []], "opening a window changes nothing");
    focus(first);
    assert.deepEqual(item, { checked: false, enabled: true });
    keep.toggle();
    assert.deepEqual(first.calls, [[true, "floating"]]);
    assert.deepEqual(item, { checked: true, enabled: true });
    focus(second);
    assert.deepEqual(item, { checked: false, enabled: true });
    assert.deepEqual(second.calls, []);
    focus(first);
    keep.toggle();
    assert.equal(first.onTop, false);
    assert.equal(item.checked, false);
  });

  it("has nothing to act on when no thread window is in front", () => {
    const { item, keep, open, focus, blur } = setup();
    const win = open();
    focus(win);
    keep.toggle();
    blur(win);
    assert.deepEqual(item, { checked: false, enabled: false });
    keep.toggle();
    assert.equal(win.onTop, true, "a click without a thread window in front changes no window");
    keep.toggle(new FakeWindow());
    assert.deepEqual(keep.state(), { checked: false, enabled: false });
  });

  it("keeps the item right after the menu is built again and after the window closed", () => {
    const { keep, open, focus, rebuild, forget } = setup();
    const win = open();
    focus(win);
    keep.toggle();
    const fresh = { ...keep.state() };
    assert.deepEqual(fresh, { checked: true, enabled: true }, "a menu built now starts from the window in front");
    rebuild(fresh);
    forget(win);
    win.destroyed = true;
    win.emit("closed");
    assert.deepEqual(fresh, { checked: false, enabled: false });
    rebuild(null);
    assert.doesNotThrow(() => win.emit("closed"));
  });
});
