import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { it } from "node:test";
import { createKeepOnTop } from "./keepOnTop.ts";

class FakeWindow extends EventEmitter {
  level: string | undefined;
  destroyed = false;
  isDestroyed() { return this.destroyed; }
  isAlwaysOnTop() { return this.level !== undefined; }
  setAlwaysOnTop(flag: boolean, level?: string) { this.level = flag ? level : undefined; }
}

it("floats only the focused popout and clears a rebuilt menu on close", () => {
  const first = new FakeWindow();
  const second = new FakeWindow();
  let front: FakeWindow | undefined = first;
  let menu: { checked: boolean; enabled: boolean } | null = { checked: false, enabled: false };
  const keep = createKeepOnTop({ frontPopout: () => front, menuItem: () => menu });
  keep.watch(first);
  keep.watch(second);
  first.emit("focus");
  assert.deepEqual(menu, { checked: false, enabled: true });
  keep.toggle();
  assert.equal(first.level, "floating");
  assert.deepEqual(menu, { checked: true, enabled: true });
  front = second;
  second.emit("focus");
  assert.deepEqual(menu, { checked: false, enabled: true });
  front = undefined;
  second.emit("blur");
  keep.toggle();
  assert.deepEqual(menu, { checked: false, enabled: false });
  assert.equal(first.level, "floating");
  assert.equal(second.level, undefined);

  front = first;
  menu = { ...keep.state() };
  assert.deepEqual(menu, { checked: true, enabled: true });
  first.destroyed = true;
  first.emit("closed");
  assert.deepEqual(menu, { checked: false, enabled: false });
  menu = null;
  assert.doesNotThrow(() => first.emit("closed"));
});
