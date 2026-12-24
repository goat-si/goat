// @vitest-environment node
import { existsSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { Face } from "../src/engine/engine.ts";
import { RIM } from "../src/engine/eyes.ts";
import { createFaceEngine, FACE_RIG, FACE_STATES, faceSizeRule } from "../src/engine/index.ts";
import { hashSeed, Random } from "../src/engine/math.ts";
import { MemberHead } from "../src/engine/member.ts";
import { newPose } from "../src/engine/motion.ts";
import type { FaceMove, FaceRigId, FaceState } from "../src/engine/types.ts";
import { SHAPES } from "../src/shapes.ts";
import { type Contour, contours, distanceInside } from "./raster.ts";

const FRAME = 1000 / 60;
const RIGS: readonly FaceRigId[] = ["goat", ...(Object.keys(SHAPES) as FaceRigId[])];
const STATES = FACE_STATES;
const MOVES: readonly FaceMove[] = ["inspect", "spin", "flip", "headbutt", "hop", "nod", "shake", "flick", "wake"];

const make = (state: FaceState, rig: FaceRigId = "goat", sizePx = 96, seed = "bot") => new Face({ rig, seed, sizePx, state });
const run = (face: Face, seconds: number, each: (time: number) => void = () => {}) => {
  for (let i = 1; i <= Math.round(seconds * 60); i++) {
    face.advance(FRAME);
    each(i / 60);
  }
};
/** The moves and gestures a face starts while something happens, with their times in seconds. */
function moves(face: Face, during: () => void): (readonly [string, number])[] {
  const motion = face["motion"];
  const played: (readonly [string, number])[] = [];
  const names = new Map<unknown, string>(Object.entries(FACE_RIG.moves).map(([name, data]) => [data, name]));
  // An own property hides the method of the class until it is deleted.
  const spied = motion as unknown as { start?: (move: FaceMove, asked: boolean) => number; draw?: () => string | null };
  const start = spied.start!.bind(motion);
  const draw = spied.draw!.bind(motion);
  spied.start = (move, asked) => {
    const steps = start(move, asked);
    if (steps > 0) played.push([names.get(motion["moveData"](move))!, motion["tick"] / 120]);
    return steps;
  };
  spied.draw = () => {
    const name = draw();
    if (name !== null && FACE_RIG.gestures[name] !== undefined) played.push([name, motion["tick"] / 120]);
    return name;
  };
  during();
  delete spied.start;
  delete spied.draw;
  return played;
}
const numbers = (face: Face) => Object.values(face.pose()).filter((value) => typeof value === "number");
const heights = (face: Face) =>
  contours({ ...face.frame(), transform: [1, 0, 0, 1, 0, 0] }, ["eyes"]).map(
    (eye) => Math.max(...eye.map((p) => p[1])) - Math.min(...eye.map((p) => p[1])),
  );

describe("eyes", () => {
  it("only the eye on the side it looks toward grows in the inspect move", () => {
    for (const rig of RIGS) {
      const face = make("idle", rig);
      face.setHover(true);
      run(face, 0.8);
      const round = heights(face);
      face.setHover(false);
      face.play("inspect");
      run(face, 0.95);
      const [left, right] = heights(face) as [number, number];
      expect(face.pose().gazeYaw, rig).toBeLessThan(-17);
      expect(left / right, rig).toBeGreaterThan(1.3);
      // The other eye is as high as the round eye that looks straight ahead.
      expect(right / round[1]!, rig).toBeGreaterThan(0.985);
      expect(right / round[1]!, rig).toBeLessThan(1.015);
    }
  });

  it.each(RIGS)("keep the head's colour around them in every move and every full turn: %s", (rig) => {
    let atRim = 0;
    let least = Infinity;
    let mostTurns = 0;
    for (const move of MOVES) {
      // Tall eyes, then wide eyes with a mouth.
      for (const state of ["idle", "finished"] as const) {
        const face = make(state, rig);
        face.play(move);
        run(face, 1.4, () => {
          const frame = { ...face.frame(), transform: [1, 0, 0, 1, 0, 0] as const };
          const body = contours(frame, ["body"])[0]!;
          for (const eye of contours(frame, ["eyes"])) {
            const depths = eye.map((point) => distanceInside(body, point));
            const rim = depths.map((inside) => inside < RIM + 0.001);
            let turns = 0;
            eye.forEach((a, i) => {
              const [p, q] = [eye[i - 2], eye[i - 1]];
              if (p && q && rim[i] && rim[i - 1] && rim[i - 2]) {
                if ((q[0] - p[0]) * (a[0] - q[0]) + (q[1] - p[1]) * (a[1] - q[1]) < -1e-6) turns++;
              }
              // The line between two points must keep its distance too.
              const b = eye[(i + 1) % eye.length]!;
              for (const inside of [depths[i]!, distanceInside(body, [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2])]) {
                least = Math.min(least, inside);
                if (inside < RIM + 0.001) atRim++;
              }
            });
            mostTurns = Math.max(mostTurns, turns);
          }
        });
      }
    }
    expect(least).toBeGreaterThan(0.25);
    // An outline that goes back and forth along the rim shows as a dotted line. One may start or end with a short stub.
    expect(mostTurns).toBeLessThan(3);
    // The check is worth something only when eyes do reach the rim.
    expect(atRim).toBeGreaterThan(50);
  });

  it("lie further inside the head than the rim is wide in every rest picture", () => {
    for (const rig of RIGS) {
      for (const state of STATES) {
        const frame = { ...make(state, rig).rest(), transform: [1, 0, 0, 1, 0, 0] as const };
        const body = contours(frame, ["body"])[0]!;
        for (const point of contours(frame, ["eyes"]).flat()) expect(distanceInside(body, point), rig + " " + state).toBeGreaterThan(RIM);
      }
    }
  });

  it("keep clear of the outline in every direction and in dragged poses", () => {
    for (const shape of Object.keys(SHAPES) as (keyof typeof SHAPES)[]) {
      const member = FACE_RIG.member.shapes[shape];
      const head = new MemberHead(FACE_RIG, member);
      const out = head.picture();
      for (let yaw = 0; yaw < 360; yaw += 24) {
        for (let pitch = -64; pitch <= 64; pitch += 32) {
          const pose = { ...newPose(), headYaw: yaw, gazeYaw: yaw, headPitch: pitch, gazePitch: pitch };
          out.clear();
          head.draw(out, FACE_RIG.art.finished, pose);
          out.finish();
          const frame = { transform: [1, 0, 0, 1, 0, 0] as const, layers: out.layers, lift: 0 };
          const body = contours(frame, ["body"])[0]!;
          for (let i = 0; i < 90; i++) {
            const [dx, dy] = [Math.cos((i * Math.PI) / 45), Math.sin((i * Math.PI) / 45)];
            [head.x, head.y] = [member.centre[0] + 30 * dx, member.centre[1] + 30 * dy];
            head.hold();
            // What a search over all points of the outline gives, so none that matters is left out.
            let edge = Infinity;
            for (const [x, y] of body) {
              const [px, py] = [x - member.centre[0], y - member.centre[1]];
              const along = px * dx + py * dy;
              const room = RIM * RIM - (px * dy - py * dx) ** 2;
              if (room > 0 && along > 0) edge = Math.min(edge, along - Math.sqrt(room));
            }
            expect(Math.hypot(head.x - member.centre[0], head.y - member.centre[1]), shape + " " + yaw + " " + pitch).toBeCloseTo(edge, 4);
          }
          // Steep sides and notches make the rim narrower than RIM. docs/MOTION.md names the least, 0.17.
          for (const point of contours(frame, ["eyes"]).flat()) expect(distanceInside(body, point), shape + " " + yaw + " " + pitch).toBeGreaterThan(0.17);
        }
      }
    }
  });

  it("are gone while the head shows its back", () => {
    for (const rig of RIGS) {
      const face = make("idle", rig);
      face.play("spin");
      let gone = 0;
      run(face, 1.2, () => {
        if (face.frame().layers.find((layer) => layer.role === "eyes")!.ends.length === 0) gone++;
      });
      expect(gone, rig).toBeGreaterThan(5);
    }
  });

  it("close before a state change swaps them", () => {
    const face = make("idle");
    run(face, 0.2);
    face.setState("failed");
    let before = face.pose().open;
    for (let i = 0; i < 40 && face.pose().art === "idle"; i++) {
      before = face.pose().open;
      face.advance(1000 / 120);
    }
    expect(face.pose().art).toBe("failed");
    expect(before).toBeLessThan(0.1);
    expect(face.pose().open).toBeLessThan(0.1);
  });
});

describe("two minutes in every state", () => {
  it("give finite numbers in every shape, and full turns stay 15 seconds apart", () => {
    let turns = 0;
    for (const rig of RIGS) {
      for (const state of STATES) {
        const face = make(state, rig, 96, rig + state);
        let last = -Infinity;
        let turned = false;
        run(face, 120, (time) => {
          for (const value of numbers(face)) if (!Number.isFinite(value)) throw new Error(rig + " " + state + " " + time);
          if (Math.round(time * 60) % 30 === 0) {
            const frame = face.frame();
            const all = [...frame.transform, frame.lift, ...frame.layers.flatMap((layer) => [layer.opacity, ...layer.points])];
            if (!all.every(Number.isFinite)) throw new Error(rig + " " + state + " frame " + time);
          }
          const { gazeYaw, gazePitch } = face.pose();
          const turning = Math.abs(gazeYaw) > 180 || Math.abs(gazePitch) > 180;
          if (turning && !turned) {
            // A spin and a flip pass half a turn at slightly different times after they start.
            expect(time - last, rig + " " + state).toBeGreaterThan(14.8);
            last = time;
            turns++;
          }
          turned = turning;
        });
      }
    }
    expect(turns).toBeGreaterThan(RIGS.length * 3);
  }, 60_000);

  it("rest at least 40 percent of idle, of working and waiting after a minute, and 95 percent asleep", () => {
    const share = (state: FaceState, bot: number, from: number, to: number) => {
      const face = make(state, bot % 2 === 0 ? "goat" : "ghost", 96, "bot-" + bot);
      let resting = 0;
      let frames = 0;
      run(face, to, (time) => {
        if (time <= from) return;
        frames++;
        if (face.nextWakeMs() > 0) resting++;
      });
      return resting / frames;
    };
    for (let bot = 0; bot < 60; bot++) {
      expect(share("idle", bot, 0, 120), "idle " + bot).toBeGreaterThan(0.4);
      expect(share("working", bot, 60, 180), "working " + bot).toBeGreaterThan(0.4);
      expect(share("waiting", bot, 60, 180), "waiting " + bot).toBeGreaterThan(0.4);
      expect(share("sleeping", bot, 15, 120), "sleeping " + bot).toBeGreaterThan(0.95);
    }
    // The first minute of work stays lively.
    expect(share("working", 0, 0, 60)).toBe(0);
  }, 60_000);
});

describe("time", () => {
  it("skipping a rest gives the same pose as stepping through it", () => {
    for (const state of STATES) {
      for (const sizePx of [24, 40, 96]) {
        const stepped = make(state, "goat", sizePx);
        const skipped = make(state, "goat", sizePx);
        // Both show a frame at every multiple of 1/60 s, but one leaves out the frames of a rest.
        let shown = 0;
        let skips = 0;
        for (let i = 1; i <= 120 * 60; i++) {
          stepped.advance(FRAME);
          if (skipped.nextWakeMs() > (i - shown) * FRAME + 0.001) {
            skips++;
            continue;
          }
          skipped.advance((i - shown) * FRAME);
          shown = i;
          const a = numbers(stepped);
          const b = numbers(skipped);
          a.forEach((value, k) => {
            if (Math.abs(value - b[k]!) > 1e-6) throw new Error(state + " " + sizePx + "px differs at frame " + i);
          });
        }
        if (state !== "reading") expect(skips, state).toBeGreaterThan(1000);
      }
    }
  });

  it("does not sleep through anything it has planned", () => {
    for (const state of STATES) {
      const resting = make(state);
      const awake = make(state);
      run(resting, 90, (time) => {
        // An input that changes nothing ends the rest, so this face looks at its plans in every frame.
        awake.setHover(false);
        awake.advance(FRAME);
        const b = numbers(awake);
        numbers(resting).forEach((value, i) => {
          if (Math.abs(value - b[i]!) > 0.05) throw new Error(state + " differs at " + time + " s");
        });
      });
    }
  });

  it("does not change the picture while it says it rests", () => {
    const face = make("idle");
    let before: number[] | null = null;
    let compared = 0;
    run(face, 60, () => {
      if (face.nextWakeMs() === 0) {
        before = null;
        return;
      }
      if (before !== null) {
        expect(numbers(face)).toEqual(before);
        compared++;
      }
      before = numbers(face);
    });
    expect(compared).toBeGreaterThan(500);
  });

  it("counts a rest in full and motion at most 50 ms in one call", () => {
    const face = make("connecting");
    face.advance(FRAME);
    expect(face.nextWakeMs()).toBeGreaterThan(60_000);
    const moving = make("idle");
    moving.play("spin");
    const whole = make("idle");
    whole.play("spin");
    moving.advance(50);
    whole.advance(5_000);
    expect(numbers(whole)).toEqual(numbers(moving));
  });

  it("resets the wait on input, and only on input", () => {
    const resting = () => {
      const face = make("connecting");
      face.advance(100);
      expect(face.nextWakeMs()).toBeGreaterThan(0);
      return face;
    };
    const calls: Record<string, (face: Face) => void> = {
      setState: (face) => face.setState("idle"),
      setSize: (face) => face.setSize(80),
      play: (face) => face.play("nod"),
      lookAt: (face) => face.lookAt(0, 0, 10),
      setHover: (face) => face.setHover(true),
      tap: (face) => face.tap(),
      dragStart: (face) => face.dragStart(),
      dragBy: (face) => face.dragBy(1, 1, 16),
      dragEnd: (face) => face.dragEnd(),
    };
    for (const [name, call] of Object.entries(calls)) {
      const face = resting();
      call(face);
      expect(face.nextWakeMs(), name).toBe(0);
    }
    const face = resting();
    const wait = face.nextWakeMs();
    face.frame();
    face.rest();
    expect(face.nextWakeMs()).toBe(wait);
    face.advance(10);
    expect(face.nextWakeMs()).toBeCloseTo(wait - 10, 6);
  });

  it("takes any number from outside", () => {
    const face = make("idle");
    for (const bad of [Number.NaN, Infinity, -Infinity, -5]) {
      face.advance(bad);
      face.lookAt(bad, bad, bad);
      face.dragStart();
      face.dragBy(bad, bad, bad);
      face.dragEnd();
      face.setSize(bad);
      face.setSize(96);
    }
    run(face, 2, () => expect(numbers(face).every(Number.isFinite)).toBe(true));
  });
});

describe("states", () => {
  it("settle asleep in the sleeping rest picture, at every size", () => {
    for (const sizePx of [24, 40, 96]) {
      const face = make("idle", "goat", sizePx);
      run(face, 1);
      face.setState("sleeping");
      run(face, 14);
      const layers = JSON.stringify(face.rest().layers.map((layer) => [...layer.ends]));
      const rest = Array.from(face.rest().layers[2]!.points);
      expect(face.nextWakeMs()).toBeGreaterThan(0);
      expect(JSON.stringify(face.frame().layers.map((layer) => [...layer.ends]))).toBe(layers);
      face.frame().layers[2]!.points.forEach((value, i) => expect(value).toBeCloseTo(rest[i]!, 4));
    }
  });

  it("open the sleeping mouth twice, at hero size only", () => {
    const mouths = (sizePx: number) => {
      const face = make("sleeping", "goat", sizePx);
      let opened = 0;
      let open = false;
      run(face, 30, () => {
        const now = face.frame().layers[2]!.ends.length === 3;
        if (now && !open) opened++;
        open = now;
      });
      return opened;
    };
    expect(mouths(96)).toBe(2);
    expect(mouths(40)).toBe(0);
  });

  it("play wake when they leave sleeping: half open, shut, wide", () => {
    for (const sizePx of [24, 96]) {
      const face = make("sleeping", "goat", sizePx);
      run(face, 1);
      face.setState("idle");
      const lids: number[] = [];
      let round = 0;
      run(face, 1.4, () => {
        lids.push(face.pose().open);
        round = Math.max(round, face.pose().round);
      });
      expect(lids[26]!).toBeCloseTo(0.5, 1);
      expect(lids[41]!).toBeLessThan(0.1);
      expect(Math.max(...lids)).toBeGreaterThan(1.1);
      if (sizePx === 24) expect(round).toBe(0);
      else expect(round).toBeGreaterThan(0.85);
    }
  });

  it("never draw the same move twice in a row from a shuffled bag", () => {
    const idle = { ...FACE_RIG.states.idle, blink: false, bag: ["up", "up", "up", "flick"] };
    const rig = { ...FACE_RIG, states: { ...FACE_RIG.states, idle } };
    const face = new Face({ rig: "goat", seed: "bag", sizePx: 96, state: "idle" }, rig);
    const drawn: string[] = [];
    let up = false;
    let flick = false;
    run(face, 60, () => {
      const pose = face.pose();
      if (pose.gazePitch > 10 && !up) drawn.push("up");
      up = pose.gazePitch > 10;
      // The left ear swings to about 16 degrees once per flick; the rebounds stay under 10.
      if (pose.flapLeft > 10 && !flick) drawn.push("flick");
      if (pose.flapLeft > 10) flick = true;
      else if (pose.flapLeft < 2) flick = false;
    });
    // About one move every three seconds.
    expect(drawn.length).toBeGreaterThan(17);
    drawn.slice(1).forEach((name, i) => expect(name).not.toBe(drawn[i]));
  });

  it("celebrate another way each time, without a full turn in the 15 seconds after one", () => {
    const seen = new Set<string>();
    for (const sizePx of [24, 96]) {
      for (let bot = 0; bot < 12; bot++) {
        const face = make("idle", "goat", sizePx, "bot-" + bot);
        let last = "";
        let turnedAt = -Infinity;
        for (let i = 0; i < 12; i++) {
          // Two short waits, then one that lets the face turn again.
          run(face, i % 3 === 2 ? 16 : 1);
          const played = moves(face, () => {
            face.setState("finished");
            run(face, 4);
          });
          const names = played.map(([name]) => name).join(" ");
          expect(played).toHaveLength(2);
          expect(names).not.toBe(last);
          for (const [name, at] of played) {
            if (name !== "spin" && name !== "flip") continue;
            expect(at - turnedAt).toBeGreaterThanOrEqual(15);
            turnedAt = at;
          }
          last = names;
          if (sizePx === 96) seen.add(names);
          face.setState("idle");
        }
      }
    }
    expect([...seen].sort()).toEqual(["flip nod", "hop headbutt", "hop hop", "hop spin", "nod hop"]);
  });

  it("put a headbutt into work about as often as a spin or a flip, and never two big moves in a row", () => {
    const BIG = ["spin", "flip", "headbutt", "bump", "hop"];
    for (const [rig, butt] of [["goat", "headbutt"], ["cat", "bump"]] as const) {
      for (const state of ["idle", "working", "waiting"] as const) {
        const count: Record<string, number> = {};
        for (let bot = 0; bot < 20; bot++) {
          const face = make(state, rig, 96, "bot-" + bot);
          const played = moves(face, () => run(face, 300));
          played.forEach(([name], i) => {
            count[name] = (count[name] ?? 0) + 1;
            if (i > 0 && BIG.includes(name)) expect(BIG, rig + " " + state + " " + bot).not.toContain(played[i - 1]![0]);
          });
          // The face stays lively enough to see it, also when nobody touches it.
          expect(played.find(([name]) => name === butt)![1], rig + " " + state + " " + bot).toBeLessThan(60);
        }
        const small = Object.entries(count).filter(([name]) => !BIG.includes(name)).reduce((sum, [, n]) => sum + n, 0);
        const all = Object.values(count).reduce((sum, n) => sum + n, 0);
        expect(small / all, rig + " " + state).toBeGreaterThan(0.7);
        if (state !== "working") continue;
        const turn = (count.spin! + count.flip!) / 2;
        expect(count[butt]! / turn).toBeGreaterThan(0.7);
        expect(count[butt]! / turn).toBeLessThan(1.8);
      }
    }
  }, 60_000);

  it("never put the call of a waiting bot right after a big move", () => {
    const opened = { hop: 0, nod: 0 };
    for (let bot = 0; bot < 200; bot++) {
      const face = make("working", "goat", 96, "thr-" + bot);
      const work = moves(face, () => run(face, 20 + (bot % 40)));
      const call = moves(face, () => {
        face.setState("waiting");
        run(face, 0.5);
      })[0]![0];
      const last = work.at(-1)![0];
      const wasBig = FACE_RIG.moves[last as "hop"]?.big === true;
      expect(call, "after " + last).toBe(wasBig ? "nod" : "hop");
      opened[call as "hop" | "nod"]++;
    }
    expect(opened.nod).toBeGreaterThan(10);
    expect(opened.hop).toBeGreaterThan(100);
  });

  it("never repeat the move that a state opened with or a person asked for", () => {
    const repeats = (played: readonly (readonly [string, number])[]) => played.filter(([name], i) => i > 0 && name === played[i - 1]![0]);
    for (let bot = 0; bot < 200; bot++) {
      const called = make("working", "goat", 96, "thr-" + bot);
      run(called, 20 + (bot % 40));
      expect(repeats(moves(called, () => {
        called.setState("waiting");
        run(called, 8);
      })), "waiting, thr-" + bot).toEqual([]);

      const done = make("working", "cat", 96, "thr-" + bot);
      run(done, 5);
      done.setState("finished");
      const celebration = moves(done, () => run(done, 4));
      const rest = moves(done, () => {
        done.setState("idle");
        run(done, 20);
      });
      expect(repeats([celebration.at(-1)!, ...rest]), "idle, thr-" + bot).toEqual([]);

      const asked = make("idle", "goat", 96, "thr-" + bot);
      expect(repeats(moves(asked, () => {
        asked.play("nod");
        run(asked, 20);
      })), "asked, thr-" + bot).toEqual([]);
    }
  });

  it("give two bots a different order and the same bot the same one", () => {
    const path = (seed: string) => {
      const face = make("idle", "goat", 96, seed);
      const poses: number[] = [];
      run(face, 20, () => poses.push(Math.round(face.pose().gazeYaw)));
      return poses.join();
    };
    expect(path("a")).toBe(path("a"));
    expect(path("a")).not.toBe(path("b"));
  });

  it("do not jump when a move, a state or a size cuts another move short", () => {
    for (const cut of [(face: Face) => face.play("spin"), (face: Face) => face.setState("sleeping"), (face: Face) => face.setSize(40)]) {
      const face = make("idle");
      face.play("flip");
      run(face, 0.5);
      const before = { ...face.pose() };
      cut(face);
      const after = face.pose();
      for (const key of ["headYaw", "headPitch"] as const) {
        const turned = after[key] - before[key];
        expect(turned - 360 * Math.round(turned / 360)).toBeCloseTo(0, 6);
      }
      expect(after.ty).toBeCloseTo(before.ty, 6);
      expect(after.sq).toBeCloseTo(before.sq, 6);
    }
  });
});

describe("interruptions", () => {
  it("let a move the person asked for go on when the state changes", () => {
    // Sending a message nods, and the bot starts to read in the same moment.
    for (const wait of [0, 1, 6]) {
      const face = make("idle");
      run(face, 0.1);
      face.play("nod");
      for (let i = 0; i < wait; i++) face.advance(FRAME);
      face.setState("reading");
      let low = 0;
      run(face, 0.6, () => (low = Math.min(low, face.pose().headPitch)));
      expect(low).toBeLessThan(-20);
      expect(face.pose().art).toBe("reading");
    }
  });

  it("never move the face faster than a move does", () => {
    const angle = (value: number) => Math.abs(value - 360 * Math.round(value / 360));
    const cuts: readonly ((face: Face, i: number) => void)[] = [
      (face, i) => face.setState(STATES[i % STATES.length]!),
      (face, i) => face.play(MOVES[i % MOVES.length]!),
      (face) => face.setSize(40),
      (face) => face.setSize(24),
      (face) => face.tap(),
      (face) => {
        face.setState("failed");
        face.dragStart();
        face.dragBy(1, 1, 16);
      },
    ];
    let n = 0;
    for (const start of STATES) {
      for (const move of MOVES) {
        for (let steps = 5; steps < 170; steps += 11) {
          for (const cut of cuts) {
            const face = make(start);
            run(face, 0.4);
            face.play(move);
            for (let i = 0; i < steps; i++) face.advance(1000 / 120);
            const before = { ...face.pose() };
            cut(face, n++);
            face.advance(1000 / 120);
            const after = face.pose();
            const name = start + " " + move + " " + steps + " " + cuts.indexOf(cut);
            // A spin turns about 8 degrees in a step. A blink closes by at most 0.2, or 0.4 when it takes over.
            for (const key of ["gazeYaw", "gazePitch", "headYaw", "headPitch", "roll"] as const) {
              if (angle(after[key] - before[key]) > 11) throw new Error(name + " " + key);
            }
            if (Math.abs(after.ty - before.ty) > 0.3) throw new Error(name + " ty");
            if (Math.abs(after.open - before.open) > 0.4) throw new Error(name + " open " + before.open + " " + after.open);
          }
        }
      }
    }
    expect(n).toBeGreaterThan(5000);
  }, 60_000);

  it("keep the eyes shut when the state changes twice in a row", () => {
    const face = make("idle");
    run(face, 0.2);
    face.setState("working");
    for (let i = 0; i < 9; i++) face.advance(1000 / 120);
    expect(face.pose().open).toBeLessThan(0.1);
    face.setState("failed");
    while (face.pose().art !== "failed") {
      expect(face.pose().open).toBeLessThan(0.1);
      face.advance(1000 / 120);
    }
  });

  it("turn a cut flip upright while a finger holds the face", () => {
    const face = make("working");
    face.dragStart();
    face.play("flip");
    run(face, 0.6);
    face.play("nod");
    run(face, 2);
    const { headPitch } = face.pose();
    expect(Math.abs(headPitch - 360 * Math.round(headPitch / 360))).toBeLessThan(5);
  });

  it("keep the look of an inspect that goes on in the next state", () => {
    const yaws = (state: FaceState | null) => {
      const face = make("idle");
      run(face, 0.2);
      face.play("inspect");
      const seen: number[] = [];
      run(face, 2.1, (time) => {
        if (state !== null && Math.abs(time - 0.55) < 0.001) face.setState(state);
        seen.push(face.pose().gazeYaw);
      });
      return seen;
    };
    const alone = yaws(null);
    yaws("reading").forEach((yaw, i) => expect(yaw).toBeCloseTo(alone[i]!, 6));
  });

  it("make the next state's own moves wait for the one that was asked", () => {
    const face = make("idle");
    run(face, 0.2);
    face.play("nod");
    face.setState("finished");
    let lift = 0;
    run(face, 0.75, () => (lift = Math.max(lift, face.frame().lift)));
    expect(lift).toBeLessThan(0.1);
    run(face, 0.8, () => (lift = Math.max(lift, face.frame().lift)));
    expect(lift).toBeGreaterThan(2);
  });

  it("keep the finished spin when the person taps between the hop and the spin", () => {
    const hopAndSpin = { ...FACE_RIG.states.finished, enter: [FACE_RIG.states.finished.enter[0]!] };
    const rig = { ...FACE_RIG, states: { ...FACE_RIG.states, finished: hopAndSpin }, touch: { ...FACE_RIG.touch, taps: ["nod" as const] } };
    const face = new Face({ rig: "goat", seed: "bot", sizePx: 96, state: "finished" }, rig);
    run(face, 1.05);
    face.tap();
    let most = 0;
    run(face, 2.95, () => (most = Math.max(most, face.pose().gazeYaw)));
    expect(most).toBeGreaterThan(330);
  });

  it("do not add up the waits of requests that replace each other", () => {
    const face = make("idle");
    run(face, 0.2);
    face.setState("finished");
    let started = 0;
    for (let i = 0; i < 5; i++) {
      face.play("nod");
      run(face, 0.05);
    }
    run(face, 3, (time) => {
      if (started === 0 && face.frame().lift > 1) started = time + 0.25;
    });
    // The last nod starts after 0.2 s and takes 0.8 s, then the hop needs a moment to lift off.
    expect(started).toBeGreaterThan(1);
    expect(started).toBeLessThan(1.5);
  });
});

describe("sizes", () => {
  it("follow the rules of the design", () => {
    expect([16, 20, 20.9, 21, 27, 28, 55, 56, 200].map((px) => faceSizeRule(px).name)).toEqual([
      "still", "still", "still", "small", "small", "medium", "medium", "hero", "hero",
    ]);
    expect(FACE_RIG.sizes.map((size) => size.fps)).toEqual([0, 30, 30, 60]);
  });

  it("stay still up to 20 px and show the rest picture", () => {
    const face = make("working", "goat", 20);
    run(face, 30);
    expect(Array.from(face.frame().layers[2]!.points)).toEqual(Array.from(face.rest().layers[2]!.points));
    expect(face.nextWakeMs()).toBeGreaterThan(60_000);
  });

  it("nod instead of a full turn below 28 px, and jump half as high below 56 px", () => {
    const peak = (sizePx: number, move: FaceMove) => {
      const face = make("idle", "goat", sizePx);
      face.play(move);
      let yaw = 0;
      let lift = 0;
      run(face, 1.3, () => {
        yaw = Math.max(yaw, Math.abs(face.pose().gazeYaw), Math.abs(face.pose().gazePitch));
        lift = Math.max(lift, face.frame().lift);
      });
      return { yaw, lift };
    };
    expect(peak(24, "spin").yaw).toBeLessThan(40);
    expect(peak(24, "flip").yaw).toBeLessThan(40);
    expect(peak(40, "flip").lift / peak(96, "flip").lift).toBeCloseTo(0.5, 1);
  });

  it("take touch only at hero size", () => {
    const pose = (sizePx: number, touch: boolean) => {
      const face = make("idle", "goat", sizePx);
      if (touch) {
        face.lookAt(1, 1, 1000);
        face.setHover(true);
        face.tap();
        face.dragStart();
        face.dragBy(50, 0, 16);
      }
      run(face, 0.4);
      return numbers(face);
    };
    expect(pose(40, true)).toEqual(pose(40, false));
    expect(pose(96, true)).not.toEqual(pose(96, false));
  });

  it("draw inside the bounds they export", () => {
    const names = [24, 40, 96];
    for (const sizePx of names) {
      const { bounds } = faceSizeRule(sizePx);
      const seen: [number, number, number, number] = [Infinity, Infinity, -Infinity, -Infinity];
      for (const rig of RIGS) {
        const face = make("idle", rig, sizePx);
        const look = () => {
          for (const contour of contours(face.frame(), ["back", "body", "eyes", "front"])) {
            for (const [x, y] of contour) {
              seen[0] = Math.min(seen[0], x);
              seen[1] = Math.min(seen[1], y);
              seen[2] = Math.max(seen[2], x);
              seen[3] = Math.max(seen[3], y);
            }
          }
        };
        for (const move of MOVES) {
          face.play(move);
          run(face, 1.5, look);
        }
        for (const state of STATES) {
          face.setState(state);
          run(face, 4, look);
        }
      }
      expect(seen[0], sizePx + " left").toBeGreaterThan(bounds[0]);
      expect(seen[1], sizePx + " top").toBeGreaterThan(bounds[1]);
      expect(seen[2], sizePx + " right").toBeLessThan(bounds[2]);
      expect(seen[3], sizePx + " bottom").toBeLessThan(bounds[3]);
      // Bounds far larger than the drawing would waste space in every client.
      seen.forEach((value, i) => expect(Math.abs(value - bounds[i]!), sizePx + " side " + i).toBeLessThan(2));
    }
  }, 60_000);
});

describe("touch", () => {
  it("answers every tap with another move", () => {
    const seen = new Set<string>();
    const orders = new Set<string>();
    for (let bot = 0; bot < 6; bot++) {
      const face = make("connecting", "goat", 96, "bot-" + bot);
      const played = moves(face, () => {
        for (let i = 0; i < 30; i++) {
          face.tap();
          run(face, 3);
        }
      }).map(([name]) => name);
      expect(played).toHaveLength(30);
      played.slice(1).forEach((name, i) => expect(name).not.toBe(played[i]));
      played.forEach((name) => seen.add(name));
      orders.add(played.join());
    }
    expect([...seen].sort()).toEqual([...FACE_RIG.touch.taps].sort());
    expect(orders.size).toBe(6);
  });

  it("gets dizzy after four quick taps", () => {
    const face = make("idle");
    for (let i = 0; i < 4; i++) {
      face.tap();
      // A fifth tap in the same frame does not end the dizzy spin.
      if (i === 3) face.tap();
      run(face, 0.1);
    }
    let turned = 0;
    run(face, 1.2, () => (turned = Math.max(turned, face.pose().gazeYaw)));
    expect(turned).toBeGreaterThan(330);
  });

  it("turns with a drag, keeps the speed and comes back to the front", () => {
    const face = make("idle");
    face.dragStart();
    for (let i = 0; i < 10; i++) {
      face.dragBy(6, 0, 16);
      face.advance(16);
    }
    const released = face.pose().headYaw;
    expect(released).toBeCloseTo((60 * 170) / 96, 0);
    face.dragEnd();
    run(face, 0.05);
    expect(Math.sin(((face.pose().headYaw - released) * Math.PI) / 180)).toBeGreaterThan(0);
    run(face, 0.8);
    const turns = face.pose().headYaw / 360;
    expect(Math.abs(turns - Math.round(turns)) * 360).toBeLessThan(25);
  });
});

describe("still.ts", () => {
  it("gives names and size rules without loading the engine or the rig", () => {
    const seen = new Set<string>();
    const visit = (url: URL) => {
      if (seen.has(url.pathname)) return;
      seen.add(url.pathname);
      expect(existsSync(url)).toBe(true);
      for (const [, from] of readFileSync(url, "utf8").matchAll(/^(?:import|export) (?!type\b).* from "([^"]+)"/gm)) visit(new URL(from!, url));
    };
    visit(new URL("../src/engine/still.ts", import.meta.url));
    expect([...seen].map((path) => path.split("/").at(-1)).sort()).toEqual(["math.ts", "sizes.ts", "still.ts"]);
    expect(FACE_RIG.sizes[3]).toEqual(faceSizeRule(56));
  });
});

/** How many degrees a contour turns within this way from each of its points. */
function turns(contour: Contour, way: number) {
  const points = contour.filter((p, i) => {
    const before = contour[(i || contour.length) - 1]!;
    return Math.hypot(p[0] - before[0], p[1] - before[1]) > 1e-3;
  });
  const next = (i: number) => (i + 1) % points.length;
  const steps = points.map((p, i) => [points[next(i)]![0] - p[0], points[next(i)]![1] - p[1]] as const);
  const bend = points.map((_, i) => {
    const [a, b] = [steps[(i || points.length) - 1]!, steps[i]!];
    return (Math.atan2(a[0] * b[1] - a[1] * b[0], a[0] * b[0] + a[1] * b[1]) * 180) / Math.PI;
  });
  return points.map((at, i) => {
    let angle = bend[i]!;
    let gone = Math.hypot(...steps[i]!);
    for (let j = next(i); j !== i && gone <= way; j = next(j)) {
      angle += bend[j]!;
      gone += Math.hypot(...steps[j]!);
    }
    return { angle, at };
  });
}

describe("horns and ears", () => {
  it("each keep one outline without a dent in every move and state", () => {
    for (const start of [...MOVES, ...STATES]) {
      const move = MOVES.find((name) => name === start);
      const face = make(move === undefined ? (start as FaceState) : "idle");
      if (move !== undefined) face.play(move);
      let dents = 0;
      let furthest = 0;
      run(face, move === undefined ? 6 : 1.6, () => {
        const parts = contours({ ...face.frame(), transform: [1, 0, 0, 1, 0, 0] }, ["back", "front"]);
        expect(parts, start).toHaveLength(4);
        furthest = Math.max(furthest, Math.abs(face.pose().flapLeft), Math.abs(face.pose().flapRight));
        for (const part of parts) {
          part.forEach((a, i) => {
            const b = part[(i + 1) % part.length]!;
            const c = part[(i + 2) % part.length]!;
            // Clockwise on screen, so an outline without a dent never turns the other way.
            if ((b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]) < -1e-4) dents++;
          });
        }
      });
      expect(dents, start).toBe(0);
      // The ears really bend, which is what used to fold them.
      if (start === "spin" || start === "flip") expect(furthest, start).toBeGreaterThan(35);
    }
  });

  it("are round in every move and state, except at the tips of the horns and where two parts meet", () => {
    for (const start of [...MOVES, ...STATES]) {
      const move = MOVES.find((name) => name === start);
      const face = make(move === undefined ? (start as FaceState) : "idle");
      if (move !== undefined) face.play(move);
      let most = 0;
      let where = "";
      run(face, move === undefined ? 6 : 1.6, (time) => {
        const frame = { ...face.frame(), transform: [1, 0, 0, 1, 0, 0] as const };
        const parts = contours(frame, ["back", "front"]);
        const body = contours(frame, ["body"])[0]!;
        for (const part of parts) {
          const bends = turns(part, 0.1);
          const sharpest = bends.reduce((a, b) => (b.angle > a.angle ? b : a));
          for (const { angle, at } of bends) {
            // Only the tip of a horn turns by more than 45 degrees in one place.
            if (angle <= most || (sharpest.angle > 45 && Math.hypot(at[0] - sharpest.at[0], at[1] - sharpest.at[1]) < 0.7)) continue;
            // What lies in the head or in another part, or meets it here, is no edge of its own.
            if ([body, ...parts].some((other) => other !== part && distanceInside(other, at) > -0.05)) continue;
            most = angle;
            where = start + " " + time.toFixed(2) + " s at " + at.map((n) => n.toFixed(1)).join(",");
          }
        }
      });
      // A round ear end turns by 13 degrees in 0.1 units, two pixels at 400 px. A corner a person sees turns by 28.
      expect(most, where).toBeLessThan(20);
      expect(most, start).toBeGreaterThan(5);
    }
  });
});

describe("a failed face", () => {
  it.each(RIGS)("keeps a frown that can be read: %s", (rig) => {
    const face = make("failed", rig);
    run(face, 5);
    const [left, right, mouth] = contours({ ...face.frame(), transform: [1, 0, 0, 1, 0, 0] }, ["eyes"]);
    const xs = mouth!.map(([x]) => x);
    const from = Math.min(...xs);
    const wide = Math.max(...xs) - from;
    /** Top and bottom of the mouth at a share of its width. */
    const at = (share: number) => {
      const x = from + wide * share;
      const ys = mouth!.flatMap((a, i) => {
        const b = mouth![(i + 1) % mouth!.length]!;
        return a[0] <= x !== b[0] <= x ? [a[1] + ((b[1] - a[1]) * (x - a[0])) / (b[0] - a[0])] : [];
      });
      return [Math.min(...ys), Math.max(...ys)] as const;
    };
    const [start, middle, end] = [at(0.12), at(0.5), at(0.88)];
    const height = ([top, bottom]: readonly [number, number]) => (top + bottom) / 2;
    // At rest the mouth is 3.55 wide and its corners hang 0.42 below its middle.
    expect(wide).toBeGreaterThan(3.3);
    expect((height(start) + height(end)) / 2 - height(middle), "corners below the middle").toBeGreaterThan(0.18);
    for (const [top, bottom] of [start, middle, end]) expect(bottom - top, "thickness").toBeGreaterThan(0.6);
    for (const eye of [left!, right!]) for (const point of mouth!) expect(distanceInside(eye, point), "room to the eyes").toBeLessThan(-0.9);
  });
});

describe("frames", () => {
  it("have five layers in paint order, clockwise contours and matching ends", () => {
    const area = (contour: readonly (readonly [number, number])[]) =>
      contour.reduce((sum, a, i) => {
        const b = contour[(i + 1) % contour.length]!;
        return sum + a[0] * b[1] - b[0] * a[1];
      }, 0);
    for (const rig of RIGS) {
      const face = make("idle", rig);
      for (const move of MOVES) {
        face.play(move);
        run(face, 1.4, () => {
          const frame = face.frame();
          expect(frame.layers.map((layer) => layer.role)).toEqual(["back", "body", "eyes", "front", "near"]);
          for (const layer of frame.layers) expect(layer.ends.at(-1) ?? 0).toBe(layer.points.length / 2);
          const plain = { ...frame, transform: [1, 0, 0, 1, 0, 0] as const };
          for (const contour of contours(plain, ["back", "body", "eyes", "front", "near"])) expect(area(contour)).toBeGreaterThan(-1e-3);
        });
      }
    }
  }, 60_000);

  it("reuse their arrays and keep a rest picture apart from a frame", () => {
    const face = createFaceEngine({ rig: "goat", seed: "a", sizePx: 96, state: "idle" });
    const first = face.frame();
    const points = first.layers[1]!.points;
    face.advance(FRAME);
    expect(face.frame()).toBe(first);
    expect(face.frame().layers[1]!.points).toBe(points);
    expect(face.rest()).not.toBe(first);
  });

  it("member shapes bump forward where GOAT gives a headbutt, and that is no nod", () => {
    const peaks = (rig: FaceRigId, move: FaceMove) => {
      const face = make("connecting", rig, 24);
      face.play(move);
      const zoom: number[] = [];
      run(face, 1.4, () => zoom.push(face.pose().zoom));
      return [Math.min(...zoom), Math.max(...zoom)] as const;
    };
    for (const rig of RIGS) {
      const [back, forth] = peaks(rig, "headbutt");
      expect(back, rig).toBeLessThan(0.9);
      expect(forth, rig).toBeGreaterThan(1.15);
      expect(peaks(rig, "nod"), rig).toEqual([1, 1]);
    }
  });

  it("member shapes have no ears, no parts and their own moves", () => {
    const face = make("idle", "cat");
    face.play("flick");
    let yaw = 0;
    run(face, 0.5, () => {
      yaw = Math.max(yaw, Math.abs(face.pose().headYaw));
      expect(face.pose().flapLeft).toBe(0);
      expect(face.frame().layers.filter((layer) => layer.ends.length > 0).map((layer) => layer.role)).toEqual(["body", "eyes"]);
    });
    expect(yaw).toBeGreaterThan(3);
  });
});

describe("random numbers", () => {
  it("seed with FNV-1a over UTF-16 units and never with 0", () => {
    expect(hashSeed("")).toBe(2166136261);
    expect(hashSeed("a")).toBe(0xe40c292c);
    expect(hashSeed("고트")).toBe(2358571397);
  });
  it("keep going for a bot id that hashes to a multiple of the modulus", () => {
    expect(hashSeed("9ooytm") % 2147483647).toBe(0);
    const face = make("working", "goat", 96, "9ooytm");
    const names = new Set(moves(face, () => run(face, 600)).map(([name]) => name));
    expect([...names].sort()).toEqual([...new Set(FACE_RIG.states.working.bag)].sort());
  });
  it("follow the generator of the reference build", () => {
    const random = new Random(1);
    expect([random.between(0, 2147483647), random.between(0, 2147483647), random.between(0, 2147483647)]).toEqual([16807, 282475249, 1622650073]);
  });
});
