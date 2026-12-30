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
