import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  evaluateLinuxSandboxProbe,
  PRESERVED_EXTRA_CA_CERTS_ENV,
  resolvePreservedLinuxExtraCaCerts,
} from "./linuxSandboxProbe.ts";
import { buildFailClosedLinuxAppImageWrapper } from "../../scripts/linuxAppImageWrapper.ts";

describe("linuxSandboxProbe & fail-closed AppImage wrapper (Workstream 1e)", () => {
  it("fails closed when chrome-sandbox is missing/symlink/wrong-mode and userns is blocked", () => {
    const denied = evaluateLinuxSandboxProbe({
      platform: "linux",
      chromeSandbox: { exists: true, isSymlink: true, isFile: true, executable: true, uid: 0, mode: 0o4755 },
      userNamespacesAvailable: false,
      env: {},
    });
    assert.equal(denied.allowed, false);
    assert.equal(denied.useNoSandbox, false);
    assert.equal(denied.reason, "sandbox_unavailable");
  });

  it("allows sandboxed launch when setuid root chrome-sandbox or unprivileged userns works", () => {
    const viaSetuid = evaluateLinuxSandboxProbe({
      platform: "linux",
      chromeSandbox: { exists: true, isSymlink: false, isFile: true, executable: true, uid: 0, mode: 0o4755 },
      userNamespacesAvailable: false,
      env: {},
    });
    assert.equal(viaSetuid.allowed, true);
    assert.equal(viaSetuid.useNoSandbox, false);

    const viaUserns = evaluateLinuxSandboxProbe({
      platform: "linux",
      chromeSandbox: { exists: false, isSymlink: false, isFile: false, executable: false, uid: 1000, mode: 0o755 },
      userNamespacesAvailable: true,
      env: {},
    });
    assert.equal(viaUserns.allowed, true);
    assert.equal(viaUserns.useNoSandbox, false);
  });

  it("only permits --no-sandbox when explicit unsafe opt-in env is set", () => {
    const optIn = evaluateLinuxSandboxProbe({
      platform: "linux",
      chromeSandbox: { exists: false, isSymlink: false, isFile: false, executable: false, uid: 1000, mode: 0 },
      userNamespacesAvailable: false,
      env: { GOAT2_ALLOW_UNSAFE_NO_SANDBOX: "1" },
    });
    assert.equal(optIn.allowed, true);
    assert.equal(optIn.useNoSandbox, true);
  });

  it("preserves valid NODE_EXTRA_CA_CERTS path across Electron fuse via preserved env var", () => {
    assert.equal(
      resolvePreservedLinuxExtraCaCerts({ [PRESERVED_EXTRA_CA_CERTS_ENV]: "/etc/ssl/certs/corp-ca.pem" }),
      "/etc/ssl/certs/corp-ca.pem",
    );
    assert.equal(
      resolvePreservedLinuxExtraCaCerts({ [PRESERVED_EXTRA_CA_CERTS_ENV]: "relative/ca.pem" }),
      undefined,
    );
    assert.equal(
      resolvePreservedLinuxExtraCaCerts({ [PRESERVED_EXTRA_CA_CERTS_ENV]: "/etc/ssl/bad\ncerts.pem" }),
      undefined,
    );
  });

  it("generates a fail-closed Linux AppImage wrapper that refuses symlinks and preserves NODE_EXTRA_CA_CERTS", () => {
    const script = buildFailClosedLinuxAppImageWrapper("goat2-desktop");
    assert.match(script, /\[ ! -L "\$helper" \]/u);
    assert.match(script, /stat -c %u:%a/u);
    assert.doesNotMatch(script, /stat -Lc/u);
    assert.match(script, /GOAT2_PRESERVED_NODE_EXTRA_CA_CERTS/u);
    assert.match(script, /GOAT2_ALLOW_UNSAFE_NO_SANDBOX/u);
    assert.match(script, /exit 1/u);
  });
});
