import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import * as SourceControlHost from "@goat/source-control-core/server/SourceControlHost";
import * as GitLabCli from "./GitLabCli.ts";

const fileSystem = FileSystem.layerNoop({ stream: () => Stream.make(new Uint8Array()) });

/**
 * GOAT 2 (forge helper adaptation, scripts/v1-lift.d/forge_helper.txt): GitLabCli runs glab only inside a request the
 * helper bound with GitLabBoundExecution. The test GitLabCli runs every call inside such a binding, which hands the
 * exact process input (arguments, environment, stdin, limits) to the test host, as GOAT 1's GitLabCli did directly.
 */
export const bind = (
  run: SourceControlHost.SourceControlHost["Service"]["process"]["run"],
): (<A, E, R>(effect: Effect.Effect<A, E, R>) => Effect.Effect<A, E, R>) => {
  const binding = GitLabCli.GitLabBoundExecution.of({ run: (_input, processInput) => run(processInput) });
  return (effect) => Effect.provideService(effect, GitLabCli.GitLabBoundExecution, binding);
};

const boundMake = Effect.gen(function* () {
  const host = yield* SourceControlHost.SourceControlHost;
  const cli = yield* GitLabCli.make;
  const bound = bind(host.process.run);
  const methods = Object.entries(cli).map(([name, method]) => [
    name,
    typeof method === "function"
      ? (...args: ReadonlyArray<unknown>) => {
          const result: unknown = (method as (...a: ReadonlyArray<unknown>) => unknown)(...args);
          return Effect.isEffect(result) ? bound(result) : result;
        }
      : method,
  ]);
  return GitLabCli.GitLabCli.of(Object.fromEntries(methods) as GitLabCli.GitLabCli["Service"]);
});

export const layer = Layer.effect(GitLabCli.GitLabCli, boundMake).pipe(Layer.provide(fileSystem));
export const make = boundMake.pipe(Effect.provide(fileSystem));
