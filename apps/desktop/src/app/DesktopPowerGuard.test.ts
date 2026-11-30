import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  DesktopPowerGuard,
  isPowerSaveBlockMode,
  validatePowerSaveKey,
  type PowerSaveBlockerLike,
  type PowerSaveBlockMode,
} from "./DesktopPowerGuard.ts";

function makeFakeBlocker() {
  let nextId = 1;
  const active = new Map<number, PowerSaveBlockMode>();
  const events: Array<string> = [];
  const blocker: PowerSaveBlockerLike = {
    start(type) {
      const id = nextId++;
      active.set(id, type);
      events.push(`start:${id}:${type}`);
      return id;
    },
    stop(id) {
      active.delete(id);
      events.push(`stop:${id}`);
    },
    isStarted(id) {
      return active.has(id);
    },
  };
  return { blocker, active, events };
}

describe("DesktopPowerGuard", () => {
  it("ref-counts holds and prioritizes prevent-display-sleep over prevent-app-suspension", () => {
    const { blocker, active, events } = makeFakeBlocker();
    const guard = new DesktopPowerGuard({ powerSaveBlocker: blocker });

    guard.set("run-1", "prevent-app-suspension", 1);
    assert.equal(guard.activeMode(), "prevent-app-suspension");
    assert.equal(guard.activeCount(), 1);
    assert.equal(active.size, 1);

    // Second hold at same strength does not restart blocker.
    guard.set("run-2", "prevent-app-suspension", 1);
    assert.equal(guard.activeCount(), 2);
    assert.deepEqual(events, ["start:1:prevent-app-suspension"]);

    // CUA upgrades to prevent-display-sleep (starts new before stopping old to avoid gap).
    guard.set("cua-1", "prevent-display-sleep", 2);
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    assert.deepEqual(events, [
      "start:1:prevent-app-suspension",
      "start:2:prevent-display-sleep",
      "stop:1",
    ]);

    // Releasing CUA downgrades back to prevent-app-suspension while runs remain.
    guard.set("cua-1", null, 2);
    assert.equal(guard.activeMode(), "prevent-app-suspension");
    assert.equal(guard.activeCount(), 2);

    // Releasing remaining holds stops blocker completely.
    guard.set("run-1", null, 1);
    assert.equal(guard.isActive(), true);
    guard.set("run-2", null, 1);
    assert.equal(guard.isActive(), false);
    assert.equal(guard.activeMode(), null);
    assert.equal(active.size, 0);
  });

  it("releases holds by owner when a window closes or crashes", () => {
    const { blocker, active } = makeFakeBlocker();
    const guard = new DesktopPowerGuard({ powerSaveBlocker: blocker });

    guard.set("cua", "prevent-display-sleep", 10);
    guard.set("agent", "prevent-app-suspension", 20);
    assert.equal(guard.activeMode(), "prevent-display-sleep");

    guard.releaseOwner(10);
    assert.equal(guard.activeCount(), 1);
    assert.equal(guard.activeMode(), "prevent-app-suspension");

    guard.releaseOwner(20);
    assert.equal(guard.activeCount(), 0);
    assert.equal(guard.isActive(), false);
    assert.equal(active.size, 0);
  });

  it("releases everything on quit and validates keys/modes", () => {
    const { blocker, active } = makeFakeBlocker();
    const guard = new DesktopPowerGuard({ powerSaveBlocker: blocker });

    guard.set("   ", "prevent-display-sleep", 1);
    assert.equal(guard.activeCount(), 0);
    assert.equal(validatePowerSaveKey("a".repeat(257)), null);
    assert.equal(isPowerSaveBlockMode("prevent-display-sleep"), true);
    assert.equal(isPowerSaveBlockMode("invalid"), false);

    guard.set("run-a", "prevent-display-sleep", 1);
    guard.set("run-b", "prevent-app-suspension", 2);
    guard.releaseAll();
    assert.equal(guard.activeCount(), 0);
    assert.equal(guard.isActive(), false);
    assert.equal(active.size, 0);
  });
});
