import { test } from "node:test";
import assert from "node:assert/strict";
import * as Effect from "effect/Effect";
import * as HostProcess from "../../../../packages/v1/shared/src/HostProcess.ts";
import { SourceControlHost } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import { makeHost, HostRequestContext } from "../../src/host/index.ts";
import * as GitCafeCredentials from "../../../../packages/v1/source-control-gitcafe/src/server/GitCafeCredentials.ts";
import { settingsWith } from "../support/fakes.ts";

test("GitCafe refuses a missing snapshot even if an ambient environment token exists", async () => {
  const host = makeHost({ get: () => settingsWith({ gitcafe: { token: "" } }) });
  const credentials = await Effect.runPromise(GitCafeCredentials.make.pipe(
    Effect.provideService(SourceControlHost, host),
    Effect.provideService(HostProcess.Environment, { CAFE_TOKEN: "synthetic-ambient" }),
    Effect.provideService(HostProcess.WorkingDirectory, process.cwd()),
  ));
  const result = await Effect.runPromise(Effect.result(Effect.provideService(credentials.get("git.cafe"), HostRequestContext, {})));
  assert.equal(result._tag, "Failure");
});
