import assert from "node:assert/strict";
import { existsSync, mkdtempSync, rmSync, statSync } from "node:fs";
import { createConnection } from "node:net";
import { basename, dirname, join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { validatePasskeyOriginAndPolicy, validatePasskeyRpId } from "./policy.ts";
import { MAX_UNIX_SOCKET_PATH_BYTES, PasskeyBridgeServer } from "./PasskeyBridgeServer.ts";
import {
  MAC_PASSKEY_BRIDGE_VERSION,
  PasskeyBridgeError,
  type DesktopPasskeyStateSnapshot,
  type MacNativePasskeyExecutor,
  type MacPasskeyBridgeRequest,
  type MacPasskeyBridgeResponse,
  type MacPasskeyBridgeWireRequest,
  type MacPasskeyBridgeWireResponse,
} from "./types.ts";

describe("passkey domain policy", () => {
  it("enforces PSL, origin scope and localhost rules", () => {
    for (const rp of ["com", "co.uk", "org.uk", "github.io", "pages.dev", "foo.ck", "app.localhost", "127.0.0.1", "::1"]) {
      assert.throws(() => validatePasskeyRpId(rp), { code: "invalid_request" }, rp);
    }
    for (const [rp, origin] of [["www.ck", "https://www.ck"], ["localhost", "http://localhost:3000"], ["localhost", "https://localhost"], ["example.com", "https://app.example.com"], ["example.co.uk", "https://sub.example.co.uk"], ["user.github.io", "https://user.github.io"]] as const) {
      assert.equal(validatePasskeyRpId(rp), rp);
      assert.equal(validatePasskeyOriginAndPolicy(origin, rp), origin);
    }
    for (const [rp, origin] of [["example.com", "https://evil-example.com"], ["a.example.com", "https://b.example.com"], ["sub.example.com", "https://example.com"], ["localhost", "https://example.com"]] as const) {
      assert.throws(() => validatePasskeyOriginAndPolicy(origin, rp), { code: "origin_rp_id_mismatch" });
    }
    for (const origin of ["https://app.localhost", "http://app.localhost:3000", "http://example.com", "https://127.0.0.1", "https://[::1]", "https://example.com/a/.."]) {
      assert.throws(() => validatePasskeyOriginAndPolicy(origin, "localhost"), { code: "invalid_request" }, origin);
    }
  });
});

const tempDirs: string[] = [];

function makeTempDir(): string {
  const dir = mkdtempSync("/tmp/g2pk-");
  tempDirs.push(dir);
  return dir;
}

afterEach(() => {
  for (const dir of tempDirs.splice(0)) {
    rmSync(dir, { recursive: true, force: true });
  }
});

const SAMPLE_CHALLENGE = Buffer.alloc(32, 0x42).toString("base64url");
const SAMPLE_CRED_ID = Buffer.alloc(16, 0x11).toString("base64url");
const SAMPLE_CLIENT_DATA = Buffer.from('{"type":"webauthn.get"}').toString("base64url");
const SAMPLE_AUTH_DATA = Buffer.alloc(37, 0x22).toString("base64url");
const SAMPLE_SIGNATURE = Buffer.alloc(64, 0x33).toString("base64url");
const SAMPLE_USER_ID = Buffer.alloc(16, 0x44).toString("base64url");
const SAMPLE_ATTESTATION = Buffer.alloc(48, 0x55).toString("base64url");

function sampleAssertWireRequest(
  requestId: string,
  authToken?: string,
): MacPasskeyBridgeWireRequest {
  return {
    version: MAC_PASSKEY_BRIDGE_VERSION,
    requestId,
    ...(authToken !== undefined ? { authToken } : {}),
    payload: {
      operation: "assert",
      version: MAC_PASSKEY_BRIDGE_VERSION,
      request: {
        rpId: "example.com",
        origin: "https://app.example.com",
        challengeB64url: SAMPLE_CHALLENGE,
        allowCredentialIdsB64url: [SAMPLE_CRED_ID],
        userVerification: "required",
        timeoutMs: 30_000,
      },
    },
  };
}

function sampleRegisterWireRequest(
  requestId: string,
  authToken: string,
): MacPasskeyBridgeWireRequest {
  return {
    version: MAC_PASSKEY_BRIDGE_VERSION,
    requestId,
    authToken,
    payload: {
      operation: "register",
      version: MAC_PASSKEY_BRIDGE_VERSION,
      request: {
        rpId: "example.com",
        rpName: "Example Corp",
        origin: "https://app.example.com",
        challengeB64url: SAMPLE_CHALLENGE,
        userIdB64url: SAMPLE_USER_ID,
        userName: "alice@example.com",
        userDisplayName: "Alice Example",
        residentKey: "preferred",
        userVerification: "required",
        attestation: "none",
        timeoutMs: 30_000,
      },
    },
  };
}

async function sendLine(socketPath: string, line: string): Promise<MacPasskeyBridgeWireResponse> {
  return await new Promise<MacPasskeyBridgeWireResponse>((resolve, reject) => {
    const client = createConnection(socketPath);
    const chunks: Buffer[] = [];
    client.once("error", reject);
    client.on("data", (chunk: Buffer) => chunks.push(chunk));
    client.once("end", () => {
      try {
        const raw = Buffer.concat(chunks).toString("utf8").trim();
        resolve(JSON.parse(raw) as MacPasskeyBridgeWireResponse);
      } catch (error) {
        reject(error);
      }
    });
    client.once("connect", () => {
      client.write(line);
    });
  });
}

function makeReadyExecutor(
  executeImpl: (
    request: MacPasskeyBridgeRequest,
    signal: AbortSignal,
  ) => Promise<MacPasskeyBridgeResponse>,
): MacNativePasskeyExecutor {
  return {
    status: () => ({
      available: true,
      platform: "mac_os",
      supportsAssertion: true,
      supportsRegistration: true,
      requiresUserPresence: true,
      unavailableReason: null,
    }),
    execute: executeImpl,
  };
}

describe("PasskeyBridgeServer", () => {
  it("waits for a probing helper to exit during disposal", async () => {
    let started!: () => void;
    let finish!: () => void;
    const ready = new Promise<void>((resolve) => { started = resolve; });
    const exited = new Promise<void>((resolve) => { finish = resolve; });
    const server = new PasskeyBridgeServer({
      runtimeDir: join(makeTempDir(), "rt"),
      executor: {
        ...makeReadyExecutor(async () => { throw new Error("unexpected execute"); }),
        probe: async (signal) => {
          started();
          await new Promise<void>((resolve) => signal?.addEventListener("abort", () => resolve(), { once: true }));
          await exited;
          return false;
        },
      },
    });
    const starting = server.start();
    await ready;
    let disposed = false;
    const disposal = server.dispose().then(() => { disposed = true; });
    await new Promise<void>((resolve) => setImmediate(resolve));
    const resolvedEarly = disposed;
    finish();
    assert.equal(resolvedEarly, false);
    await disposal;
    await starting;
  });
  it("waits for an aborted ceremony to exit and unlinks the socket before disposal resolves", async () => {
    let started!: () => void;
    let finish!: () => void;
    const ready = new Promise<void>((resolve) => { started = resolve; });
    const exited = new Promise<void>((resolve) => { finish = resolve; });
    const server = new PasskeyBridgeServer({
      runtimeDir: join(makeTempDir(), "rt"),
      executor: makeReadyExecutor(async (_request, signal) => {
        started();
        await new Promise<void>((resolve) => signal.addEventListener("abort", () => resolve(), { once: true }));
        await exited;
        throw new PasskeyBridgeError("user_cancelled", "Cancelled");
      }),
    });
    const conn = await server.start();
    assert.ok(conn);
    const request = sendLine(conn.socketPath, `${JSON.stringify(sampleAssertWireRequest("dispose", conn.authToken))}\n`).catch(() => undefined);
    await ready;
    let disposed = false;
    const disposal = server.dispose().then(() => { disposed = true; });
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(disposed, false);
    finish();
    await disposal;
    await request;
    assert.equal(existsSync(conn.socketPath), false);
  });
  it("does not bind a socket when probing reports unavailable", async () => {
    const runtimeDir = join(makeTempDir(), "rt");
    let probed = false;
    const executor: MacNativePasskeyExecutor = {
      probe: async () => { probed = true; return false; },
      status: () => ({ available: false, platform: "mac_os", supportsAssertion: false,
        supportsRegistration: false, requiresUserPresence: true, unavailableReason: "No profile" }),
      execute: async () => { throw new Error("unexpected ceremony"); },
    };
    const server = new PasskeyBridgeServer({ executor, runtimeDir });
    assert.equal(await server.start(), null);
    assert.equal(probed, true);
    assert.equal(server.getConnection(), null);
    assert.equal(existsSync(runtimeDir), false);
    server.dispose();
  });

  it("rejects unsupported operations before starting a ceremony", async () => {
    let calls = 0;
    const executor: MacNativePasskeyExecutor = {
      ...makeReadyExecutor(async () => { calls++; throw new Error("unexpected ceremony"); }),
      status: () => ({ available: true, platform: "mac_os", supportsAssertion: true,
        supportsRegistration: false, requiresUserPresence: true, unavailableReason: null }),
    };
    const server = new PasskeyBridgeServer({ executor, runtimeDir: join(makeTempDir(), "rt") });
    const conn = await server.start();
    assert.ok(conn);
    const response = await sendLine(conn.socketPath, JSON.stringify(sampleRegisterWireRequest("partial", conn.authToken)) + "\n");
    assert.equal(response.status, "error");
    if (response.status === "error") assert.equal(response.error.code, "bridge_unavailable");
    assert.equal(calls, 0);
    assert.equal(server.getState().activePrompt?.phase, "unavailable");
    server.dispose();
  });
  it("creates an owner-only Unix socket (0700 dir / 0600 sock) and completes assertion & registration", async () => {
    const dir = makeTempDir();
    const runtimeDir = join(dir, "rt");
    const executor = makeReadyExecutor(async (request) => {
      if (request.operation === "assert") {
        return {
          operation: "assertion",
          version: MAC_PASSKEY_BRIDGE_VERSION,
          response: {
            credentialIdB64url: SAMPLE_CRED_ID,
            clientDataJsonB64url: SAMPLE_CLIENT_DATA,
            authenticatorDataB64url: SAMPLE_AUTH_DATA,
            signatureB64url: SAMPLE_SIGNATURE,
            userHandleB64url: SAMPLE_USER_ID,
          },
        };
      }
      return {
        operation: "registration",
        version: MAC_PASSKEY_BRIDGE_VERSION,
        response: {
          credentialIdB64url: SAMPLE_CRED_ID,
          clientDataJsonB64url: SAMPLE_CLIENT_DATA,
          attestationObjectB64url: SAMPLE_ATTESTATION,
          transports: ["internal"],
        },
      };
    });

    const server = new PasskeyBridgeServer({ executor, runtimeDir });
    // Before start, status reports unavailable because socket is not listening yet.
    assert.equal(server.getStatus().available, false);

    const conn = await server.start();
    assert.ok(conn !== null);
    assert.equal(statSync(runtimeDir).mode & 0o777, 0o700);
    assert.equal(statSync(conn.socketPath).mode & 0o777, 0o600);
    assert.equal(server.getStatus().available, true);

    const phases: string[] = [];
    const unsubscribe = server.subscribe((snapshot) => {
      if (snapshot.activePrompt) phases.push(snapshot.activePrompt.phase);
    });

    // 0-byte EOF probe (Rust is_ready check) must not emit prompt state or errors
    await new Promise<void>((resolve, reject) => {
      const probe = createConnection(conn.socketPath, () => {
        probe.end();
      });
      probe.once("close", () => resolve());
      probe.once("error", reject);
    });
    assert.deepEqual(phases, []);

    const assertRes = await sendLine(
      conn.socketPath,
      `${JSON.stringify(sampleAssertWireRequest("req-1", conn.authToken))}\n`,
    );
    assert.equal(assertRes.status, "ok");
    if (assertRes.status === "ok") {
      assert.equal(assertRes.requestId, "req-1");
      assert.equal(assertRes.payload.operation, "assertion");
      if (assertRes.payload.operation === "assertion") {
        assert.equal(assertRes.payload.response.signatureB64url, SAMPLE_SIGNATURE);
      }
    }

    const regRes = await sendLine(
      conn.socketPath,
      `${JSON.stringify(sampleRegisterWireRequest("req-2", conn.authToken))}\n`,
    );
    assert.equal(regRes.status, "ok");
    if (regRes.status === "ok") {
      assert.equal(regRes.payload.operation, "registration");
    }

    assert.deepEqual(phases, ["pending_presence", "completed", "pending_presence", "completed"]);
    unsubscribe();
    await server.dispose();
    assert.throws(() => statSync(conn.socketPath));
  });

  it("rejects unauthorized, oversized, malformed, and protocol-mismatched requests", async () => {
    const dir = makeTempDir();
    const server = new PasskeyBridgeServer({
      executor: makeReadyExecutor(async () => {
        throw new Error("should not execute");
      }),
      runtimeDir: join(dir, "rt"),
      maxMessageBytes: 512,
    });
    const conn = await server.start();
    assert.ok(conn !== null);

    const wrongToken = await sendLine(
      conn.socketPath,
      `${JSON.stringify(sampleAssertWireRequest("req-auth", "wrong-token"))}\n`,
    );
    assert.equal(wrongToken.status, "error");
    if (wrongToken.status === "error") assert.equal(wrongToken.error.code, "unauthorized");

    const missingToken = await sendLine(
      conn.socketPath,
      `${JSON.stringify(sampleAssertWireRequest("req-no-auth"))}\n`,
    );
    assert.equal(missingToken.status, "error");
    if (missingToken.status === "error") assert.equal(missingToken.error.code, "unauthorized");

    const malformed = await sendLine(conn.socketPath, "{not-json\n");
    assert.equal(malformed.status, "error");
    if (malformed.status === "error") assert.equal(malformed.error.code, "invalid_request");

    const badVersion = await sendLine(
      conn.socketPath,
      `${JSON.stringify({ ...sampleAssertWireRequest("req-ver", conn.authToken), version: 99 })}\n`,
    );
    assert.equal(badVersion.status, "error");
    if (badVersion.status === "error") assert.equal(badVersion.error.code, "protocol_mismatch");

    const oversized = await sendLine(conn.socketPath, `${"x".repeat(1024)}\n`);
    assert.equal(oversized.status, "error");
    if (oversized.status === "error") assert.equal(oversized.error.code, "invalid_request");

    await server.dispose();
  });

  it("enforces single-flight execution and supports live user cancellation from UI", async () => {
    const dir = makeTempDir();
    let startedResolve: (() => void) | null = null;
    const started = new Promise<void>((resolve) => {
      startedResolve = resolve;
    });

    const executor = makeReadyExecutor(async (_request, signal) => {
      startedResolve?.();
      return await new Promise<MacPasskeyBridgeResponse>((_resolve, reject) => {
        signal.addEventListener(
          "abort",
          () => {
            reject(
              signal.reason instanceof PasskeyBridgeError
                ? signal.reason
                : new PasskeyBridgeError("user_cancelled", "Cancelled"),
            );
          },
          { once: true },
        );
      });
    });

    const server = new PasskeyBridgeServer({
      executor,
      runtimeDir: join(dir, "rt"),
    });
    const conn = await server.start();
    assert.ok(conn !== null);

    const observed: DesktopPasskeyStateSnapshot[] = [];
    server.subscribe((snap) => observed.push(snap));

    const firstPromise = sendLine(
      conn.socketPath,
      `${JSON.stringify(sampleAssertWireRequest("req-live", conn.authToken))}\n`,
    );
    await started;

    // Concurrent second request must fail closed with human_presence_required
    const secondRes = await sendLine(
      conn.socketPath,
      `${JSON.stringify(sampleAssertWireRequest("req-second", conn.authToken))}\n`,
    );
    assert.equal(secondRes.status, "error");
    if (secondRes.status === "error") {
      assert.equal(secondRes.error.code, "human_presence_required");
    }

    // Wrong requestId does not cancel active ceremony
    assert.deepEqual(server.cancel("other-id"), { cancelled: false });
    // Matching requestId cancels active ceremony
    assert.deepEqual(server.cancel("req-live"), { cancelled: true });

    const firstRes = await firstPromise;
    assert.equal(firstRes.status, "error");
    if (firstRes.status === "error") {
      assert.equal(firstRes.error.code, "user_cancelled");
    }

    const lastPrompt = observed[observed.length - 1]?.activePrompt;
    assert.equal(lastPrompt?.phase, "cancelled");
    assert.equal(lastPrompt?.rpId, "example.com");
    // Prompt state must never expose raw challenge or token
    const serialized = JSON.stringify(lastPrompt);
    assert.equal(serialized.includes(SAMPLE_CHALLENGE), false);
    assert.equal(serialized.includes(conn.authToken), false);

    await server.dispose();
  });

  it("independently enforces blocked hosts, parent-domain RP IDs, public suffixes, origin/rpId match, and canonical origins", async () => {
    const dir = makeTempDir();
    let executorCalls = 0;
    const server = new PasskeyBridgeServer({
      executor: makeReadyExecutor(async () => {
        executorCalls += 1;
        throw new Error("executor must never run for rejected requests");
      }),
      runtimeDir: join(dir, "rt"),
    });
    const conn = await server.start();
    assert.ok(conn !== null);

    const sendAssert = async (requestId: string, rpId: string, origin: string) => {
      const req: MacPasskeyBridgeWireRequest = {
        version: MAC_PASSKEY_BRIDGE_VERSION,
        requestId,
        authToken: conn.authToken,
        payload: {
          operation: "assert",
          version: MAC_PASSKEY_BRIDGE_VERSION,
          request: {
            rpId,
            origin,
            challengeB64url: SAMPLE_CHALLENGE,
            timeoutMs: 30_000,
          },
        },
      };
      return await sendLine(conn.socketPath, `${JSON.stringify(req)}\n`);
    };

    const blockedCases: ReadonlyArray<readonly [string, string]> = [
      ["accounts.google.com", "https://accounts.google.com"],
      ["google.com", "https://www.google.com"],
      ["stripe.com", "https://checkout.stripe.com"],
      ["checkout.stripe.com", "https://checkout.stripe.com"],
      ["github.com", "https://github.com"],
    ];
    for (const [idx, [rpId, origin]] of blockedCases.entries()) {
      const res = await sendAssert(`req-blocked-${idx}`, rpId, origin);
      assert.equal(res.status, "error", `expected error for ${rpId} / ${origin}`);
      if (res.status === "error") {
        assert.equal(res.error.code, "blocked_origin", `expected blocked_origin for ${rpId} / ${origin}`);
      }
      assert.equal(server.getState().activePrompt?.phase, "blocked_origin");
      assert.equal(server.getState().activePrompt?.rpId, rpId);
    }

    const mismatchRes = await sendAssert("req-mismatch", "example.com", "https://evil-example.com");
    assert.equal(mismatchRes.status, "error");
    if (mismatchRes.status === "error") {
      assert.equal(mismatchRes.error.code, "origin_rp_id_mismatch");
    }

    const invalidCases: ReadonlyArray<readonly [string, string]> = [
      ["co.uk", "https://co.uk"],
      ["github.io", "https://github.io"],
      ["example.com", "https://example.com/path"],
      ["example.com", "https://user:pass@example.com"],
      ["example.com", "https://example.com?foo=bar"],
      ["example.com", "https://example.com#frag"],
      ["127.0.0.1", "https://127.0.0.1"],
      ["Example.com", "https://example.com"],
    ];
    for (const [idx, [rpId, origin]] of invalidCases.entries()) {
      const res = await sendAssert(`req-invalid-${idx}`, rpId, origin);
      assert.equal(res.status, "error", `expected error for ${rpId} / ${origin}`);
      if (res.status === "error") {
        assert.equal(res.error.code, "invalid_request", `expected invalid_request for ${rpId} / ${origin}`);
      }
    }

    assert.equal(executorCalls, 0);
    await server.dispose();
  });

  it("cancels an active ceremony when the client disconnects mid-flight and allows subsequent requests", async () => {
    const dir = makeTempDir();
    let firstStartedResolve: (() => void) | null = null;
    const firstStarted = new Promise<void>((resolve) => {
      firstStartedResolve = resolve;
    });
    let firstAborted = false;
    let callCount = 0;

    const executor = makeReadyExecutor(async (_request, signal) => {
      callCount += 1;
      if (callCount === 1) {
        firstStartedResolve?.();
        return await new Promise<MacPasskeyBridgeResponse>((_resolve, reject) => {
          signal.addEventListener(
            "abort",
            () => {
              firstAborted = true;
              reject(
                signal.reason instanceof PasskeyBridgeError
                  ? signal.reason
                  : new PasskeyBridgeError("user_cancelled", "Cancelled"),
              );
            },
            { once: true },
          );
        });
      }
      return {
        operation: "assertion",
        version: MAC_PASSKEY_BRIDGE_VERSION,
        response: {
          credentialIdB64url: SAMPLE_CRED_ID,
          clientDataJsonB64url: SAMPLE_CLIENT_DATA,
          authenticatorDataB64url: SAMPLE_AUTH_DATA,
          signatureB64url: SAMPLE_SIGNATURE,
          userHandleB64url: null,
        },
      };
    });

    const server = new PasskeyBridgeServer({
      executor,
      runtimeDir: join(dir, "rt"),
    });
    const conn = await server.start();
    assert.ok(conn !== null);

    let settledResolve: ((snapshot: DesktopPasskeyStateSnapshot) => void) | null = null;
    const settledPromise = new Promise<DesktopPasskeyStateSnapshot>((resolve) => {
      settledResolve = resolve;
    });
    const unsubscribe = server.subscribe((snap) => {
      if (snap.activePrompt?.requestId === "req-drop" && snap.activePrompt.settledAt !== null) {
        settledResolve?.(snap);
      }
    });

    const client = createConnection(conn.socketPath, () => {
      client.write(`${JSON.stringify(sampleAssertWireRequest("req-drop", conn.authToken))}\n`);
    });
    await firstStarted;
    client.destroy();

    const settledSnap = await settledPromise;
    unsubscribe();
    assert.equal(firstAborted, true);
    assert.equal(settledSnap.activePrompt?.phase, "cancelled");

    // Subsequent ceremony must succeed and not be blocked by human_presence_required.
    const nextRes = await sendLine(
      conn.socketPath,
      `${JSON.stringify(sampleAssertWireRequest("req-after-drop", conn.authToken))}\n`,
    );
    assert.equal(nextRes.status, "ok");

    await server.dispose();
  });

  it("derives a short owner-only /tmp socket path when runtimeDir exceeds SUN_LEN bounds and rejects long explicit socketPath", async (t) => {
    const dir = makeTempDir();
    // With XDG_RUNTIME_DIR set the socket goes straight into that folder, which is the person's own: never use it here,
    // and never remove a folder this test did not make.
    const runtimeDirBefore = process.env["XDG_RUNTIME_DIR"];
    delete process.env["XDG_RUNTIME_DIR"];
    t.after(() => {
      if (runtimeDirBefore !== undefined) process.env["XDG_RUNTIME_DIR"] = runtimeDirBefore;
    });
    const longRuntimeDir = join(dir, "a".repeat(50), "b".repeat(50));
    const server = new PasskeyBridgeServer({
      executor: makeReadyExecutor(async () => {
        throw new Error("not used");
      }),
      runtimeDir: longRuntimeDir,
    });
    const conn = await server.start();
    assert.ok(conn !== null);
    assert.ok(
      Buffer.byteLength(conn.socketPath, "utf8") <= MAX_UNIX_SOCKET_PATH_BYTES,
      `socket path too long: ${conn.socketPath}`,
    );
    const fallbackDir = dirname(conn.socketPath);
    assert.match(basename(fallbackDir), /^g2pk-/u);
    tempDirs.push(fallbackDir);
    assert.equal(statSync(fallbackDir).mode & 0o777, 0o700);
    assert.equal(statSync(conn.socketPath).mode & 0o777, 0o600);
    await server.dispose();

    const tooLongSocket = `/tmp/${"x".repeat(MAX_UNIX_SOCKET_PATH_BYTES)}.sock`;
    assert.throws(
      () =>
        new PasskeyBridgeServer({
          executor: makeReadyExecutor(async () => {
            throw new Error("not used");
          }),
          socketPath: tooLongSocket,
        }),
      /exceeds 96 bytes/,
    );
  });
});
