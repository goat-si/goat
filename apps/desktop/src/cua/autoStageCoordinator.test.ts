import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type { DesktopWindowBounds } from "../settings/DesktopAppSettings.ts";
import {
  createAutoStageCoordinator,
  STAGE_RELEASE_MS,
  STAGE_SETTLE_MS,
  type ForegroundWindow,
  type RestoreStatus,
  type StageFrame,
} from "./autoStageCoordinator.ts";

const HOME: DesktopWindowBounds = { x: 100, y: 80, width: 1100, height: 780 };
const AREA = { x: 0, y: 25, width: 1440, height: 875 };
const NOTES: ForegroundWindow = { pid: 42, windowId: 7 };
const MAIL: ForegroundWindow = { pid: 43, windowId: 9 };

function rig(area = AREA) {
  let now = 0;
  const timers = new Map<number, { at: number; run: () => void }>();
  let nextTimer = 1;
  const calls: string[] = [];
  const goat = {
    now: { ...HOME },
    movable: true,
    bounds: () => ({ ...goat.now }),
    stage: (bounds: DesktopWindowBounds) => {
      calls.push("goat");
      goat.now = { ...bounds };
    },
    unstage: (bounds: DesktopWindowBounds | null) => {
      calls.push(bounds === null ? "goat stays" : "goat back");
      if (bounds !== null) goat.now = { ...bounds };
    },
  };
  const host = {
    frames: [] as StageFrame[],
    place: async (_target: ForegroundWindow, frame: StageFrame): Promise<StageFrame | "busy" | null> => frame,
    restores: [] as (RestoreStatus | null)[],
  };
  const stage = createAutoStageCoordinator({
    goatWindow: () => (goat.movable ? goat : null),
    workAreaFor: () => area,
    place: async (target, frame) => {
      calls.push(`place ${target.pid}`);
      host.frames.push(frame);
      return host.place(target, frame);
    },
    restore: async () => {
      calls.push("restore");
      return host.restores.length > 0 ? host.restores.shift()! : "restored";
    },
    setTimer: (run, delayMs) => {
      timers.set(nextTimer, { at: now + delayMs, run });
      return nextTimer++;
    },
    clearTimer: (handle) => void timers.delete(handle as number),
  });
  const advance = async (ms: number) => {
    now += ms;
    for (const [id, timer] of [...timers]) {
      if (timer.at > now) continue;
      timers.delete(id);
      timer.run();
    }
    await stage.idle();
  };
  stage.setEnabled(true);
  return { stage, goat, host, calls, advance };
}

describe("auto stage", () => {
  it("puts the app at 62% first and GOAT at 38%, then both back", async () => {
    const { stage, goat, host, calls, advance } = rig();
    stage.setForeground(NOTES);
    await advance(STAGE_SETTLE_MS);
    assert.deepEqual(host.frames, [{ x: 547, y: 25, w: 893, h: 875 }]);
    assert.deepEqual(goat.now, { x: 0, y: 25, width: 547, height: 875 });
    stage.setForeground(null);
    await advance(STAGE_RELEASE_MS);
    assert.deepEqual(goat.now, HOME);
    assert.deepEqual(calls, ["place 42", "goat", "goat back", "restore"]);
  });

  it("does nothing while it is off, on a small display or with GOAT out of the way", async () => {
    const off = rig();
    off.stage.setEnabled(false);
    off.stage.setForeground(NOTES);
    await off.advance(1_000);
    const small = rig({ ...AREA, width: 1279 });
    small.stage.setForeground(NOTES);
    await small.advance(1_000);
    const hidden = rig();
    hidden.goat.movable = false;
    hidden.stage.setForeground(NOTES);
    await hidden.advance(1_000);
    assert.deepEqual([off.calls, small.calls, hidden.calls], [[], [], []]);
    const enough = rig({ ...AREA, width: 1280 });
    enough.stage.setForeground(NOTES);
    await enough.advance(1_000);
    assert.equal(enough.goat.now.width, 486);
  });

  it("ignores a short visit and a short release", async () => {
    const { stage, calls, advance } = rig();
    stage.setForeground(NOTES);
    await advance(STAGE_SETTLE_MS - 1);
    stage.setForeground(null);
    await advance(STAGE_RELEASE_MS);
    assert.deepEqual(calls, []);
    stage.setForeground(NOTES);
    await advance(STAGE_SETTLE_MS);
    stage.setForeground(null);
    await advance(STAGE_RELEASE_MS - 1);
    stage.setForeground(NOTES);
    await advance(STAGE_RELEASE_MS);
    assert.deepEqual(calls, ["place 42", "goat"]);
  });

  it("undoes a refused, lost or too wide placement once and leaves that window alone", async () => {
    for (const answer of [
      async () => null,
      async () => Promise.reject(new Error("timed out")),
      async (_: ForegroundWindow, frame: StageFrame) => ({ ...frame, w: frame.w + 200 }),
    ]) {
      const { stage, goat, host, calls, advance } = rig();
      host.place = answer;
      stage.setForeground(NOTES);
      await advance(STAGE_SETTLE_MS);
      await advance(60_000);
      assert.deepEqual(calls, ["place 42", "restore"]);
      assert.deepEqual(goat.now, HOME);
    }
  });

  it("moves on to the next window after putting the first one back", async () => {
    const { stage, goat, calls, advance } = rig();
    stage.setForeground(NOTES);
    await advance(STAGE_SETTLE_MS);
    stage.setForeground(MAIL);
    await advance(STAGE_SETTLE_MS);
    assert.deepEqual(calls, ["place 42", "goat", "goat back", "restore", "place 43", "goat"]);
    assert.equal(goat.now.width, 547);
  });

  it("follows a release that happens while the app is being placed", async () => {
    const { stage, goat, host, calls, advance } = rig();
    host.place = async (_target, frame) => {
      stage.setForeground(null);
      return frame;
    };
    stage.setForeground(NOTES);
    await advance(STAGE_SETTLE_MS);
    await advance(STAGE_RELEASE_MS);
    assert.deepEqual(goat.now, HOME);
    assert.equal(calls.filter((call) => call === "restore").length, 1);
  });

  it("leaves GOAT where the person moved it", async () => {
    const { stage, goat, calls, advance } = rig();
    stage.setForeground(NOTES);
    await advance(STAGE_SETTLE_MS);
    goat.now = { x: 300, y: 200, width: 900, height: 700 };
    stage.setForeground(null);
    await advance(STAGE_RELEASE_MS);
    assert.deepEqual(goat.now, { x: 300, y: 200, width: 900, height: 700 });
    assert.deepEqual(calls.slice(2), ["goat stays", "restore"]);
  });

  it("tries a restore that is not possible yet twice more, then again at the next change", async () => {
    const { stage, host, calls, advance } = rig();
    host.restores.push("pending", null, "pending");
    stage.setForeground(NOTES);
    await advance(STAGE_SETTLE_MS);
    stage.setForeground(null);
    await advance(STAGE_RELEASE_MS);
    await advance(2_000);
    await advance(10_000);
    await advance(60_000);
    assert.equal(calls.filter((call) => call === "restore").length, 3);
    stage.setForeground(MAIL);
    await advance(STAGE_SETTLE_MS);
    assert.deepEqual(calls.slice(-3), ["restore", "place 43", "goat"]);
  });

  it("puts everything back when it is switched off or the app quits", async () => {
    const off = rig();
    off.stage.setForeground(NOTES);
    await off.advance(STAGE_SETTLE_MS);
    off.stage.setEnabled(false);
    await off.advance(0);
    const quit = rig();
    quit.stage.setForeground(NOTES);
    await quit.advance(STAGE_SETTLE_MS);
    quit.stage.dispose();
    for (const { goat, calls } of [off, quit]) {
      assert.deepEqual(goat.now, HOME);
      assert.deepEqual(calls.slice(2), ["goat back", "restore"]);
    }
  });

  it("stages the next window when the one before it was refused meanwhile", async () => {
    const { stage, host, calls, advance } = rig();
    let refuse = () => {};
    host.place = (target, frame) =>
      target.pid === NOTES.pid ? new Promise((resolve) => (refuse = () => resolve(null))) : Promise.resolve(frame);
    stage.setForeground(NOTES);
    void advance(STAGE_SETTLE_MS);
    stage.setForeground(MAIL);
    void advance(STAGE_SETTLE_MS);
    refuse();
    await stage.idle();
    assert.deepEqual(calls, ["place 42", "restore", "place 43", "goat"]);
  });

  it("asks a busy host again, but not for ever", async () => {
    const { stage, host, calls, advance } = rig();
    host.place = async (_target, frame) => (calls.length < 3 ? "busy" : frame);
    stage.setForeground(NOTES);
    await advance(STAGE_SETTLE_MS);
    await advance(1_000);
    await advance(1_000);
    assert.deepEqual(calls, ["place 42", "place 42", "place 42", "goat"]);
    const stuck = rig();
    stuck.host.place = async () => "busy";
    stuck.stage.setForeground(NOTES);
    for (let i = 0; i < 20; i += 1) await stuck.advance(1_000);
    assert.equal(stuck.calls.filter((call) => call === "place 42").length, 5);
  });

  it("leaves GOAT alone when the person moved it or made it full screen while the app was placed", async () => {
    for (const change of ["moved", "full screen"]) {
      const { stage, goat, host, calls, advance } = rig();
      host.place = async (_target, frame) => {
        if (change === "moved") goat.now = { ...HOME, x: 500 };
        else goat.movable = false;
        return frame;
      };
      stage.setForeground(NOTES);
      await advance(STAGE_SETTLE_MS);
      assert.deepEqual(calls, ["place 42", "restore"], change);
    }
  });
});
