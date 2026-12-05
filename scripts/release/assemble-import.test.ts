import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { it } from "node:test";

// The assemble job starts Node directly from a checkout without installing workspace packages.
it("loads the assemble entry point without node_modules", async (t) => {
  const hooks = registerHooks({
    resolve(specifier, context, nextResolve) {
      const result = nextResolve(specifier, context);
      assert.ok(!result.url.includes("/node_modules/"), `assemble loaded a package: ${specifier}`);
      return result;
    },
  });
  t.after(() => hooks.deregister());
  await import("./verify-release-artifacts.ts");
});
