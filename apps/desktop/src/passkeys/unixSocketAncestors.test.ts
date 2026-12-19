import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isVerifiedPrivateUnixDir, verifyUnixSocketAncestorChain, type AncestorStatLike } from "./unixSocketAncestors.ts";
import { resolvePasskeySocketPath } from "./PasskeyBridgeServer.ts";

describe("unixSocketAncestors (Workstream 1g Desktop)", () => {
  it("rejects symlink ancestors and group/world-writable non-sticky ancestors", () => {
    const mk = (overrides: Partial<AncestorStatLike> = {}): AncestorStatLike => ({
      isDirectory: () => true,
      isSymbolicLink: () => false,
      uid: 0,
      mode: 0o40755,
      ...overrides,
    });

    assert.throws(
      () =>
        verifyUnixSocketAncestorChain("/var/run/goat", {
          uid: 1000,
          lstat: (p) => (p === "/var/run" ? mk({ isSymbolicLink: () => true }) : mk()),
        }),
      /symlink/i,
    );

    assert.throws(
      () =>
        verifyUnixSocketAncestorChain("/tmp-bad/goat", {
          uid: 1000,
          lstat: (p) => (p === "/tmp-bad" ? mk({ mode: 0o40777 }) : mk({ uid: 1000, mode: 0o40700 })),
        }),
      /writable non-sticky/i,
    );

    // Sticky /tmp (01777) + user-owned 0700 leaf passes
    assert.doesNotThrow(() =>
      verifyUnixSocketAncestorChain("/tmp/goat2-1000", {
        uid: 1000,
        lstat: (p) => (p === "/tmp" ? mk({ mode: 0o41777 }) : mk({ uid: 1000, mode: 0o40700 })),
      }),
    );

    assert.equal(
      isVerifiedPrivateUnixDir("/run/user/1000", {
        uid: 1000,
        lstat: (p) => (p === "/run/user/1000" ? mk({ uid: 1000, mode: 0o40700 }) : mk({ uid: 0, mode: 0o40755 })),
      }),
      true,
    );
    assert.equal(
      isVerifiedPrivateUnixDir("/run/user/1000", {
        uid: 1000,
        lstat: (p) => (p === "/run/user/1000" ? mk({ uid: 1000, mode: 0o40755 }) : mk({ uid: 0, mode: 0o40755 })),
      }),
      false,
    );
  });

  it("permits root-owned macOS /tmp and /var system symlinks while rejecting user-owned or other symlinks", () => {
    const mk = (overrides: Partial<AncestorStatLike> = {}): AncestorStatLike => ({
      isDirectory: () => true,
      isSymbolicLink: () => false,
      uid: 0,
      mode: 0o40755,
      ...overrides,
    });
    assert.doesNotThrow(() =>
      verifyUnixSocketAncestorChain("/tmp/g2pk-1000", {
        uid: 1000,
        platform: "darwin",
        lstat: (p) => (p === "/tmp" ? mk({ isDirectory: () => false, isSymbolicLink: () => true, uid: 0 }) : mk({ uid: 1000, mode: 0o40700 })),
        stat: () => mk({ uid: 0, mode: 0o41777 }),
      }),
    );
    assert.throws(
      () =>
        verifyUnixSocketAncestorChain("/tmp/g2pk-1000", {
          uid: 1000,
          platform: "linux",
          lstat: (p) => (p === "/tmp" ? mk({ isDirectory: () => false, isSymbolicLink: () => true, uid: 0 }) : mk({ uid: 1000, mode: 0o40700 })),
        }),
      /symlink/i,
    );
  });

  it("uses TMPDIR fallback when runtimeDir exceeds sun_path limit", () => {
    const longDir = "/home/ubuntu/" + "a".repeat(95);
    const resolved = resolvePasskeySocketPath({
      runtimeDir: longDir,
      env: { TMPDIR: "/var/tmp" },
    });
    assert.ok(resolved !== null);
    assert.ok(resolved.startsWith("/var/tmp/g2pk-"));
  });
});
