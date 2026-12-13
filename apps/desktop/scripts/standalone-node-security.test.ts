import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { classifyMacEntitlementRole, selectMacEntitlementsPath } from "./sign-macos-ad-hoc.ts";
import {
  buildElectronFuseConfig,
  FuseV1Options,
  parseElectronFuseEnv,
  resolveElectronFusePolicy,
} from "./electron-fuses-config.ts";
import { COOKIE_ENCRYPTION_FUSE_REQUIRED } from "../src/electron/cookieEncryptionPolicy.ts";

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

test("EnableCookieEncryption fuse policy stays locked on and aligned with runtime policy", () => {
  assert.equal(COOKIE_ENCRYPTION_FUSE_REQUIRED, true);
  assert.equal(resolveElectronFusePolicy().enableCookieEncryption, COOKIE_ENCRYPTION_FUSE_REQUIRED);
  assert.equal(parseElectronFuseEnv({}).enableCookieEncryption, true);
  assert.equal(parseElectronFuseEnv({ GOAT2_ELECTRON_COOKIE_ENCRYPTION: "1" }).enableCookieEncryption, true);
  assert.equal(parseElectronFuseEnv({ GOAT2_DISABLE_COOKIE_ENCRYPTION: "0" }).enableCookieEncryption, true);
  assert.equal(buildElectronFuseConfig()[FuseV1Options.EnableCookieEncryption], true);
  assert.throws(
    () => parseElectronFuseEnv({ GOAT2_ELECTRON_COOKIE_ENCRYPTION: "0" }),
    /GOAT2_ELECTRON_COOKIE_ENCRYPTION must be unset or 1/u,
  );
  assert.throws(
    () => parseElectronFuseEnv({ GOAT2_DISABLE_COOKIE_ENCRYPTION: "1" }),
    /GOAT2_DISABLE_COOKIE_ENCRYPTION must be unset or 0/u,
  );
});
