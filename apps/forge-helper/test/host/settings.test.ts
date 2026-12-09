import { test } from "node:test";
import assert from "node:assert/strict";
import * as Effect from "effect/Effect";
import { HostRequestContext, makeSettings } from "../../src/host/settings.ts";
import { settingsWith } from "../support/fakes.ts";

const use = (effect: any, context: any): Promise<any> => Effect.runPromise(Effect.provideService(effect, HostRequestContext, context));
const result = (effect: any, context: any) => Effect.runPromise(Effect.result(Effect.provideService(effect, HostRequestContext, context)));

test("fresh non-secret settings and exact fiber-scoped provider and destination", async () => {
  let n = 0;
  const settings = makeSettings({ get: () => settingsWith({ github: { marker: ++n, tokens: { "elsewhere.test": "synthetic-old" } }, bitbucket: { accessToken: "synthetic-old" } }) });
  const a = { credential: { provider: "github", origin: "https://EXAMPLE.test:8443", value: "synthetic-one" } };
  const b = { credential: { provider: "github", origin: "https://example.test:8443", value: "synthetic-two" } };
  const [one, two] = await Promise.all([use(settings.getWithSecrets("github", "example.test:8443"), a), use(settings.getWithSecrets("github", "EXAMPLE.test:8443"), b)]);
  assert.deepEqual(one.sourceControlHosts.github.tokens, { "example.test:8443": "synthetic-one" });
  assert.deepEqual(two.sourceControlHosts.github.tokens, { "example.test:8443": "synthetic-two" });
  assert.notEqual(one.sourceControlHosts.github.marker, two.sourceControlHosts.github.marker);
  assert.equal(one.sourceControlHosts.bitbucket.accessToken, "");
  for (const [kind, host] of [["github", "example.test"], ["github", "other.test:8443"], ["bitbucket", "example.test:8443"], ["github", undefined]] as const) {
    const failed = await result(settings.getWithSecrets(kind, host), a);
    assert.equal(failed._tag, "Failure"); assert.ok(!JSON.stringify(failed.failure).includes("synthetic-one"));
  }
  const noContext = await Effect.runPromise(Effect.result(settings.getWithSecrets("github", "example.test:8443")));
  assert.equal(noContext._tag, "Failure");
});

test("scalar credentials require built-in or explicitly configured trusted destination", async () => {
  const initial = settingsWith({ bitbucket: { accessToken: "", apiToken: "" }, gitcafe: { token: "" } });
  const ctx = { credential: { provider: "bitbucket", origin: "https://custom.test:8443", value: "synthetic-scalar" } };
  const blocked = makeSettings({ get: () => initial });
  assert.equal((await result(blocked.getWithSecrets("bitbucket", "custom.test:8443"), ctx))._tag, "Failure");
  const allowed = makeSettings({ get: () => initial, trustedHosts: () => ["custom.test:8443"] });
  const value = await use(allowed.getWithSecrets("bitbucket", "custom.test:8443"), ctx);
  assert.equal(value.sourceControlHosts.bitbucket.accessToken, "synthetic-scalar");
});
