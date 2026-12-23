// SVG path to points, for the rig generator only. No engine reads SVG.
export type Point = readonly [number, number];
import { item } from "../src/engine/math.ts";

interface Subpath {
  readonly points: Point[];
  readonly closed: boolean;
}

function arc(from: Point, rx0: number, ry0: number, turn: number, large: boolean, sweep: boolean, to: Point, steps: number): Point[] {
  const phi = (turn * Math.PI) / 180;
  const cos = Math.cos(phi);
  const sin = Math.sin(phi);
  const dx = (from[0] - to[0]) / 2;
  const dy = (from[1] - to[1]) / 2;
  const x1 = cos * dx + sin * dy;
  const y1 = -sin * dx + cos * dy;
  const grow = Math.max(1, Math.sqrt((x1 * x1) / (rx0 * rx0) + (y1 * y1) / (ry0 * ry0)));
  const rx = rx0 * grow;
  const ry = ry0 * grow;
  const under = rx * rx * y1 * y1 + ry * ry * x1 * x1;
  const k = (large === sweep ? -1 : 1) * Math.sqrt(Math.max(0, (rx * rx * ry * ry - under) / under));
  const cx1 = (k * rx * y1) / ry;
  const cy1 = (-k * ry * x1) / rx;
  const cx = cos * cx1 - sin * cy1 + (from[0] + to[0]) / 2;
  const cy = sin * cx1 + cos * cy1 + (from[1] + to[1]) / 2;
  const start = Math.atan2((y1 - cy1) / ry, (x1 - cx1) / rx);
  let sweepBy = Math.atan2((-y1 - cy1) / ry, (-x1 - cx1) / rx) - start;
  if (sweep && sweepBy < 0) sweepBy += 2 * Math.PI;
  if (!sweep && sweepBy > 0) sweepBy -= 2 * Math.PI;
  return Array.from({ length: steps }, (_, i): Point => {
    const t = start + (sweepBy * (i + 1)) / steps;
    const x = rx * Math.cos(t);
    const y = ry * Math.sin(t);
    return [cx + cos * x - sin * y, cy + sin * x + cos * y];
  });
}

/** Flattens every subpath. steps is the number of lines per curve. */
export function flatten(path: string, steps = 64): Subpath[] {
  const tokens = path.match(/[a-zA-Z]|-?(?:\d+\.?\d*|\.\d+)(?:e-?\d+)?/g) ?? [];
  const out: { points: Point[]; closed: boolean }[] = [];
  let at = 0;
  let command = "";
  let here: Point = [0, 0];
  const number = (): number => {
    const value = Number(tokens[at++]);
    if (!Number.isFinite(value)) throw new Error("bad number in path: " + path.slice(0, 80));
    return value;
  };
  const add = (...points: Point[]) => {
    item(out, out.length - 1).points.push(...points);
    here = item(points, points.length - 1);
  };
  const curve = (at: (t: number) => Point) => add(...Array.from({ length: steps }, (_, i) => at((i + 1) / steps)));
  while (at < tokens.length) {
    if (/[a-zA-Z]/.test(item(tokens, at))) command = item(tokens, at++);
    const relative = command === command.toLowerCase();
    const base: Point = relative ? here : [0, 0];
    const point = (): Point => [number() + base[0], number() + base[1]];
    const from = here;
    switch (command.toUpperCase()) {
      case "M":
        here = point();
        out.push({ points: [here], closed: false });
        command = relative ? "l" : "L";
        break;
      case "L":
        add(point());
        break;
      case "H":
        add([number() + base[0], from[1]]);
        break;
      case "V":
        add([from[0], number() + base[1]]);
        break;
      case "C": {
        const a = point();
        const b = point();
        const to = point();
        curve((t) => {
          const u = 1 - t;
          const mix = (i: 0 | 1) => u * u * u * from[i] + 3 * u * u * t * a[i] + 3 * u * t * t * b[i] + t * t * t * to[i];
          return [mix(0), mix(1)];
        });
        break;
      }
      case "Q": {
        const a = point();
        const to = point();
        curve((t) => {
          const u = 1 - t;
          const mix = (i: 0 | 1) => u * u * from[i] + 2 * u * t * a[i] + t * t * to[i];
          return [mix(0), mix(1)];
        });
        break;
      }
      case "A": {
        const rx = number();
        const ry = number();
        const turn = number();
        const large = number() === 1;
        const sweep = number() === 1;
        add(...arc(from, rx, ry, turn, large, sweep, point(), steps));
        break;
      }
      case "Z": {
        const sub = item(out, out.length - 1);
        sub.closed = true;
        here = item(sub.points, 0);
        break;
      }
      default:
        throw new Error("path command " + command + " is not supported");
    }
  }
  return out;
}

const distance = (a: Point, b: Point) => Math.hypot(b[0] - a[0], b[1] - a[1]);

/** count points at equal distances. A closed line does not repeat its first point, an open one keeps both ends. */
export function resample(line: readonly Point[], count: number, closed: boolean): Point[] {
  const points = closed ? [...line, item(line, 0)] : line;
  const lengths = points.slice(1).map((point, i) => distance(item(points, i), point));
  const total = lengths.reduce((sum, length) => sum + length, 0);
  const gap = total / (closed ? count : count - 1);
  let segment = 0;
  let before = 0;
  return Array.from({ length: count }, (_, i): Point => {
    const want = gap * i;
    while (segment < lengths.length - 1 && before + item(lengths, segment) < want) before += item(lengths, segment++);
    const a = item(points, segment);
    const b = item(points, segment + 1);
    const share = item(lengths, segment) === 0 ? 0 : Math.min(1, (want - before) / item(lengths, segment));
    return [a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share];
  });
}

/** The outline of a round-capped stroke along an open line. */
export function strokeOutline(line: readonly Point[], halfWidth: number, middle = 14, cap = 6): Point[] {
  const spine = resample(line, middle + 1, false);
  const normal = (i: number): Point => {
    const a = item(spine, Math.max(0, i - 1));
    const b = item(spine, Math.min(middle, i + 1));
    const length = distance(a, b) || 1;
    return [(-(b[1] - a[1]) / length) * halfWidth, ((b[0] - a[0]) / length) * halfWidth];
  };
  const side = (sign: 1 | -1) =>
    spine.map((p, i): Point => {
      const n = normal(i);
      return [p[0] + sign * n[0], p[1] + sign * n[1]];
    });
  const end = (i: number, sign: 1 | -1) =>
    Array.from({ length: cap }, (_, j): Point => {
      const n = normal(i);
      const t = (Math.PI * (j + 1)) / (cap + 1);
      const p = item(spine, i);
      return [
        p[0] + sign * (n[0] * Math.cos(t) + n[1] * Math.sin(t)),
        p[1] + sign * (n[1] * Math.cos(t) - n[0] * Math.sin(t)),
      ];
    });
  return [...side(1), ...end(middle, 1), ...side(-1).reverse(), ...end(0, -1)];
}
