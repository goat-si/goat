import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { classifyMacEntitlementRole, selectMacEntitlementsPath } from "./sign-macos-ad-hoc.ts";
import { parseElectronFuseEnv, resolveElectronFusePolicy } from "./electron-fuses-config.ts";

test("standalone Node receives JIT entitlement, other resource executables do not", () => {
  const base = "/Applications/GOAT.app/Contents/Resources";
  const node = `${base}/node/bin/node`;
  assert.equal(classifyMacEntitlementRole(node), "renderer");
  assert.match(readFileSync(selectMacEntitlementsPath(node), "utf8"), /com\.apple\.security\.cs\.allow-jit/u);
  assert.equal(classifyMacEntitlementRole(`${base}/node/bin/other`), "plugin");
  assert.equal(classifyMacEntitlementRole(`${base}/bin/goat2-host`), "plugin");
});

test("default and environment-derived fuse policies disable RunAsNode", () => {
  assert.equal(resolveElectronFusePolicy().runAsNode, false);
  assert.equal(parseElectronFuseEnv({}).runAsNode, false);
  assert.throws(() => parseElectronFuseEnv({ GOAT2_ELECTRON_RUN_AS_NODE: "1" }), /unset or 0/u);
});
