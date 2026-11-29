// @effect-diagnostics nodeBuiltinImport:off - the test verifies the Node inspector and profile files.
import * as NodeFSP from "node:fs/promises";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as Effect from "effect/Effect";
import { assert, it } from "@effect/vitest";
import * as StallProfile from "./stallProfile.ts";

it.live("writes a V8 profile and retains the newest three", () =>
  Effect.gen(function* () {
    const directory = yield* Effect.acquireRelease(
      Effect.promise(() => NodeFSP.mkdtemp(NodePath.join(NodeOS.tmpdir(), "goat-stall-profile-"))),
      (path) => Effect.promise(() => NodeFSP.rm(path, { recursive: true, force: true })),
    );
    yield* Effect.promise(() =>
      Promise.all(
        [2020, 2021, 2022].map((year) =>
          NodeFSP.writeFile(
            NodePath.join(directory, `${year}-01-01T00-00-00.000Z.cpuprofile`),
            "{}",
          ),
        ),
      ),
    );
    yield* StallProfile.capture(directory, Date.UTC(2023, 0, 1), 0);
    const names = (yield* Effect.promise(() => NodeFSP.readdir(directory))).sort();
    assert.deepEqual(
      names,
      [2021, 2022, 2023].map((year) => `${year}-01-01T00-00-00.000Z.cpuprofile`),
    );
    const text = yield* Effect.promise(() =>
      NodeFSP.readFile(NodePath.join(directory, names[2]!), "utf8"),
    );
    const profile = JSON.parse(text);
    assert.isArray(profile.nodes);
    assert.isNumber(profile.startTime);
  }).pipe(Effect.scoped),
);

it.live("skips oversized profiles and contains write failures", () =>
  Effect.gen(function* () {
    const directory = yield* Effect.acquireRelease(
      Effect.promise(() => NodeFSP.mkdtemp(NodePath.join(NodeOS.tmpdir(), "goat-stall-limits-"))),
      (path) => Effect.promise(() => NodeFSP.rm(path, { recursive: true, force: true })),
    );
    yield* StallProfile.writeProfile(
      directory,
      Date.UTC(2023, 0, 1),
      "x".repeat(32 * 1024 * 1024 + 1),
    );
    assert.deepEqual(yield* Effect.promise(() => NodeFSP.readdir(directory)), []);
    const file = NodePath.join(directory, "not-a-directory");
    yield* Effect.promise(() => NodeFSP.writeFile(file, ""));
    yield* StallProfile.writeProfile(file, Date.UTC(2023, 0, 1), "{}");
    const target = NodePath.join(directory, "2023-01-01T00-00-00.000Z.cpuprofile");
    yield* Effect.promise(() => NodeFSP.mkdir(target));
    yield* StallProfile.writeProfile(directory, Date.UTC(2023, 0, 1), "{}");
    assert.isTrue((yield* Effect.promise(() => NodeFSP.stat(target))).isDirectory());
  }).pipe(Effect.scoped),
);

it.live("prunes old profiles before exceeding the directory byte limit", () =>
  Effect.gen(function* () {
    const directory = yield* Effect.acquireRelease(
      Effect.promise(() => NodeFSP.mkdtemp(NodePath.join(NodeOS.tmpdir(), "goat-stall-bytes-"))),
      (path) => Effect.promise(() => NodeFSP.rm(path, { recursive: true, force: true })),
    );
    for (const year of [2020, 2021, 2022]) {
      const path = NodePath.join(directory, `${year}-01-01T00-00-00.000Z.cpuprofile`);
      yield* Effect.promise(() => NodeFSP.writeFile(path, "x".repeat(32 * 1024 * 1024)));
    }
    yield* StallProfile.writeProfile(directory, Date.UTC(2023, 0, 1), "{}");
    const names = yield* Effect.promise(() => NodeFSP.readdir(directory));
    assert.notInclude(names, "2020-01-01T00-00-00.000Z.cpuprofile");
    assert.include(names, "2023-01-01T00-00-00.000Z.cpuprofile");
  }).pipe(Effect.scoped),
);
