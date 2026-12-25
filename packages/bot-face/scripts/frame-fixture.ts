// face-frames.json: scripted cases for GOAT and every member shape, and what the TypeScript engine answers.
import { Face } from "../src/engine/engine.ts";
import { FACE_STATES } from "../src/engine/still.ts";
import type { FaceFrame, FaceMove, FaceRigId, FaceState } from "../src/engine/types.ts";
import { SHAPES } from "../src/shapes.ts";
import { item } from "../src/engine/math.ts";

/** The calls of a case, in order. Three of them write an answer. */
type Call =
  | readonly ["setState", FaceState]
  | readonly ["setSize", number]
  | readonly ["play", FaceMove]
  | readonly ["lookAt", number, number, number]
  | readonly ["setHover", boolean]
  | readonly ["tap"]
  | readonly ["dragStart"]
  | readonly ["dragBy", number, number, number]
  | readonly ["dragEnd"]
  | readonly ["advance", number]
  /** advance(ms) this many times, and a pose after every nth call. */
  | readonly ["run", number, number, number]
  | readonly ["frame"]
  | readonly ["rest"];

interface Case {
  readonly name: string;
  readonly rig: FaceRigId;
  readonly seed: string;
  readonly sizePx: number;
  readonly state: FaceState;
  readonly calls: readonly Call[];
}

const STATES = FACE_STATES;
const MOVES: readonly FaceMove[] = ["inspect", "spin", "flip", "headbutt", "hop", "nod", "shake", "flick", "wake"];

export const POSE_FIELDS = [
  "gazeYaw", "gazePitch", "headYaw", "headPitch", "roll", "tx", "ty", "sq", "zoom", "open", "round", "mouth", "flapLeft", "flapRight",
] as const;

const FRAME = 1000 / 60;
const SLOW_FRAME = 1000 / 30;
/** Seconds at 60 frames per second with this many poses per second. */
const run = (seconds: number, perSecond = 5): Call => ["run", FRAME, Math.round(seconds * 60), Math.round(60 / perSecond)];

const drag = (steps: number, dx: number, dy: number): Call[] =>
  Array.from({ length: steps }, (): Call[] => [["dragBy", dx, dy, 16], ["advance", 16]]).flat();

const TOUCH: readonly Call[] = [
  ["lookAt", 0.8, 0.5, 1400], run(0.6, 10), ["frame"], run(1.4),
  ["lookAt", -1, -1, 700], run(1.2),
  ["setHover", true], run(0.5), ["setHover", false], run(0.5),
  ["tap"], run(1.2), ["tap"], run(1.2), ["tap"], run(0.4), ["frame"], run(1.2), ["tap"], run(1.6),
  ["tap"], ["advance", 120], ["tap"], ["advance", 120], ["tap"], ["advance", 120], ["tap"], run(3),
  ["dragStart"], ...drag(16, 4, 1), run(0.1, 10), ["frame"], ["dragEnd"], run(1.4),
  ["dragStart"], ...drag(8, 14, -3), ["dragEnd"], run(1.6),
  ["dragStart"], ...drag(6, -6, 0), ["advance", 200], ["dragEnd"], run(1),
];

function goatCases(): Case[] {
  const goat = { rig: "goat", sizePx: 96, state: "idle" } as const;
  return [
    ...STATES.map((state): Case => ({ ...goat, name: "goat " + state, seed: "goat-" + state, state, calls: [["rest"], run(9)] })),
    ...MOVES.map((move): Case => {
      const middle: Partial<Record<FaceMove, number>> = { inspect: 0.9, spin: 0.4, flip: 0.45, headbutt: 0.62, wake: 0.95 };
      const at = middle[move];
      return {
        ...goat,
        name: "goat move " + move,
        seed: "move",
        calls: at === undefined ? [["play", move], run(1.4, 10)] : [["play", move], run(at, 10), ["frame"], run(2.8 - at)],
      };
    }),
    { ...goat, name: "goat touch", seed: "touch", calls: TOUCH },
    {
      ...goat,
      name: "goat state changes",
      seed: "changes",
      calls: [
        run(1.2), ["setState", "reading"], run(1.5), ["setState", "working"], run(3), ["setState", "finished"], run(4),
        ["setState", "idle"], run(2), ["setState", "waiting"], ["advance", 300], ["setState", "failed"], run(2),
        ["setState", "connecting"], run(1), ["setState", "sleeping"], run(6), ["setState", "idle"], run(0.5, 10), ["frame"], run(3),
        ["setState", "sleeping"], run(1), ["setState", "waiting"], run(4), ["setState", "finished"], run(3),
      ],
    },
    {
      ...goat,
      name: "goat move cut short",
      seed: "cut",
      calls: [["play", "spin"], run(0.5, 10), ["play", "flip"], run(0.4, 10), ["setState", "working"], run(1.5)],
    },
    {
      ...goat,
      name: "goat sizes",
      seed: "sizes",
      sizePx: 20,
      state: "working",
      calls: [
        ["frame"], ["advance", 5000], ["run", FRAME, 2, 1], ["setSize", 21], ["run", SLOW_FRAME, 90, 6], ["play", "spin"], ["run", SLOW_FRAME, 36, 6],
        ["setSize", 28], ["run", SLOW_FRAME, 90, 6], ["play", "flip"], ["run", SLOW_FRAME, 45, 5], ["setSize", 56], run(2),
        ["setSize", 24], ["setState", "sleeping"], ["run", SLOW_FRAME, 60, 6], ["setState", "idle"], ["run", SLOW_FRAME, 60, 5],
        ["setSize", 16], ["setState", "failed"], ["advance", 100], ["run", FRAME, 1, 1], ["rest"],
      ],
    },
    { ...goat, name: "goat with a seed that hashes to a multiple of the generator's modulus", seed: "9ooytm", state: "working", calls: [run(40, 1)] },
    { ...goat, name: "goat calls with a nod after a hop", seed: "thr-0", state: "working", calls: [["advance", 32000], run(1.5), ["setState", "waiting"], run(1.5)] },
    { ...goat, name: "goat does not nod again after a nod that calls", seed: "thr-33", state: "working", calls: [run(43.9, 1), ["setState", "waiting"], run(3)] },
    { ...goat, name: "goat with a seed outside ASCII", seed: "고트 봇 🐐", calls: [run(8)] },
    { ...goat, name: "goat looks and lets go", seed: "look", state: "connecting", calls: [["lookAt", 0.7, -0.4, 3000], run(4.5), ["lookAt", -0.5, 1, 800], ["advance", 2500], run(1)] },
    {
      ...goat,
      name: "goat asked moves go on",
      seed: "asked",
      calls: [
        run(0.2), ["play", "nod"], ["advance", 25], ["setState", "reading"], run(1.4, 10), ["play", "inspect"], run(0.5), ["setState", "failed"], run(3.5),
        ["setState", "finished"], run(0.4, 10), ["tap"], run(4), ["setState", "sleeping"], run(2.4), ["setState", "waiting"], run(0.4, 10), ["setState", "working"], run(2.5, 10),
        ["tap"], ["advance", 100], ["tap"], ["advance", 100], ["tap"], ["advance", 100], ["tap"], ["tap"], ["advance", 50], ["setState", "idle"], run(3),
      ],
    },
    {
      ...goat,
      name: "goat changes in quick succession",
      seed: "quick",
      calls: [run(0.3), ["setState", "working"], ["advance", 45], ["advance", 30], ["setState", "failed"], ["run", 1000 / 120, 40, 4], ["setState", "waiting"], ["advance", 20], ["setState", "reading"], run(1, 10)],
    },
    {
      ...goat,
      name: "goat drag cut off",
      seed: "cut-drag",
      state: "working",
      calls: [
        ["dragStart"], ...drag(6, 6, 3), ["play", "flip"], run(0.55, 10), ["setState", "waiting"], ["play", "hop"], ...drag(4, 2, 2), run(1, 10), ["advance", 400], run(0.5), ["dragEnd"], run(1),
        ["dragStart"], ...drag(8, 9, 0), ["setSize", 40], run(1, 10), ["dragBy", 20, 0, 16], ["setSize", 96], ["play", "hop"], run(0.35, 10), ["setSize", 40], run(0.6, 10),
        ["setSize", 96], ["play", "headbutt"], run(0.6, 10), ["setSize", 24], run(1, 10),
      ],
    },
    {
      name: "small member",
      rig: "cat",
      seed: "small-member",
      sizePx: 24,
      state: "sleeping",
      calls: [["run", SLOW_FRAME, 30, 6], ["setState", "idle"], ["run", SLOW_FRAME, 60, 3], ["play", "headbutt"], ["run", SLOW_FRAME, 30, 3], ["play", "flip"], ["run", SLOW_FRAME, 30, 3], ["play", "flick"], ["run", SLOW_FRAME, 20, 2], ["frame"]],
    },
    {
      name: "a mouth above a notch",
      rig: "clover",
      seed: "notch",
      sizePx: 96,
      state: "reading",
      calls: [
        run(0.1, 10), ["frame"], run(0.9), ["lookAt", -0.8, -0.6, 900], run(0.6), ["lookAt", 0.8, -0.6, 900], run(0.6), ["frame"],
        ["setState", "failed"], ["lookAt", -0.3, 0, 2500], run(2), ["frame"], ["setState", "idle"], run(0.3, 10), ["frame"],
      ],
    },
    { ...goat, name: "goat two idle minutes", seed: "long-idle", calls: [["run", FRAME, 7200, 90]] },
    { ...goat, name: "goat two working minutes", seed: "long-working", sizePx: 40, state: "working", calls: [["run", SLOW_FRAME, 3600, 45]] },
    { ...goat, name: "goat two sleeping minutes", seed: "long-sleep", state: "sleeping", calls: [["run", FRAME, 7200, 120]] },
    {
      ...goat,
      name: "goat long waits",
      seed: "waits",
      calls: [run(1), ["advance", 1500], run(0.5), ["advance", 700], run(0.5), ["advance", 4000], run(0.5), ["advance", 65000], run(6)],
    },
  ];
}

function shapeCases(): Case[] {
  return (Object.keys(SHAPES) as (keyof typeof SHAPES)[]).map((shape, i): Case => ({
    name: shape,
    rig: shape,
    seed: "member-" + shape,
    sizePx: i % 4 === 3 ? 40 : 96,
    state: item(STATES, i % STATES.length),
    calls: [
      run(3), ["setState", item(STATES, (i + 3) % STATES.length)], run(3),
      ["play", "inspect"], run(0.9), ["frame"], ["play", "flip"], run(0.45), ["frame"], run(1),
      ["play", item(MOVES, (i + 3) % MOVES.length)], run(1),
      ["lookAt", 0.6, -0.7, 600], ["tap"], run(1.4), ["dragStart"], ...drag(10, 7, 2), ["dragEnd"], run(1.2),
      ["setState", "sleeping"], run(1.6), ["rest"], ["setState", item(STATES, (i + 5) % (STATES.length - 1))], run(2.4),
    ],
  }));
}

/** Horns and ears have most of the points, and neighbouring ones lie on the same ball. The file holds every second one. */
const PARTS_EVERY = 2;
const everyPoint = (role: string) => (role === "body" || role === "eyes" ? 1 : PARTS_EVERY);

const digits = (value: number, places: number) => {
  const rounded = Number(value.toFixed(places));
  return rounded === 0 ? 0 : rounded;
};

function poseRow(face: Face): (number | string)[] {
  const pose = face.pose();
  return [...POSE_FIELDS.map((field) => digits(pose[field], 3)), digits(face.nextWakeMs(), 1), pose.art];
}

const picture = (frame: FaceFrame) => ({
  transform: frame.transform.map((n) => digits(n, 5)),
  lift: digits(frame.lift, 3),
  layers: frame.layers.map((layer) => ({
    role: layer.role,
    opacity: digits(layer.opacity, 3),
    ends: [...layer.ends],
    points: Array.from(layer.points)
      .filter((_, i) => Math.floor(i / 2) % everyPoint(layer.role) === 0)
      .map((n) => digits(n, 3)),
  })),
});

export function replay(face: Face, calls: readonly Call[]) {
  const poses: (number | string)[][] = [];
  const pictures: ReturnType<typeof picture>[] = [];
  for (const call of calls) {
    switch (call[0]) {
      case "setState": face.setState(call[1]); break;
      case "setSize": face.setSize(call[1]); break;
      case "play": face.play(call[1]); break;
      case "lookAt": face.lookAt(call[1], call[2], call[3]); break;
      case "setHover": face.setHover(call[1]); break;
      case "tap": face.tap(); break;
      case "dragStart": face.dragStart(); break;
      case "dragBy": face.dragBy(call[1], call[2], call[3]); break;
      case "dragEnd": face.dragEnd(); break;
      case "advance": face.advance(call[1]); break;
      case "run":
        for (let i = 1; i <= call[2]; i++) {
          face.advance(call[1]);
          if (i % call[3] === 0) poses.push(poseRow(face));
        }
        break;
      case "frame": pictures.push(picture(face.frame())); break;
      case "rest": pictures.push(picture(face.rest())); break;
    }
  }
  return { poses, pictures };
}

export function frameFixtureText(): string {
  const cases = [...goatCases(), ...shapeCases()].map((item) => {
    const { calls, ...start } = item;
    const { poses, pictures } = replay(new Face(item), calls);
    const lines = (rows: readonly unknown[]) => (rows.length === 0 ? "[]" : "[\n" + rows.map((row) => "   " + JSON.stringify(row)).join(",\n") + "\n  ]");
    return "  {\n  " + JSON.stringify(start).slice(1, -1) + ',\n  "calls": ' + JSON.stringify(calls) + ',\n  "poses": ' + lines(poses) + ',\n  "pictures": ' + lines(pictures) + "\n  }";
  });
  const about = {
    about:
      "Make the calls of each case on a new engine. run [ms, count, every] is advance(ms) count times with a pose row after every nth call. frame and rest add a picture. A pose row is poseFields, then nextWakeMs, then the state whose eyes are drawn. ends counts all points, and the layers back, front and near hold every partsEvery-th of them.",
    tolerance: { units: 0.01, degrees: 0.1, wakeMs: 17 },
    partsEvery: PARTS_EVERY,
    poseFields: POSE_FIELDS,
  };
  return JSON.stringify(about, null, 1).slice(0, -2) + ',\n "cases": [\n' + cases.join(",\n") + "\n ]\n}\n";
}
