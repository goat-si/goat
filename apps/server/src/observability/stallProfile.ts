// @effect-diagnostics nodeBuiltinImport:off - V8 profiling requires the Node inspector.
import * as NodeInspector from "node:inspector";
import * as NodeFSP from "node:fs/promises";
import * as NodePath from "node:path";
import { guardErrors } from "@goat/shared/errorGuards";
import * as Effect from "effect/Effect";
import * as DateTime from "effect/DateTime";
import * as Schema from "effect/Schema";

export class StallProfileError extends Schema.TaggedError<StallProfileError>()(
  "StallProfileError",
  {
    cause: Schema.Defect(),
  },
) {}

const encodeProfile = Schema.encodeUnknownEffect(Schema.fromJsonString(Schema.Unknown));

export const capture = Effect.fn("StallProfile.capture")(function* (
  directory: string,
  at: number,
  durationMs = 60_000,
) {
  const session = yield* Effect.acquireRelease(
    Effect.try({
      try: () => {
        const value = guardErrors(new NodeInspector.Session(), (error) => {
          process.emitWarning(error);
          value.disconnect();
        });
        value.connect();
        return value;
      },
      catch: (cause) => new StallProfileError({ cause }),
    }),
    (value) => Effect.sync(() => value.disconnect()),
  );
  const post = (
    method: "Profiler.enable" | "Profiler.start" | "Profiler.stop" | "Profiler.setSamplingInterval",
  ) =>
    Effect.tryPromise({
      try: () =>
        new Promise<NodeInspector.Profiler.Profile | undefined>((resolve, reject) => {
          if (method === "Profiler.stop")
            session.post(method, (error, result) =>
              error ? reject(error) : resolve(result.profile),
            );
          else if (method === "Profiler.setSamplingInterval")
            session.post(method, { interval: 10_000 }, (error) =>
              error ? reject(error) : resolve(undefined),
            );
          else session.post(method, (error) => (error ? reject(error) : resolve(undefined)));
        }),
      catch: (cause) => new StallProfileError({ cause }),
    });
  yield* post("Profiler.enable");
  yield* post("Profiler.setSamplingInterval");
  yield* post("Profiler.start");
  yield* Effect.sleep(durationMs);
  const profile = yield* post("Profiler.stop");
  const json = yield* encodeProfile(profile).pipe(
    Effect.mapError((cause) => new StallProfileError({ cause })),
  );
  yield* writeProfile(directory, at, json);
}, Effect.scoped);

export const writeProfile = Effect.fn("StallProfile.writeProfile")(function* (
  directory: string,
  at: number,
  json: string,
) {
  const size = Buffer.byteLength(json);
  if (size > 32 * 1024 * 1024) {
    yield* Effect.logWarning("stall CPU profile exceeds size limit", { size });
    return;
  }
  yield* Effect.tryPromise({
    try: async () => {
      await NodeFSP.mkdir(directory, { recursive: true });
      const name = `${DateTime.formatIso(DateTime.makeUnsafe(at)).replaceAll(":", "-")}.cpuprofile`;
      const names = (await NodeFSP.readdir(directory))
        .filter((entry) => /^\d{4}-\d\d-\d\dT.*\.cpuprofile$/.test(entry))
        .sort();
      const files = await Promise.all(
        names.map(async (entry) => ({
          name: entry,
          size: (await NodeFSP.stat(NodePath.join(directory, entry))).size,
        })),
      );
      let total = files.reduce((sum, file) => sum + file.size, 0);
      while (files.length > 0 && (files.length >= 3 || total + size > 96 * 1024 * 1024)) {
        const oldest = files.shift();
        if (oldest === undefined) break;
        await NodeFSP.unlink(NodePath.join(directory, oldest.name));
        total -= oldest.size;
      }
      await NodeFSP.writeFile(NodePath.join(directory, name), json);
    },
    catch: (cause) => new StallProfileError({ cause }),
  }).pipe(Effect.catch((cause) => Effect.logWarning("stall CPU profile write failed", { cause })));
});
