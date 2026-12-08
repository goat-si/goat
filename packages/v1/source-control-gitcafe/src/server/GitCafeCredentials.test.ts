import { assert, describe, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";
import * as HostProcess from "@goat/shared/HostProcess";
import type * as SourceControlHost from "@goat/source-control-core/server/SourceControlHost";
import * as TestSourceControlHost from "@goat/source-control-testing/TestSourceControlHost";

import { HostRequestContext } from "../../../source-control-core/src/server/HostRequestContext.ts";
import * as GitCafeCredentials from "./GitCafeCredentials.ts";

// GOAT 2 (forge helper adaptation, scripts/v1-lift.d/forge_helper.txt): the credential the helper admitted for the
// request fiber is the only source. GOAT 1 also read CAFE_TOKEN, a token saved in Settings and cafe's Git credential
// helper, and cached what it found; none of those is consulted any more, and cafe never runs.
function harness(env: NodeJS.ProcessEnv = { CAFE_TOKEN: "ambient-token" }) {
  const calls: Array<SourceControlHost.SourceControlProcessInput> = [];
  const layer = GitCafeCredentials.layer.pipe(
    Layer.provide(
      TestSourceControlHost.layer({
        process: {
          run: (input) => {
            calls.push(input);
            return Effect.die("cafe must not run");
          },
        },
      }),
    ),
    Layer.provide(Layer.succeed(HostProcess.Environment, env)),
    Layer.provide(Layer.succeed(HostProcess.WorkingDirectory, "/server")),
  );
  return { layer, calls };
}

const admitted = (origin: string, value = "admitted-token", provider = "gitcafe") =>
  Effect.provideService(HostRequestContext, { credential: { provider, origin, value } });

describe("GitCafeCredentials", () => {
  it.effect("answers with the admitted credential for its own host, without running cafe", () => {
    const { layer, calls } = harness();
    return Effect.gen(function* () {
      const credentials = yield* GitCafeCredentials.GitCafeCredentials;
      const credential = yield* credentials.get("git.cafe").pipe(admitted("https://git.cafe"));
      assert.strictEqual(Redacted.value(credential.token), "admitted-token");
      assert.strictEqual(credential.host, "git.cafe");
      const staging = yield* credentials
        .get("staging.git.cafe")
        .pipe(admitted("https://staging.git.cafe", "staging-token"));
      assert.strictEqual(Redacted.value(staging.token), "staging-token");
      assert.deepStrictEqual(
        yield* credentials.cliEnv("git.cafe").pipe(admitted("https://git.cafe")),
        { CAFE_TOKEN: "admitted-token" },
      );
      assert.deepStrictEqual(calls, []);
    }).pipe(Effect.provide(layer));
  });

  it.effect("refuses without an admitted credential, whatever CAFE_TOKEN holds", () => {
    const { layer, calls } = harness({ CAFE_TOKEN: "ambient-token" });
    return Effect.gen(function* () {
      const credentials = yield* GitCafeCredentials.GitCafeCredentials;
      const error = yield* Effect.flip(credentials.get("git.cafe"));
      assert.strictEqual(error._tag, "GitCafeNotSignedInError");
      assert.strictEqual(
        (yield* Effect.flip(credentials.get("git.cafe").pipe(Effect.provideService(HostRequestContext, {}))))._tag,
        "GitCafeNotSignedInError",
      );
      assert.strictEqual((yield* Effect.flip(credentials.cliEnv("git.cafe")))._tag, "GitCafeNotSignedInError");
      assert.deepStrictEqual(calls, []);
    }).pipe(Effect.provide(layer));
  });

  it.effect.each([
    ["another host", "https://staging.git.cafe", "admitted-token", "gitcafe"],
    ["another provider", "https://git.cafe", "admitted-token", "github"],
    ["a plain HTTP origin", "http://git.cafe", "admitted-token", "gitcafe"],
    ["an empty token", "https://git.cafe", " ", "gitcafe"],
  ] as const)("refuses an admitted credential for %s", ([, origin, value, provider]) => {
    const { layer, calls } = harness();
    return Effect.gen(function* () {
      const credentials = yield* GitCafeCredentials.GitCafeCredentials;
      const error = yield* Effect.flip(credentials.get("git.cafe").pipe(admitted(origin, value, provider)));
      assert.strictEqual(error._tag, "GitCafeNotSignedInError");
      assert.deepStrictEqual(calls, []);
    }).pipe(Effect.provide(layer));
  });

  it("hands CAFE_TOKEN only to the host cafe itself targets", () => {
    const token = { CAFE_TOKEN: "env-token" };
    assert.strictEqual(GitCafeCredentials.environmentToken("git.cafe", token), "env-token");
    assert.isNull(GitCafeCredentials.environmentToken("staging.git.cafe", token));
    for (const CAFE_HOST of ["https://staging.git.cafe/api", "staging.git.cafe"]) {
      const staging = { ...token, CAFE_HOST };
      assert.strictEqual(
        GitCafeCredentials.environmentToken("staging.git.cafe", staging),
        "env-token",
      );
      assert.isNull(GitCafeCredentials.environmentToken("git.cafe", staging));
    }
    assert.isNull(GitCafeCredentials.environmentToken("git.cafe", { CAFE_TOKEN: " " }));
  });

});
