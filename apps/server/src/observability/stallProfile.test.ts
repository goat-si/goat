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
