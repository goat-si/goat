import * as Schema from "effect/Schema";
import * as Previous from "./fixtures/sshSchemas.af65f23e5.ts";
import { describe, expect, it } from "vite-plus/test";

import {
  DesktopSshEnvironmentBootstrapSchema,
  DesktopSshHostStatusInputSchema,
  DesktopSshRuntimePendingResultSchema,
  DesktopSshRuntimeUpdateInputSchema,
} from "./ipc.ts";
import {
  buildSshKeyAuthInstructions,
  SshHandoffProgressResult,
  SshHostAddInput,
  SshHostAlias,
  SshHostForgetInput,
  SshHostPrepareInput,
  SshHostResult,
  SshHostState,
  SshHostStatus,
  SshHostStatusInput,
  SshRuntimeUpdateInput,
  validateSshHostStatus,
} from "./sshHost.ts";

const stopped = {
  host: "vps-1",
  state: "stopped",
  runtimeVersion: "0.4.2",
  requestedVersion: "0.4.3",
} satisfies SshHostStatus;
const fix = { actor: "human", instruction: "Install git on the host, then try again." } as const;
const providers = {
  checkedAt: "2026-10-18T00:00:00.000Z",
  ready: false,
  fixes: [{ ...fix, path: "provider.setup", handoff: "terminal", command: "git --version" }],
} as const;
const decodePreviousStatus = Schema.decodeUnknownSync(Previous.SshHostStatus);
const decodePreviousPending = Schema.decodeUnknownSync(Previous.SshRuntimePendingReplacementSchema);
const decodePreviousDesktopPending = Schema.decodeUnknownSync(
  Previous.DesktopSshRuntimePendingResultSchema,
);
const decodePreviousBootstrap = Schema.decodeUnknownSync(
  Previous.DesktopSshEnvironmentBootstrapSchema,
);
const previousOkResult = Schema.Struct({
  kind: Schema.Literal("ok"),
  status: Previous.SshHostStatus,
});
const decodePreviousResultWire = Schema.decodeUnknownSync(Schema.toCodecJson(previousOkResult));
const decodeStatus = Schema.decodeUnknownSync(SshHostStatus);
const decodeStatusInput = Schema.decodeUnknownSync(SshHostStatusInput);
const decodeDesktopStatusInput = Schema.decodeUnknownSync(DesktopSshHostStatusInputSchema);
const decodeDesktopBootstrap = Schema.decodeUnknownSync(DesktopSshEnvironmentBootstrapSchema);
const decodeDesktopPending = Schema.decodeUnknownSync(DesktopSshRuntimePendingResultSchema);
const decodeAdd = Schema.decodeUnknownSync(SshHostAddInput);
const decodeAlias = Schema.decodeUnknownSync(SshHostAlias);
const decodePrepare = Schema.decodeUnknownSync(SshHostPrepareInput);
const decodeForget = Schema.decodeUnknownSync(SshHostForgetInput);
const decodeProgress = Schema.decodeUnknownSync(SshHandoffProgressResult);
const decodeUpdateInput = Schema.decodeUnknownSync(SshRuntimeUpdateInput);
const resultCodec = Schema.toCodecJson(SshHostResult);
const encodeResultWire = Schema.encodeSync(resultCodec);
const setup = { operationId: "setup-1", generation: 2, stage: "runtime" } as const;
const progress = {
  kind: "available",
  host: "vps-1",
  operationId: setup.operationId,
  generation: setup.generation,
  result: { kind: "ok", status: { ...stopped, setup } },
} as const;

describe("SSH host security, injection, and safety contracts", () => {
  it.each(["", " ", "-option", "two hosts", "a/b", "vps\nother", "vps\0", "2001:db8::1", "a".repeat(65)])(
    "rejects invalid server alias %j in every alias input",
    (host) => {
      expect(() => decodeAlias(host)).toThrow();
      expect(() => decodeStatusInput({ host })).toThrow();
      expect(() => decodeUpdateInput({ host })).toThrow();
      expect(() => decodePrepare({ host })).toThrow();
      expect(() => decodeForget({ host, stopRuntime: "no" })).toThrow();
      expect(() => decodeAdd({ address: "vps", alias: host })).toThrow();
    },
  );

  it("quotes shell metacharacters and apostrophes in generated ssh-copy-id commands", () => {
    const result = buildSshKeyAuthInstructions({
      originLabel: "Home Mac",
      host: "vps;$(touch nope)",
      user: "o'brien",
      port: 2222,
      publicKeyPath: "/home/O'Brien/key $(touch nope).pub",
    });
    expect(result.command).toBe(
      "ssh-copy-id -i '/home/O'\\''Brien/key $(touch nope).pub' -p '2222' 'o'\\''brien@vps;$(touch nope)'",
    );
    const aliased = buildSshKeyAuthInstructions({
      originLabel: "Home Mac",
      host: "private.example",
      alias: "private'alias",
      user: "root",
      port: 2222,
      publicKeyPath: "/keys/id_ed25519.pub",
    });
    expect(aliased.command).toBe("ssh-copy-id -i '/keys/id_ed25519.pub' 'private'\\''alias'");
  });

  it("restricts public keys and keyAuth to auth_failed, strips private trust context, and binds operation/generation", () => {
    const publicKey = "ssh-ed25519 public-key";
    for (const state of SshHostState.literals) {
      if (state === "auth_failed") continue;
      const status = {
        ...stopped,
        state,
        publicKey,
        ...(state === "preparing" ? { phase: "checking" as const } : {}),
        ...(state === "failed" ? { failure: { reason: "missing_tools" as const, fix } } : {}),
        ...(state === "providers_not_ready" ? { providers } : {}),
      };
      expect(validateSshHostStatus(status)).toBe(false);
      expect(() => decodeStatus(status)).toThrow();
    }
    const keyAuth = buildSshKeyAuthInstructions({
      originLabel: "Origin",
      host: "box",
      user: "root",
      port: 2222,
      generatedKey: true,
      publicKey: "ssh-ed25519 AAAA",
      publicKeyPath: "/origin/key.pub",
    });
    expect(() =>
      decodeStatus({ ...stopped, state: "auth_failed", publicKey: "other", keyAuth }),
    ).toThrow();
    expect(
      decodeProgress({
        ...progress,
        fingerprint: "SHA256:private",
        human: { location: "origin" },
        args: { private: true },
      }),
    ).toEqual(progress);
    for (const mismatched of [
      { ...setup, operationId: "setup-old" },
      { ...setup, generation: 1 },
    ]) {
      expect(() =>
        decodeProgress({
          ...progress,
          result: { kind: "ok", status: { ...stopped, setup: mismatched } },
        }),
      ).toThrow();
    }
  });

  it("requires explicit stopRuntime policy, rejects force update modes, and guards replaceTarget kill safety", () => {
    for (const stopRuntime of [undefined, "force", true]) {
      expect(() => decodeForget({ host: "vps-1", stopRuntime })).toThrow();
    }
    const decodeDesktopUpdate = Schema.decodeUnknownSync(DesktopSshRuntimeUpdateInputSchema);
    const target = { alias: "vps-1", hostname: "192.0.2.1", username: "runner", port: 2222 };
    for (const mode of ["force", true, null]) {
      expect(() => decodeUpdateInput({ host: "vps-1", mode })).toThrow();
      expect(() => decodeDesktopUpdate({ target, mode })).toThrow();
    }
    const replaceTarget = { pid: 43406, port: 3773, startedAt: "Tue Nov 11 08:01:02 2026" };
    const status = { ...stopped, state: "update_blocked", replaceTarget };
    expect(decodeStatus(status).replaceTarget).toEqual(replaceTarget);
    expect(decodePreviousStatus(status)).toMatchObject({ state: "update_blocked" });
    for (const bad of [
      { ...replaceTarget, pid: 1 },
      { ...replaceTarget, port: 0 },
      { ...replaceTarget, startedAt: "Tue'; kill -9 1" },
    ]) {
      expect(() => decodeStatus({ ...stopped, replaceTarget: bad })).toThrow();
    }
  });
});

describe("SSH host wire compatibility (af65f23e5)", () => {
  it("preserves Desktop IPv6 hostnames while rejecting them on alias-only server RPCs", () => {
    const hostname = "2001:db8::1";
    const target = { alias: `[${hostname}]:22`, hostname, username: "root", port: 22 };
    expect(decodeDesktopStatusInput({ target }).target).toEqual(target);
    expect(() => decodeStatusInput({ host: hostname })).toThrow();
  });

  it("af65f23e5 clients decode drain deferral and desktop pending/bootstrap metadata", () => {
    const refreshDeferred = {
      reason: "archive_unavailable",
      requestedVersion: stopped.requestedVersion,
      detail: "Refresh deferred: archive for 0.4.3 unavailable",
    } as const;
    const current = decodeStatus({
      ...stopped,
      state: "ready",
      refreshDeferred: { ...refreshDeferred, refreshCause: "drain_unavailable" },
    });
    const previous = { ...current, refreshDeferred };
    expect(decodePreviousStatus(current)).toEqual(previous);
    expect(() =>
      decodePreviousStatus({
        ...current,
        refreshDeferred: { ...refreshDeferred, reason: "drain_unavailable" },
      }),
    ).toThrow();
    expect(decodePreviousResultWire(encodeResultWire({ kind: "ok", status: current }))).toEqual({
      kind: "ok",
      status: previous,
    });

    const pending = {
      reason: "unknown",
      replacement: "older",
      refreshCause: "drain_unavailable",
      requestedVersion: "0.4.3",
      liveVersion: "0.4.2",
    } as const;
    expect(() => decodePreviousPending({ ...pending, detail: "drain-unavailable" })).toThrow();
    const { refreshCause: _cause, ...previousPending } = pending;
    const target = { alias: "box", hostname: "box", username: null, port: null };
    const result = decodeDesktopPending({ type: "ssh-runtime-pending", target, pending });
    expect(decodePreviousDesktopPending(result)).toEqual({ ...result, pending: previousPending });
    const bootstrap = decodeDesktopBootstrap({
      target,
      httpBaseUrl: "http://127.0.0.1:3773/",
      wsBaseUrl: "ws://127.0.0.1:3773/",
      pairingToken: null,
      pendingReplacement: pending,
    });
    expect(decodePreviousBootstrap(bootstrap)).toEqual({
      ...bootstrap,
      pendingReplacement: previousPending,
    });
  });
});
