// Orthographic camera in portrait coordinates (+y down, +z towards the viewer).
// The upstream roll and pointer yaw/pitch act on the same surface and landmarks.
export type Point = readonly [number, number, number];
type Triangle = readonly [number, number, number];
export interface Roll {
  a: number;
  phi: number;
}
const dot = (a: Point, b: Point) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const cross = (a: Point, b: Point): Point => [
  a[1] * b[2] - a[2] * b[1],
  a[2] * b[0] - a[0] * b[2],
  a[0] * b[1] - a[1] * b[0],
];
const minus = (a: Point, b: Point): Point => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];

export function portraitCamera(yaw: number, pitch: number, roll?: Roll | null) {
  const c = Math.cos(yaw),
    s = Math.sin(yaw),
    h = Math.cos(pitch),
    v = Math.sin(pitch);
  const x: Point = [c, 0, s],
    y: Point = [-v * s, h, v * c],
    z: Point = [-h * s, -v, h * c];
  if (!roll) return { x, y, view: z };
  const ca = Math.cos(roll.a),
    sa = Math.sin(roll.a),
    cp = Math.cos(roll.phi),
    sp = Math.sin(roll.phi);
  const across = x.map((n, i) => n * ca + y[i]! * sa);
  const down = y.map((n, i) => (n * ca - x[i]! * sa) * cp + z[i]! * sp);
  const row = (a: number, b: number): Point => [
    a * across[0]! + b * down[0]!,
    a * across[1]! + b * down[1]!,
    a * across[2]! + b * down[2]!,
  ];
  const right = row(ca, -sa),
    bottom = row(sa, ca);
  return { x: right, y: bottom, view: cross(right, bottom) };
}
type Camera = ReturnType<typeof portraitCamera>;

// Lift the two eye centres onto the front hemisphere. Projecting its tangent basis
// preserves the drawn eye exactly at rest and foreshortens each eye at the rim.
export function ellipsoidSeat(x: number, y: number, rx: number, ry: number, rz: number) {
  const depth = Math.sqrt(Math.max(0.04, 1 - (x / rx) ** 2 - (y / ry) ** 2));
  const centre: Point = [x, y, rz * depth];
  const dx = (-rz * x) / (rx * rx * depth),
    dy = (-rz * y) / (ry * ry * depth);
  return { centre, dx, dy };
}

export function projectEye(cam: Camera, { centre, dx, dy }: ReturnType<typeof ellipsoidSeat>) {
  const facing = dot(cam.view, [-dx, -dy, 1]) / Math.hypot(dx, dy, 1);
  return {
    x: dot(cam.x, centre),
    y: dot(cam.y, centre),
    opacity: Math.min(1, Math.max(0, facing * 5)),
    a: cam.x[0] + cam.x[2] * dx,
    b: cam.y[0] + cam.y[2] * dx,
    c: cam.x[1] + cam.x[2] * dy,
    d: cam.y[1] + cam.y[2] * dy,
  };
}

// The projected ellipsoid is an ellipse. Factor the 2x2 projected covariance
// to transform the original path without flattening the back of the head.
export function ellipsoidMatrix(cam: Camera, rx: number, ry: number, rz: number) {
  const scaled = (p: Point): Point => [p[0] * rx, p[1] * ry, p[2] * rz];
  const u = scaled(cam.x),
    v = scaled(cam.y);
  const w = Math.sqrt(dot(u, u)),
    shear = dot(u, v) / w;
  return [w / rx, shear / rx, 0, Math.sqrt(Math.max(0, dot(v, v) - shear * shear)) / ry];
}

type OutlinePoint = readonly [number, number];
// GOAT appendages and member silhouettes are closed cubic SVG contours. Sampling
// the authored curves once keeps their lobes and concavities in the mesh.
function cubicContour(path: string): OutlinePoint[] {
  const samples: OutlinePoint[] = [];
  let x = 0,
    y = 0;
  for (const match of path.matchAll(/([MC])([^a-zA-Z]*)/g)) {
    const values = match[2]!.trim().split(/[ ,]+/).map(Number);
    if (match[1] === "M") {
      [x, y] = [values[0]!, values[1]!];
      samples.push([x, y]);
      continue;
    }
    const [ax, ay, bx, by, ex, ey] = values as [number, number, number, number, number, number];
    const steps = Math.max(
      1,
      Math.ceil(
        (Math.hypot(ax - x, ay - y) + Math.hypot(bx - ax, by - ay) + Math.hypot(ex - bx, ey - by)) /
          1.35,
      ),
    );
    for (let j = 1; j <= steps; j++) {
      const t = j / steps,
        k = 1 - t;
      samples.push([
        k ** 3 * x + 3 * k * k * t * ax + 3 * k * t * t * bx + t ** 3 * ex,
        k ** 3 * y + 3 * k * k * t * ay + 3 * k * t * t * by + t ** 3 * ey,
      ]);
    }
    x = ex;
    y = ey;
  }
  const last = samples.at(-1)!,
    first = samples[0]!;
  if (Math.hypot(last[0] - first[0], last[1] - first[1]) < 1e-4) samples.pop();
  return samples;
}

const meshCache = new Map<string, ReturnType<typeof makeSurface>>();
export function roundedPortrait(path: string, depthRatio: number) {
  const key = depthRatio + ":" + path;
  let mesh = meshCache.get(key);
  if (!mesh) {
    mesh = makeSurface(cubicContour(path), depthRatio);
    meshCache.set(key, mesh);
  }
  return mesh;
}
function makeSurface(outline: OutlinePoint[], depthRatio: number) {
  const xs = outline.map((p) => p[0]),
    ys = outline.map((p) => p[1]);
  const rx = (Math.max(...xs) - Math.min(...xs)) / 2,
    ry = (Math.max(...ys) - Math.min(...ys)) / 2;
  const cx = Math.min(...xs) + rx,
    cy = Math.min(...ys) + ry,
    rz = Math.min(rx, ry) * depthRatio;
  const pts: Point[] = [[0, 0, -rz]],
    tris: Triangle[] = [];
  const n = outline.length,
    bands = 12;
  for (let k = 1; k < bands; k++) {
    const a = Math.PI * (k / bands - 0.5),
      r = Math.cos(a);
    for (const [x, y] of outline) pts.push([(x - cx) * r, (y - cy) * r, rz * Math.sin(a)]);
  }
  const end = pts.length;
  pts.push([0, 0, rz]);
  for (let i = 0; i < n; i++) {
    const next = (i + 1) % n;
    tris.push([0, 1 + next, 1 + i]);
    for (let k = 0; k < bands - 2; k++) {
      const a = 1 + k * n + i,
        b = 1 + k * n + next;
      tris.push([a, b, a + n], [b, b + n, a + n]);
    }
    tris.push([end - n + i, end - n + next, end]);
  }
  const normals = tris.map(([a, b, c]) => cross(minus(pts[b]!, pts[a]!), minus(pts[c]!, pts[a]!)));
  const edges = new Map<number, { a: number; b: number; left: number; right: number }>();
  tris.forEach((tri, index) => {
    for (let i = 0; i < 3; i++) {
      const a = tri[i]!,
        b = tri[(i + 1) % 3]!,
        key = Math.min(a, b) * pts.length + Math.max(a, b);
      const existing = edges.get(key);
      if (existing) existing.right = index;
      else edges.set(key, { a, b, left: index, right: -1 });
    }
  });
  const adjacency = [...edges.values()];
  return {
    cx,
    cy,
    rx,
    ry,
    rz,
    // Ray-cast the authored eye centre once, at rest. Its depth and tangent then travel
    // with the very same mesh, including on a concave profile or an upside-down roll.
    eyeSeat(x: number, y: number) {
      let seat: ReturnType<typeof ellipsoidSeat> | undefined;
      tris.forEach(([i, j, k], index) => {
        const [nx, ny, nz] = normals[index]!;
        if (Math.abs(nz) < 1e-8) return;
        const a = pts[i]!,
          b = pts[j]!,
          c = pts[k]!;
        const u = ((x - a[0]) * (c[1] - a[1]) - (y - a[1]) * (c[0] - a[0])) / nz;
        const v = ((b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])) / nz;
        if (u < 0 || v < 0 || u + v > 1) return;
        const z = a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]);
        if (!seat || z > seat.centre[2]) seat = { centre: [x, y, z], dx: -nx / nz, dy: -ny / nz };
      });
      if (!seat) throw new Error("Eye centre outside its bot profile");
      return seat;
    },
    outline(cam: Camera, centre: Point) {
      const front = normals.map((normal) => dot(cam.view, normal) > 0);
      const next = new Map<number, number[]>();
      for (const { a, b, left, right } of adjacency) {
        if (front[left] === front[right]) continue;
        const from = front[left] ? a : b,
          to = front[left] ? b : a;
        const list = next.get(from);
        if (list) list.push(to);
        else next.set(from, [to]);
      }
      // Interior edges disappear; SVG fills the closed silhouette loops only once.
      const ox = dot(cam.x, centre),
        oy = dot(cam.y, centre);
      let d = "";
      while (next.size) {
        let i = next.keys().next().value!;
        let command = "M";
        while (next.has(i)) {
          const p = pts[i]!;
          d += command + (ox + dot(cam.x, p)).toFixed(3) + " " + (oy + dot(cam.y, p)).toFixed(3);
          command = "L";
          const list = next.get(i)!,
            j = list.pop()!;
          if (!list.length) next.delete(i);
          i = j;
        }
        d += "Z";
      }
      return d;
    },
  };
}
