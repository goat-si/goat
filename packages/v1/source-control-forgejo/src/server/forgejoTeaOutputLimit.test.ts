import { assert, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Result from "effect/Result";
import * as HttpClient from "effect/http/HttpClient";
import * as HttpClientResponse from "effect/http/HttpClientResponse";
import * as TestSourceControlHost from "@goat/source-control-testing/TestSourceControlHost";
import { HostRequestContext } from "../../../source-control-core/src/server/HostRequestContext.ts";
import * as ForgejoCli from "./ForgejoCli.ts";

// GOAT 1 capped tea's API output at 16 MiB here. GOAT 2's forge helper sends admitted calls over fj HTTP only
// (scripts/v1-lift.d/forge_helper.txt), which reads at most 8 MiB and refuses a larger answer.
it.effect("caps admitted fj API output at 8 MiB and reports an invalid response", () => {
  const commands: string[] = [];
  return Effect.gen(function* () {
    const cli = yield* ForgejoCli.make;
    const result = yield* cli
      .api({
        cwd: "/repo",
        repository: "maria/project",
        host: "forgejo.test",
        path: "repos/maria/project/pulls",
      })
      .pipe(Effect.result);
    assert.isTrue(Result.isFailure(result));
    if (Result.isFailure(result)) {
      assert.equal(result.failure.reason, "invalid-response");
      assert.include(result.failure.detail, "oversized");
    }
    assert.deepStrictEqual(commands, []);
  }).pipe(
    Effect.provideService(HostRequestContext, {
      credential: { provider: "forgejo", origin: "https://forgejo.test", value: "test-token" },
    }),
    Effect.provideService(
      FileSystem.FileSystem,
      FileSystem.makeNoop({ exists: () => Effect.succeed(false) }),
    ),
    Effect.provideService(
      HttpClient.HttpClient,
      HttpClient.make((request) =>
        Effect.succeed(
          HttpClientResponse.fromWeb(request, new Response("[" + " ".repeat(8 * 1024 * 1024) + "]")),
        ),
      ),
    ),
    Effect.provide(
      TestSourceControlHost.layer({
        process: {
          run: (input) => {
            commands.push(input.command);
            return Effect.succeed(TestSourceControlHost.processOutput(""));
          },
        },
      }),
    ),
  );
});
