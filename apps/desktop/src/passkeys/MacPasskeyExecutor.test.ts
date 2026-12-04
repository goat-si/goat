import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { installDesktopPasskeyIpc, type PasskeyBroadcastTarget, type PasskeyIpcEvent, type PasskeyIpcMain } from "./DesktopPasskeyIpc.ts";
import { MacPasskeyExecutor, resolveMacPasskeyHelperPath } from "./MacPasskeyExecutor.ts";
import { applyPasskeyBridgeEnv, PASSKEY_BRIDGE_SOCKET_ENV, PASSKEY_BRIDGE_TOKEN_ENV, PASSKEY_HELPER_ENV, stripPasskeyBridgeEnv } from "./passkeyBridgeEnv.ts";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import {
  MAC_PASSKEY_BRIDGE_VERSION,
  PasskeyBridgeError,
  type DesktopPasskeyStateSnapshot,
  type MacPasskeyBridgeRequest,
} from "./types.ts";

const tempDirs: string[] = [];
const spawnedPids: number[] = [];

function makeTempDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "g2pk-exec-"));
  tempDirs.push(dir);
  return dir;
}

afterEach(() => {
  for (const pid of spawnedPids.splice(0)) {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // Already exited.
    }
  }
  for (const dir of tempDirs.splice(0)) {
    rmSync(dir, { recursive: true, force: true });
  }
});

const SAMPLE_REQUEST: MacPasskeyBridgeRequest = {
  operation: "assert",
  version: MAC_PASSKEY_BRIDGE_VERSION,
  request: {
    rpId: "example.com",
    origin: "https://app.example.com",
    challengeB64url: Buffer.alloc(32, 0x42).toString("base64url"),
    timeoutMs: 30_000,
  },
};

describe("MacPasskeyExecutor & env helpers", () => {
  it("fails closed on non-macOS platforms and when macOS helper is absent", async () => {
    const linuxExec = new MacPasskeyExecutor({
      platform: "linux",
      isExecutable: () => true,
    });
    const linuxStatus = linuxExec.status();
    assert.equal(linuxStatus.available, false);
    assert.equal(linuxStatus.platform, "linux");
    assert.equal(linuxStatus.requiresUserPresence, true);
    assert.match(linuxStatus.unavailableReason ?? "", /Linux/);
    await assert.rejects(
      () => linuxExec.execute(SAMPLE_REQUEST, new AbortController().signal),
      (err: unknown) => err instanceof PasskeyBridgeError && err.code === "unsupported_platform",
    );

    const macMissing = new MacPasskeyExecutor({
      platform: "darwin",
      packaged: true,
      execPath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
      resourcesPath: "/Applications/GOAT 2.app/Contents/Resources",
      env: { GOAT2_PASSKEY_HELPER: "/tmp/untrusted-helper" },
      isExecutable: (p) => p === "/tmp/untrusted-helper",
    });
    // Packaged builds ignore env overrides.
    assert.equal(macMissing.resolveHelperPath(), null);
    assert.equal(macMissing.status().available, false);
    assert.equal(macMissing.status().platform, "mac_os");
    await assert.rejects(
      () => macMissing.execute(SAMPLE_REQUEST, new AbortController().signal),
      (err: unknown) => err instanceof PasskeyBridgeError && err.code === "bridge_unavailable",
    );

    const bundledPath = resolveMacPasskeyHelperPath({
      platform: "darwin",
      packaged: true,
      execPath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
      resourcesPath: "/Applications/GOAT 2.app/Contents/Resources",
      env: {},
      isExecutable: (p) => p === "/Applications/GOAT 2.app/Contents/Helpers/goat2-passkey-helper",
    });
    assert.equal(bundledPath, "/Applications/GOAT 2.app/Contents/Helpers/goat2-passkey-helper");
    assert.equal(resolveMacPasskeyHelperPath({
      platform: "darwin", packaged: true,
      execPath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
      resourcesPath: "/Applications/GOAT 2.app/Contents/Resources",
      env: { GOAT2_PASSKEY_HELPER: "/tmp/untrusted-helper" },
      isExecutable: (p) => p === "/tmp/untrusted-helper" || p.endsWith("/Resources/bin/goat2-passkey-helper"),
    }), "/Applications/GOAT 2.app/Contents/Resources/bin/goat2-passkey-helper");
  });

  it("probes the helper without sending a ceremony request and fails closed on invalid output", async () => {
    const dir = makeTempDir();
    const helperPath = join(dir, "probe.mjs");
    writeFileSync(
      helperPath,
      `#!${process.execPath}\nif (process.argv[2] !== "--probe" || process.env.GOAT2_PASSKEY_BRIDGE_TOKEN) process.exit(1);\nconsole.log(JSON.stringify({status:"ok",version:1,helper:"goat2-passkey-helper",platform:"mac_os",supportsAssertion:true,supportsRegistration:true,requiresUserPresence:true}));\n`,
      { mode: 0o755 },
    );
    const badProbePath = join(dir, "bad-probe.mjs");
    writeFileSync(
      badProbePath,
      `#!${process.execPath}\nconsole.log(JSON.stringify({status:"ok",version:1,helper:"wrong"}));\n`,
      { mode: 0o755 },
    );
    const executor = new MacPasskeyExecutor({
      platform: "darwin",
      env: { GOAT2_PASSKEY_HELPER: helperPath, GOAT2_PASSKEY_BRIDGE_TOKEN: "secret" },
    });
    assert.equal(await executor.probe(), true);
    assert.equal(
      await new MacPasskeyExecutor({ platform: "darwin", env: { GOAT2_PASSKEY_HELPER: badProbePath } }).probe(),
      false,
    );
    assert.equal(await new MacPasskeyExecutor({ platform: "linux" }).probe(), false);
  });

  it("fails closed before probing and enforces partial and unavailable capabilities", async () => {
    const dir = makeTempDir();
    const helper = join(dir, "capabilities.mjs");
    const marker = join(dir, "ceremony");
    const writeHelper = (assertion: boolean, registration: boolean) => writeFileSync(helper,
      `#!${process.execPath}\nimport { writeFileSync } from "node:fs";\nif (process.argv[2] === "--probe") { console.log(JSON.stringify({status:"ok",version:1,helper:"goat2-passkey-helper",platform:"mac_os",supportsAssertion:${assertion},supportsRegistration:${registration},requiresUserPresence:true,unavailableReason:"<b>Denied</b>"})); } else { writeFileSync(${JSON.stringify(marker)}, "spawned"); }\n`, {mode: 0o755});
    writeHelper(false, false);
    const executor = new MacPasskeyExecutor({ platform: "darwin", env: { GOAT2_PASSKEY_HELPER: helper } });
    assert.equal(executor.status().available, false);
    assert.match(executor.status().unavailableReason ?? "", /not been probed/);
    await assert.rejects(() => executor.execute(SAMPLE_REQUEST, new AbortController().signal),
      (error: unknown) => error instanceof PasskeyBridgeError && error.code === "bridge_unavailable" && error.detail === "Denied");
    assert.equal(existsSync(marker), false);
    writeHelper(true, false);
    assert.equal(await executor.probe(), true);
    assert.equal(executor.status().supportsAssertion, true);
    assert.equal(executor.status().supportsRegistration, false);
    const registration = { ...SAMPLE_REQUEST, operation: "register" } as unknown as MacPasskeyBridgeRequest;
    await assert.rejects(() => executor.execute(registration, new AbortController().signal),
      (error: unknown) => error instanceof PasskeyBridgeError && error.code === "bridge_unavailable");
    assert.equal(existsSync(marker), false);
  });

  it("executes a configured helper without shell interpolation, strips bridge token from helper env, and validates output", async () => {
    const dir = makeTempDir();
    const helperPath = join(dir, "helper.mjs");
    const credId = Buffer.alloc(16, 0xaa).toString("base64url");
    const clientData = Buffer.from('{"type":"webauthn.get"}').toString("base64url");
    const authData = Buffer.alloc(37, 0xbb).toString("base64url");
    const sig = Buffer.alloc(64, 0xcc).toString("base64url");

    writeFileSync(
      helperPath,
      [
        `#!${process.execPath}`,
        `if (process.argv[2] === "--probe") { console.log(JSON.stringify({status:"ok",version:1,helper:"goat2-passkey-helper",platform:"mac_os",supportsAssertion:true,supportsRegistration:true,requiresUserPresence:true})); process.exit(0); }`,
        `let data = "";`,
        `process.stdin.setEncoding("utf8");`,
        `process.stdin.on("data", (chunk) => { data += chunk; });`,
        `process.stdin.on("end", () => {`,
        `  if (process.env.GOAT2_PASSKEY_BRIDGE_TOKEN) {`,
        `    process.stdout.write(JSON.stringify({ status: "error", version: 1, error: { code: "bridge_error", detail: "token leaked" } }) + "\\n");`,
        `    return;`,
        `  }`,
        `  const req = JSON.parse(data.trim());`,
        `  if (req.payload.request.rpId === "cancel.example.com") {`,
        `    process.stdout.write(JSON.stringify({ status: "error", version: 1, error: { code: "user_cancelled", detail: "User dismissed Touch ID" } }) + "\\n");`,
        `    return;`,
        `  }`,
        `  process.stdout.write(JSON.stringify({`,
        `    status: "ok",`,
        `    version: 1,`,
        `    payload: {`,
        `      operation: "assertion",`,
        `      version: 1,`,
        `      response: {`,
        `        credentialIdB64url: ${JSON.stringify(credId)},`,
        `        clientDataJsonB64url: ${JSON.stringify(clientData)},`,
        `        authenticatorDataB64url: ${JSON.stringify(authData)},`,
        `        signatureB64url: ${JSON.stringify(sig)},`,
        `        userHandleB64url: null,`,
        `      },`,
        `    },`,
        `  }) + "\\n");`,
        `});`,
      ].join("\n"),
      { mode: 0o755 },
    );
    chmodSync(helperPath, 0o755);

    const executor = new MacPasskeyExecutor({
      platform: "darwin",
      packaged: false,
      env: {
        PATH: process.env.PATH ?? "",
        GOAT2_PASSKEY_HELPER: helperPath,
        GOAT2_PASSKEY_BRIDGE_TOKEN: "must-not-leak-to-helper",
      },
    });
    assert.equal(executor.status().available, false);

    const ok = await executor.execute(SAMPLE_REQUEST, new AbortController().signal);
    assert.equal(ok.operation, "assertion");
    if (ok.operation === "assertion") {
      assert.equal(ok.response.signatureB64url, sig);
    }

    await assert.rejects(
      () =>
        executor.execute(
          {
            ...SAMPLE_REQUEST,
            request: {
              ...SAMPLE_REQUEST.request,
              rpId: "cancel.example.com",
              origin: "https://cancel.example.com",
            },
          },
          new AbortController().signal,
        ),
      (err: unknown) => err instanceof PasskeyBridgeError && err.code === "user_cancelled",
    );
  });

  it("applies and strips passkey bridge environment variables cleanly", () => {
    const env: NodeJS.ProcessEnv = {
      PATH: "/usr/bin",
      [PASSKEY_HELPER_ENV]: "/old/helper",
    };
    applyPasskeyBridgeEnv(env, {
      socketPath: "/tmp/pk.sock",
      authToken: "tok-123",
    });
    assert.equal(env[PASSKEY_BRIDGE_SOCKET_ENV], "/tmp/pk.sock");
    assert.equal(env[PASSKEY_BRIDGE_TOKEN_ENV], "tok-123");
    assert.equal(env[PASSKEY_HELPER_ENV], undefined);

    stripPasskeyBridgeEnv(env);
    assert.equal(env[PASSKEY_BRIDGE_SOCKET_ENV], undefined);
    assert.equal(env[PASSKEY_BRIDGE_TOKEN_ENV], undefined);
    assert.equal(env.PATH, "/usr/bin");
  });

  it("escalates to SIGKILL when a helper ignores SIGTERM and holds settlement until the child exits", async () => {
    const dir = makeTempDir();
    const helperPath = join(dir, "stubborn-helper.mjs");
    const pidFile = join(dir, "ready.pid");

    writeFileSync(
      helperPath,
      [
        `#!${process.execPath}`,
        `if (process.argv[2] === "--probe") { console.log(JSON.stringify({status:"ok",version:1,helper:"goat2-passkey-helper",platform:"mac_os",supportsAssertion:true,supportsRegistration:true,requiresUserPresence:true})); process.exit(0); }`,
        `import { writeFileSync } from "node:fs";`,
        `process.on("SIGTERM", () => { /* intentionally ignore SIGTERM */ });`,
        `process.stdin.resume();`,
        `writeFileSync(${JSON.stringify(pidFile)}, String(process.pid), "utf8");`,
        `setInterval(() => {}, 10_000);`,
      ].join("\n"),
      { mode: 0o755 },
    );
    chmodSync(helperPath, 0o755);

    const executor = new MacPasskeyExecutor({
      platform: "darwin",
      packaged: false,
      killGraceMs: 150,
      env: {
        PATH: process.env.PATH ?? "",
        GOAT2_PASSKEY_HELPER: helperPath,
      },
    });

    const controller = new AbortController();
    const execution = executor.execute(SAMPLE_REQUEST, controller.signal);

    // Wait bounded for the child to prove it started and installed its SIGTERM trap before aborting.
    const deadline = Date.now() + 10_000;
    let helperPid = 0;
    while (Date.now() < deadline) {
      if (existsSync(pidFile)) {
        const parsed = Number.parseInt(readFileSync(pidFile, "utf8").trim(), 10);
        if (Number.isInteger(parsed) && parsed > 0) {
          helperPid = parsed;
          break;
        }
      }
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    assert.ok(helperPid > 0, "helper did not write ready pid file within 10s");
    spawnedPids.push(helperPid);

    controller.abort(new PasskeyBridgeError("user_cancelled", "Cancelled stubborn helper"));

    await assert.rejects(
      () => execution,
      (err: unknown) => err instanceof PasskeyBridgeError && err.code === "user_cancelled",
    );

    // At the exact moment execution settles, SIGKILL must already have terminated the child.
    assert.throws(
      () => process.kill(helperPid, 0),
      (err: unknown) =>
        typeof err === "object" &&
        err !== null &&
        "code" in err &&
        (err as { readonly code?: unknown }).code === "ESRCH",
    );
  });

  it("strips control characters, ANSI escape codes, and HTML markup and bounds helper error detail strings to 256 characters", async () => {
    const dir = makeTempDir();
    const helperPath = join(dir, "noisy-detail-helper.mjs");
    const noisyDetail = `\u0000\u001b[31m<b>Error:</b>\r\n${"Z".repeat(400)}`;

    writeFileSync(
      helperPath,
      [
        `#!${process.execPath}`,
        `if (process.argv[2] === "--probe") { console.log(JSON.stringify({status:"ok",version:1,helper:"goat2-passkey-helper",platform:"mac_os",supportsAssertion:true,supportsRegistration:true,requiresUserPresence:true,unavailableReason:""})); process.exit(0); }`,
        `process.stdin.resume();`,
        `process.stdin.on("end", () => {`,
        `  process.stdout.write(JSON.stringify({`,
        `    status: "error",`,
        `    version: 1,`,
        `    error: { code: "bridge_unavailable", detail: ${JSON.stringify(noisyDetail)} },`,
        `  }) + "\\n");`,
        `});`,
      ].join("\n"),
      { mode: 0o755 },
    );
    chmodSync(helperPath, 0o755);

    const executor = new MacPasskeyExecutor({
      platform: "darwin",
      packaged: false,
      env: {
        PATH: process.env.PATH ?? "",
        GOAT2_PASSKEY_HELPER: helperPath,
      },
    });

    await assert.rejects(
      () => executor.execute(SAMPLE_REQUEST, new AbortController().signal),
      (err: unknown) => {
        if (!(err instanceof PasskeyBridgeError)) return false;
        assert.equal(err.code, "bridge_unavailable");
        assert.equal(err.detail.length, 256);
        assert.equal(/[\u0000-\u001f\u007f-\u009f]/.test(err.detail), false);
        assert.ok(err.detail.startsWith("Error:ZZZ"));
        return true;
      },
    );
    // Available probe with empty unavailableReason must stay null, not fallback to unavailable text.
    assert.equal(executor.status().available, true);
    assert.equal(executor.status().unavailableReason, null);
  });

  it("redacts secrets split across ANSI, C1 CSI/OSC, nested HTML, and zero-width format chars and fails closed on deep markup", async () => {
    const dir = makeTempDir();
    const helperPath = join(dir, "leaky-helper.mjs");
    const probeLeak = "Probe failed for sk-\u009b31mABCD\u200bEFGH<scr<b>ipt></scr<b>ipt>IJKL\u009d0;title\u0007\ufeffMNOP1234";
    const errLeak = "token=ghp_\u001b[31m12345678\u200b901234567890";
    const deepMarkupLeak = `${"<".repeat(12)}b${">".repeat(12)}sk-ABCDEFGHIJKLMNOP1234`;

    writeFileSync(
      helperPath,
      [
        `#!${process.execPath}`,
        `if (process.argv[2] === "--probe") {`,
        `  const mode = process.env.GOAT2_TEST_LEAK_MODE;`,
        `  if (mode === "probe") {`,
        `    console.log(JSON.stringify({status:"ok",version:1,helper:"goat2-passkey-helper",platform:"mac_os",supportsAssertion:false,supportsRegistration:false,requiresUserPresence:true,unavailableReason:${JSON.stringify(probeLeak)}}));`,
        `  } else if (mode === "deep") {`,
        `    console.log(JSON.stringify({status:"ok",version:1,helper:"goat2-passkey-helper",platform:"mac_os",supportsAssertion:false,supportsRegistration:false,requiresUserPresence:true,unavailableReason:${JSON.stringify(deepMarkupLeak)}}));`,
        `  } else {`,
        `    console.log(JSON.stringify({status:"ok",version:1,helper:"goat2-passkey-helper",platform:"mac_os",supportsAssertion:true,supportsRegistration:true,requiresUserPresence:true}));`,
        `  }`,
        `  process.exit(0);`,
        `}`,
        `process.stdin.resume();`,
        `process.stdin.on("end", () => {`,
        `  process.stdout.write(JSON.stringify({status:"error",version:1,error:{code:"bridge_unavailable",detail:${JSON.stringify(errLeak)}}}) + "\\n");`,
        `});`,
      ].join("\n"),
      { mode: 0o755 },
    );

    const probeExec = new MacPasskeyExecutor({
      platform: "darwin",
      env: { GOAT2_PASSKEY_HELPER: helperPath, GOAT2_TEST_LEAK_MODE: "probe" },
    });
    assert.equal(await probeExec.probe(), false);
    const reason = probeExec.status().unavailableReason ?? "";
    assert.equal(reason, "Probe failed for [REDACTED]");

    const deepExec = new MacPasskeyExecutor({
      platform: "darwin",
      env: { GOAT2_PASSKEY_HELPER: helperPath, GOAT2_TEST_LEAK_MODE: "deep" },
    });
    assert.equal(await deepExec.probe(), false);
    assert.equal(deepExec.status().unavailableReason, "macOS passkey helper is unavailable");

    const exec = new MacPasskeyExecutor({
      platform: "darwin",
      env: { GOAT2_PASSKEY_HELPER: helperPath, GOAT2_TEST_LEAK_MODE: "exec" },
    });
    await assert.rejects(
      () => exec.execute(SAMPLE_REQUEST, new AbortController().signal),
      (err: unknown) => {
        if (!(err instanceof PasskeyBridgeError)) return false;
        assert.equal(err.code, "bridge_unavailable");
        assert.ok(err.detail.includes("[REDACTED]"), err.detail);
        assert.equal(err.detail.includes("12345678"), false, err.detail);
        return true;
      },
    );
  });

  it("aborts a slow cold probe during execute without poisoning the probe cache", async () => {
    const dir = makeTempDir();
    const helperPath = join(dir, "slow-probe.mjs");
    const pidFile = join(dir, "probe.pid");
    writeFileSync(
      helperPath,
      [
        `#!${process.execPath}`,
        `import { writeFileSync } from "node:fs";`,
        `if (process.argv[2] === "--probe") {`,
        `  if (process.env.GOAT2_TEST_FAST_PROBE === "1") {`,
        `    console.log(JSON.stringify({status:"ok",version:1,helper:"goat2-passkey-helper",platform:"mac_os",supportsAssertion:true,supportsRegistration:true,requiresUserPresence:true}));`,
        `    process.exit(0);`,
        `  }`,
        `  writeFileSync(${JSON.stringify(pidFile)}, String(process.pid), "utf8");`,
        `  setInterval(() => {}, 10_000);`,
        `}`,
      ].join("\n"),
      { mode: 0o755 },
    );

    const env: NodeJS.ProcessEnv = { PATH: process.env.PATH ?? "", GOAT2_PASSKEY_HELPER: helperPath };
    const executor = new MacPasskeyExecutor({ platform: "darwin", probeTimeoutMs: 30_000, env });
    const controller = new AbortController();
    const pending = executor.execute(SAMPLE_REQUEST, controller.signal);
    const assertion = assert.rejects(
      () => pending,
      (err: unknown) => err instanceof PasskeyBridgeError && err.code === "user_cancelled",
    );

    const deadline = Date.now() + 10_000;
    let probePid = 0;
    while (Date.now() < deadline) {
      if (existsSync(pidFile)) {
        const parsed = Number.parseInt(readFileSync(pidFile, "utf8").trim(), 10);
        if (Number.isInteger(parsed) && parsed > 0) {
          probePid = parsed;
          break;
        }
      }
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    assert.ok(probePid > 0, "slow probe did not start within 10s");
    spawnedPids.push(probePid);

    controller.abort(new PasskeyBridgeError("user_cancelled", "Cancelled during cold probe"));
    await assertion;
    // Probe child must already have exited by the time execute() settles.
    assert.throws(
      () => process.kill(probePid, 0),
      (err: unknown) =>
        typeof err === "object" &&
        err !== null &&
        "code" in err &&
        (err as { readonly code?: unknown }).code === "ESRCH",
    );
    // Aborted probe must not poison cache as permanently failed; next probe succeeds cleanly.
    assert.match(executor.status().unavailableReason ?? "", /not been probed/);
    env.GOAT2_TEST_FAST_PROBE = "1";
    assert.equal(await executor.probe(), true);
    assert.equal(executor.status().available, true);
  });
});

describe("DesktopPasskeyIpc", () => {
  it("enforces trusted sender checks, forwards cancel, broadcasts state snapshots, and cleans up on dispose", async () => {
    const handlers = new Map<string, (event: PasskeyIpcEvent, ...args: unknown[]) => unknown>();
    const ipcMain: PasskeyIpcMain = {
      handle(channel, listener) {
        handlers.set(channel, listener);
      },
      removeHandler(channel) {
        handlers.delete(channel);
      },
    };

    const listeners = new Set<(state: DesktopPasskeyStateSnapshot) => void>();
    const cancelledIds: Array<string | undefined> = [];
    let disposedCount = 0;
    let currentState: DesktopPasskeyStateSnapshot = {
      status: {
        available: true,
        platform: "mac_os",
        supportsAssertion: true,
        supportsRegistration: true,
        requiresUserPresence: true,
        unavailableReason: null,
      },
      activePrompt: null,
    };

    const sent: Array<{ readonly channel: string; readonly state: DesktopPasskeyStateSnapshot }> = [];
    const target: PasskeyBroadcastTarget = {
      isDestroyed: () => false,
      send(channel, state) {
        sent.push({ channel, state });
      },
    };

    const trustedEvent: PasskeyIpcEvent = { sender: "trusted", senderFrame: "top" };
    const untrustedEvent: PasskeyIpcEvent = { sender: "guest", senderFrame: "sub" };

    const controller = installDesktopPasskeyIpc({
      ipcMain,
      bridge: {
        getState: () => currentState,
        cancel: (requestId) => {
          cancelledIds.push(requestId);
          return { cancelled: true };
        },
        subscribe: (listener) => {
          listeners.add(listener);
          return () => listeners.delete(listener);
        },
        dispose: () => {
          disposedCount += 1;
        },
      },
      isTrustedInvoke: (event) => event.sender === "trusted",
      getBroadcastTargets: () => [target],
    });

    const getStatusHandler = handlers.get(IPC_CHANNELS.PASSKEY_GET_STATUS);
    const cancelHandler = handlers.get(IPC_CHANNELS.PASSKEY_CANCEL);
    assert.ok(getStatusHandler && cancelHandler);

    assert.throws(() => getStatusHandler(untrustedEvent), /Untrusted/);
    assert.throws(() => cancelHandler(untrustedEvent, { requestId: "r1" }), /Untrusted/);
    assert.throws(() => cancelHandler(trustedEvent, "bad-payload"), /Invalid/);

    assert.deepEqual(getStatusHandler(trustedEvent), currentState);
    assert.deepEqual(cancelHandler(trustedEvent, { requestId: "req-9" }), { cancelled: true });
    assert.deepEqual(cancelHandler(trustedEvent, undefined), { cancelled: true });
    assert.deepEqual(cancelledIds, ["req-9", undefined]);

    controller.syncTarget(target);
    assert.equal(sent.length, 1);
    assert.equal(sent[0]?.channel, IPC_CHANNELS.PASSKEY_STATE);

    currentState = {
      ...currentState,
      activePrompt: {
        requestId: "req-10",
        operation: "assert",
        rpId: "example.com",
        origin: "https://app.example.com",
        phase: "pending_presence",
        requiresUserPresence: true,
        startedAt: "2026-12-02T00:00:00Z",
        settledAt: null,
        detail: null,
      },
    };
    for (const listener of listeners) listener(currentState);
    assert.equal(sent.length, 2);
    assert.equal(sent[1]?.state.activePrompt?.requestId, "req-10");

    controller.dispose();
    assert.equal(disposedCount, 1);
    assert.equal(handlers.size, 0);
  });
});
