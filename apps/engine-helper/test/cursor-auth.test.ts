import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import type { SdkCredentialStore } from "@cursor/sdk";

import {
  FileCursorCredentialStore,
  InMemoryCursorCredentialStore,
  readValidStoredCursorCredentials,
} from "../src/engines/cursor/credentialStore.ts";
import {
  CursorKeychainReadError,
  CursorKeychainTimeoutError,
  createCursorKeychain,
  readSecurityCliKeychain,
} from "../src/engines/cursor/keychain.ts";
import {
  CursorAuthController,
  loginFailureDetail,
  verifyCursorApiKey,
} from "../src/engines/cursor/auth.ts";
import {
  InvalidCursorBackendUrlError,
  cursorVerificationUrl,
  validateCursorBackendUrl,
} from "../src/engines/cursor/backend.ts";
import { CursorCatalogError, fetchCursorCatalog } from "../src/engines/cursor/catalog.ts";

const entry = fileURLToPath(new URL("../src/main.ts", import.meta.url));
const fake = fileURLToPath(new URL("./fakes/cursor-sdk.ts", import.meta.url));

function spawnHelper(env: Record<string, string> = {}) {
  const mergedEnv: NodeJS.ProcessEnv = {
    PATH: process.env.PATH,
    HOME: "/nonexistent",
    GOAT2_ENGINE_HELPER_SDK_CURSOR: fake,
    ...env,
  };
  delete mergedEnv.CURSOR_API_KEY;
  if (Object.hasOwn(env, "CURSOR_API_KEY")) mergedEnv.CURSOR_API_KEY = env.CURSOR_API_KEY;
  const child = spawn(process.execPath, [entry], {
    env: mergedEnv,
    stdio: ["pipe", "pipe", "pipe"],
  });
  const lines: any[] = [];
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr += String(chunk);
  });
  const waiters: Array<() => void> = [];
  createInterface({ input: child.stdout }).on("line", (line) => {
    lines.push(JSON.parse(line));
    for (const wake of waiters.splice(0)) wake();
  });
  const waitFor = async (predicate: (line: any) => boolean, timeoutMs = 10_000) => {
    for (;;) {
      const found = lines.find(predicate);
      if (found) return found;
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(
          () => reject(new Error(`timeout waiting for frame: ${JSON.stringify(lines)}`)),
          timeoutMs,
        );
        waiters.push(() => {
          clearTimeout(timer);
          resolve();
        });
      });
    }
  };
  let next = 0;
  const request = async (method: string, params: unknown) => {
    const id = ++next;
    child.stdin.write(JSON.stringify({ id, method, params }) + "\n");
    return waitFor((line) => line.id === id);
  };
  return { child, lines, waitFor, request, stderr: () => stderr };
}

async function startMockCursorServer(options: {
  expectedTokens?: ReadonlyArray<string>;
  meStatus?: number;
  modelsStatus?: number;
  errorBody?: unknown;
} = {}) {
  const requests: Array<{ url: string; authorization: string | undefined }> = [];
  const server = createServer((req, res) => {
    const url = req.url ?? "";
    const authorization = req.headers.authorization;
    requests.push({ url, authorization });
    res.setHeader("content-type", "application/json");
    if (options.expectedTokens && !options.expectedTokens.some((t) => authorization === `Bearer ${t}`)) {
      res.statusCode = 401;
      res.end(JSON.stringify({ error: { code: "unauthorized", message: "invalid token" } }));
      return;
    }
    if (url === "/v1/me") {
      res.statusCode = options.meStatus ?? 200;
      res.end(
        JSON.stringify(
          res.statusCode >= 200 && res.statusCode < 300
            ? { apiKeyName: "GOAT - Cursor", createdAt: "2026-11-30T00:00:00Z", userEmail: "user@example.com" }
            : (options.errorBody ?? { error: { code: "forbidden" } }),
        ),
      );
      return;
    }
    if (url === "/v1/models") {
      res.statusCode = options.modelsStatus ?? 200;
      res.end(
        JSON.stringify(
          res.statusCode >= 200 && res.statusCode < 300
            ? { items: [{ id: "claude-4.5-sonnet", displayName: "Claude 4.5 Sonnet" }] }
            : (options.errorBody ?? { error: { code: "server_error" } }),
        ),
      );
      return;
    }
    res.statusCode = 404;
    res.end();
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const baseUrl = `http://127.0.0.1:${address.port}`;
  const close = async () => {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  };
  return { baseUrl, requests, close };
}

test("Cursor auth.methods advertises browser sign-in method", async () => {
  const h = spawnHelper();
  try {
    const reply = await h.request("auth.methods", {
      protocol: 1,
      engine: "cursor",
      instanceId: "cursor",
      credentialPath: null,
      launch: null,
    });
    assert.deepEqual(reply.result, {
      methods: [
        {
          id: "browser",
          name: "Sign in with Cursor",
          description: null,
          type: "agent",
        },
      ],
    });
    await h.request("shutdown", {});
  } finally {
    h.child.kill();
  }
});

test("Cursor auth.start emits browser URL, saves 0600 credential, probe returns authenticated + models, and auth.logout clears it", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-cursor-auth-"));
  const credentialPath = join(dir, "provider-auth", "cursor", "cursor.json");
  const secretKey = "key-oauth-super-secret-value-123";
  const server = await startMockCursorServer({ expectedTokens: [secretKey] });
  try {
    // 1. Browser OAuth login flow
    const authHelper = spawnHelper({
      CURSOR_BACKEND_URL: server.baseUrl,
      GOAT_TEST_AUTH_KEY: secretKey,
      GOAT_TEST_AUTH_EMAIL: "oauth-user@example.com",
      GOAT_TEST_AUTH_URL: "https://cursor.com/loginDeepControl?challenge=abc123",
    });
    try {
      const started = await authHelper.request("auth.start", {
        protocol: 1,
        engine: "cursor",
        instanceId: "cursor",
        credentialPath,
        launch: null,
        methodId: "browser",
        flowId: "flow-1",
      });
      assert.equal(started.result.phase, "starting");
      assert.equal(started.result.flowId, "flow-1");
      assert.equal(started.result.credentialOwner, "t3");

      const waiting = await authHelper.waitFor(
        (l) => l.event?.type === "auth_state" && l.event.state.phase === "waiting",
      );
      assert.equal(
        waiting.event.state.authorizationUrl,
        "https://cursor.com/loginDeepControl?challenge=abc123",
      );
      assert.deepEqual(waiting.event.state.interaction, {
        type: "browser",
        id: "flow-1",
        url: "https://cursor.com/loginDeepControl?challenge=abc123",
        requiresConsent: false,
      });

      const verifying = await authHelper.waitFor(
        (l) => l.event?.type === "auth_state" && l.event.state.phase === "verifying",
      );
      assert.equal(verifying.event.state.authorizationUrl, null);

      const succeeded = await authHelper.waitFor(
        (l) => l.event?.type === "auth_state" && l.event.state.phase === "succeeded",
      );
      assert.equal(succeeded.event.state.message, "Signed in with Cursor.");

      // Verify no secret leaked into any frame or stderr
      assert.ok(!JSON.stringify(authHelper.lines).includes(secretKey));
      assert.ok(!authHelper.stderr().includes(secretKey));
      await authHelper.request("shutdown", {});
    } finally {
      authHelper.child.kill();
    }

    // Verify file exists with owner-only 0600 permissions
    const raw = await readFile(credentialPath, "utf8");
    assert.equal(JSON.parse(raw).apiKey, secretKey);
    if (process.platform !== "win32") {
      const mode = (await stat(credentialPath)).mode & 0o777;
      assert.equal(mode, 0o600);
    }

    // 2. Subsequent probe uses stored OAuth credential and discovers /v1/models
    const probeHelper = spawnHelper({ CURSOR_BACKEND_URL: server.baseUrl });
    try {
      const probe = await probeHelper.request("probe", {
        protocol: 1,
        engine: "cursor",
        cwd: null,
        instanceId: "cursor",
        credentialPath,
        launch: null,
      });
      assert.equal(probe.result.status, "ready");
      assert.equal(probe.result.auth.status, "authenticated");
      assert.equal(probe.result.auth.type, "browser");
      assert.equal(probe.result.auth.canLogout, true);
      assert.equal(probe.result.auth.email, "user@example.com");
      assert.equal(probe.result.models.length, 1);
      assert.equal(probe.result.models[0].slug, "claude-4.5-sonnet");
      assert.ok(!JSON.stringify(probeHelper.lines).includes(secretKey));
      await probeHelper.request("shutdown", {});
    } finally {
      probeHelper.child.kill();
    }

    // 3. Session initialize also resolves stored OAuth credential
    const sessionHelper = spawnHelper({
      CURSOR_BACKEND_URL: server.baseUrl,
      GOAT_TEST_EXPECT_KEY: secretKey,
    });
    try {
      const init = await sessionHelper.request("initialize", {
        protocol: 1,
        engine: "cursor",
        threadId: "t-oauth",
        cwd: dir,
        resume: null,
        modelSelection: { instanceId: "cursor", model: "claude-4.5-sonnet" },
        runtimeMode: "full-access",
        mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "fake-mcp" },
        instructions: null,
        launch: null,
        instanceId: "cursor",
        credentialPath,
      });
      assert.equal(init.result.engineRef, "cursor-new");
      assert.ok(!JSON.stringify(sessionHelper.lines).includes(secretKey));
      await sessionHelper.request("shutdown", {});
    } finally {
      sessionHelper.child.kill();
    }

    // 4. Logout clears the stored credential and subsequent probe is unauthenticated
    const logoutHelper = spawnHelper({ CURSOR_BACKEND_URL: server.baseUrl });
    try {
      const out = await logoutHelper.request("auth.logout", {
        protocol: 1,
        engine: "cursor",
        instanceId: "cursor",
        credentialPath,
        launch: null,
      });
      assert.equal(out.result.phase, "idle");
      assert.equal(out.result.message, "Signed out of Cursor.");

      const afterLogout = await logoutHelper.request("probe", {
        protocol: 1,
        engine: "cursor",
        cwd: null,
        instanceId: "cursor",
        credentialPath,
        launch: null,
      });
      assert.equal(afterLogout.result.status, "error");
      assert.equal(afterLogout.result.auth.status, "unauthenticated");
      assert.deepEqual(afterLogout.result.models, []);
      await logoutHelper.request("shutdown", {});
    } finally {
      logoutHelper.child.kill();
    }
  } finally {
    await server.close();
    await rm(dir, { recursive: true, force: true });
  }
});

test("Cursor auth.cancel aborts login and prevents late credential writes", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-cursor-cancel-auth-"));
  const credentialPath = join(dir, "cursor.json");
  const server = await startMockCursorServer();
  try {
    const h = spawnHelper({
      CURSOR_BACKEND_URL: server.baseUrl,
      GOAT_TEST_AUTH_MODE: "late-after-cancel",
      GOAT_TEST_AUTH_KEY: "late-secret-key",
    });
    try {
      const started = await h.request("auth.start", {
        protocol: 1,
        engine: "cursor",
        instanceId: "cursor",
        credentialPath,
        launch: null,
        methodId: "browser",
        flowId: "flow-cancel",
      });
      assert.equal(started.result.phase, "starting");
      await h.waitFor((l) => l.event?.type === "auth_state" && l.event.state.phase === "waiting");

      const cancelled = await h.request("auth.cancel", {
        protocol: 1,
        engine: "cursor",
        instanceId: "cursor",
        credentialPath,
        launch: null,
        flowId: "flow-cancel",
      });
      assert.equal(cancelled.result.phase, "cancelled");
      assert.equal(cancelled.result.message, "Cursor sign-in was cancelled.");

      // Even if the fake SDK wrote to its pending store after abort, persistent store stays empty.
      const store = new FileCursorCredentialStore(credentialPath);
      assert.equal(await store.load(), undefined);
      assert.ok(!JSON.stringify(h.lines).includes("late-secret-key"));
      await h.request("shutdown", {});
    } finally {
      h.child.kill();
    }
  } finally {
    await server.close();
    await rm(dir, { recursive: true, force: true });
  }
});

test("Cursor probe resolves keys in strict priority order: CURSOR_API_KEY -> stored OAuth -> Keychain fallback", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-cursor-priority-"));
  const credentialPath = join(dir, "cursor.json");
  const envKey = "env-key-secret-111";
  const storedKey = "stored-oauth-secret-222";
  const keychainKey = "keychain-token-secret-333";
  const server = await startMockCursorServer({
    expectedTokens: [envKey, storedKey, keychainKey],
  });
  try {
    const store = new FileCursorCredentialStore(credentialPath);
    await store.save({
      version: 1,
      backendUrl: server.baseUrl,
      apiKey: storedKey,
      createdAtMs: Date.now(),
      apiKeyExpiresAtMs: Date.now() + 60_000,
      email: "stored@example.com",
    });

    // 1. All three present -> CURSOR_API_KEY env wins
    const h1 = spawnHelper({
      CURSOR_BACKEND_URL: server.baseUrl,
      CURSOR_API_KEY: envKey,
      GOAT_TEST_KEYCHAIN_TOKEN: keychainKey,
    });
    try {
      const p1 = await h1.request("probe", {
        protocol: 1,
        engine: "cursor",
        cwd: null,
        instanceId: "cursor",
        credentialPath,
        launch: null,
      });
      assert.equal(p1.result.status, "ready");
      assert.equal(p1.result.auth.type, "api-key");
      assert.equal(p1.result.auth.canLogout, false);
      assert.equal(server.requests.at(-1)?.authorization, `Bearer ${envKey}`);
      // Browser login and logout are refused while CURSOR_API_KEY overrides them
      const loginErr = await h1.request("auth.start", {
        protocol: 1,
        engine: "cursor",
        instanceId: "cursor",
        credentialPath,
        launch: null,
        flowId: "flow-env",
      });
      assert.equal(loginErr.error?.code, "bad_request");
      assert.match(loginErr.error.message, /CURSOR_API_KEY/);
      const logoutErr = await h1.request("auth.logout", {
        protocol: 1,
        engine: "cursor",
        instanceId: "cursor",
        credentialPath,
        launch: null,
      });
      assert.equal(logoutErr.error?.code, "bad_request");
      assert.match(logoutErr.error.message, /CURSOR_API_KEY/);
      assert.ok(!JSON.stringify(h1.lines).includes(envKey));
      await h1.request("shutdown", {});
    } finally {
      h1.child.kill();
    }

    // 2. Stored OAuth + Keychain (no env key) -> stored OAuth wins
    const h2 = spawnHelper({
      CURSOR_BACKEND_URL: server.baseUrl,
      GOAT_TEST_KEYCHAIN_TOKEN: keychainKey,
    });
    try {
      const p2 = await h2.request("probe", {
        protocol: 1,
        engine: "cursor",
        cwd: null,
        instanceId: "cursor",
        credentialPath,
        launch: null,
      });
      assert.equal(p2.result.status, "ready");
      assert.equal(p2.result.auth.type, "browser");
      assert.equal(p2.result.auth.canLogout, true);
      assert.equal(server.requests.at(-1)?.authorization, `Bearer ${storedKey}`);
      assert.ok(!JSON.stringify(h2.lines).includes(storedKey));
      assert.ok(!JSON.stringify(h2.lines).includes(keychainKey));
      await h2.request("shutdown", {});
    } finally {
      h2.child.kill();
    }

    // 3. Keychain only (no env key, no stored credential) -> Keychain fallback succeeds
    await store.clear();
    const h3 = spawnHelper({
      CURSOR_BACKEND_URL: server.baseUrl,
      GOAT_TEST_KEYCHAIN_TOKEN: keychainKey,
    });
    try {
      const p3 = await h3.request("probe", {
        protocol: 1,
        engine: "cursor",
        cwd: null,
        instanceId: "cursor",
        credentialPath,
        launch: null,
      });
      assert.equal(p3.result.status, "ready");
      assert.equal(p3.result.auth.status, "authenticated");
      assert.equal(p3.result.auth.type, "keychain");
      assert.equal(p3.result.auth.canLogout, false);
      assert.equal(p3.result.models[0].slug, "claude-4.5-sonnet");
      assert.equal(server.requests.at(-1)?.authorization, `Bearer ${keychainKey}`);
      assert.ok(!JSON.stringify(h3.lines).includes(keychainKey));
      await h3.request("shutdown", {});
    } finally {
      h3.child.kill();
    }

    // 4. Keychain is NEVER sent to an instance-specific custom backend (credentialScope rule)
    const beforeCalls = server.requests.length;
    const h4 = spawnHelper({
      CURSOR_BACKEND_URL: "https://api2.cursor.sh",
      GOAT_TEST_KEYCHAIN_TOKEN: keychainKey,
    });
    try {
      const p4 = await h4.request("probe", {
        protocol: 1,
        engine: "cursor",
        cwd: null,
        instanceId: "cursor-custom",
        credentialPath,
        launch: { env: { CURSOR_BACKEND_URL: server.baseUrl } },
      });
      assert.equal(p4.result.auth.status, "unauthenticated");
      assert.equal(server.requests.length, beforeCalls);
      assert.ok(!JSON.stringify(h4.lines).includes(keychainKey));
      await h4.request("shutdown", {});
    } finally {
      h4.child.kill();
    }
  } finally {
    await server.close();
    await rm(dir, { recursive: true, force: true });
  }
});

test("Cursor auth failures and keychain errors never leak secrets into logs or states", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-cursor-redact-"));
  const credentialPath = join(dir, "cursor.json");
  const secretToken = "sk-cursor-ULTRA-SECRET-987654";
  try {
    for (const [mode, expectedPattern] of [
      ["fail-secret", /failed or timed out/i],
      ["fail-api-key-restricted", /restrict API keys/i],
      ["fail-generic-secret", /Cursor sign-in failed/i],
    ] as const) {
      const h = spawnHelper({
        GOAT_TEST_AUTH_MODE: mode,
        GOAT_TEST_AUTH_KEY: secretToken,
      });
      try {
        await h.request("auth.start", {
          protocol: 1,
          engine: "cursor",
          instanceId: "cursor",
          credentialPath,
          launch: null,
          flowId: `flow-${mode}`,
        });
        const failed = await h.waitFor(
          (l) => l.event?.type === "auth_state" && l.event.state.phase === "failed",
        );
        assert.match(failed.event.state.message, expectedPattern);
        assert.ok(!JSON.stringify(h.lines).includes(secretToken));
        assert.ok(!h.stderr().includes(secretToken));
        await h.request("shutdown", {});
      } finally {
        h.child.kill();
      }
    }

    // Keychain read failure also never leaks error text or tokens
    const hKeychain = spawnHelper({
      GOAT_TEST_KEYCHAIN_ERROR: secretToken,
    });
    try {
      const p = await hKeychain.request("probe", {
        protocol: 1,
        engine: "cursor",
        cwd: null,
        instanceId: "cursor",
        credentialPath,
        launch: null,
      });
      assert.equal(p.result.auth.status, "unauthenticated");
      assert.ok(!JSON.stringify(hKeychain.lines).includes(secretToken));
      assert.ok(!hKeychain.stderr().includes(secretToken));
      await hKeychain.request("shutdown", {});
    } finally {
      hKeychain.child.kill();
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("Cursor credential store enforces backend pairing and expiration", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-cursor-store-"));
  const filePath = join(dir, "cursor.json");
  try {
    const store = new FileCursorCredentialStore(filePath);
    await store.save({
      version: 1,
      backendUrl: "https://api2.cursor.sh/",
      apiKey: "prod-key",
      createdAtMs: 1_000,
      apiKeyExpiresAtMs: 5_000,
      email: "a@b.com",
    });

    // Matches production (default unset backend) while unexpired
    assert.equal(
      (await readValidStoredCursorCredentials(store, undefined, 4_000))?.apiKey,
      "prod-key",
    );
    // Rejects mismatched backend
    assert.equal(
      await readValidStoredCursorCredentials(store, "https://staging.cursor.example", 4_000),
      undefined,
    );
    // Rejects expired credential
    assert.equal(
      await readValidStoredCursorCredentials(store, undefined, 5_000),
      undefined,
    );
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("CursorKeychain caches reads, deduplicates concurrent reads and times out cleanly", async () => {
  let calls = 0;
  let nowMs = 1_000;
  let release!: (token: string | null) => void;
  const kc = createCursorKeychain({
    read: () => {
      calls++;
      return new Promise<string | null>((resolve) => {
        release = resolve;
      });
    },
    timeoutMs: 50,
    cacheMs: 60_000,
    now: () => nowMs,
  });

  // Two overlapping callers share a single read; both time out while read stays in-flight
  const p1 = kc.accessToken();
  const p2 = kc.accessToken();
  assert.equal(calls, 1);
  await Promise.all([
    assert.rejects(p1, CursorKeychainTimeoutError),
    assert.rejects(p2, CursorKeychainTimeoutError),
  ]);

  // Reusing the same still-pending read succeeds when it resolves
  const p3 = kc.accessToken();
  assert.equal(calls, 1);
  release("kc-token");
  assert.equal(await p3, "kc-token");

  // Cached hit does not invoke read again
  assert.equal(await kc.accessToken(), "kc-token");
  assert.equal(calls, 1);

  // Expired cache triggers a new read
  nowMs += 61_000;
  const p4 = kc.accessToken();
  assert.equal(calls, 2);
  release("kc-token-2");
  assert.equal(await p4, "kc-token-2");

  // Errors wrap into CursorKeychainReadError without leaking message text
  const failing = createCursorKeychain({
    read: async () => {
      throw new Error("raw-secret-leak");
    },
  });
  await assert.rejects(failing.accessToken(), (error: unknown) => {
    assert.ok(error instanceof CursorKeychainReadError);
    assert.ok(!error.message.includes("raw-secret-leak"));
    return true;
  });

  // loginFailureDetail never leaks raw text
  assert.ok(
    !loginFailureDetail(Object.assign(new Error("Login failed or timed out: sk-SECRET"), { name: "CursorSdkError" }))
      .includes("sk-SECRET"),
  );
});

test("Cursor probe handles enterprise 403 /v1/me gracefully while returning /v1/models", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-cursor-403-"));
  const credentialPath = join(dir, "cursor.json");
  const server = await startMockCursorServer({
    expectedTokens: ["enterprise-key"],
    meStatus: 403,
    errorBody: { error: { code: "forbidden" } },
  });
  try {
    const h = spawnHelper({
      CURSOR_BACKEND_URL: server.baseUrl,
      CURSOR_API_KEY: "enterprise-key",
    });
    try {
      const p = await h.request("probe", {
        protocol: 1,
        engine: "cursor",
        cwd: null,
        instanceId: "cursor",
        credentialPath,
        launch: null,
      });
      assert.equal(p.result.status, "ready");
      assert.equal(p.result.auth.status, "authenticated");
      assert.equal(p.result.models[0].slug, "claude-4.5-sonnet");
      await h.request("shutdown", {});
    } finally {
      h.child.kill();
    }
  } finally {
    await server.close();
    await rm(dir, { recursive: true, force: true });
  }
});

test("CURSOR_BACKEND_URL validation rejects non-https/non-loopback, credentials, queries and fragments", async () => {
  assert.equal(validateCursorBackendUrl(undefined), "https://api2.cursor.sh");
  assert.equal(validateCursorBackendUrl("https://api2.cursor.sh/"), "https://api2.cursor.sh");
  assert.equal(cursorVerificationUrl(undefined), "https://api.cursor.com");
  assert.equal(cursorVerificationUrl("https://API2.CURSOR.SH:443/"), "https://api.cursor.com");
  assert.equal(cursorVerificationUrl("https://enterprise.cursor.example/api/"), "https://enterprise.cursor.example/api");
  assert.equal(cursorVerificationUrl("http://127.0.0.1:8080/"), "http://127.0.0.1:8080");
  assert.equal(cursorVerificationUrl("http://localhost:3000"), "http://localhost:3000");
  assert.equal(cursorVerificationUrl("http://[::1]:4000/"), "http://[::1]:4000");

  for (const bad of [
    "data:application/json,%7B%7D",
    "file:///etc/passwd",
    "http://evil.example",
    "http://192.168.1.10:8080",
    "https://user:pass@api2.cursor.sh",
    "https://user@api2.cursor.sh",
    "https://api2.cursor.sh?redirect=evil",
    "https://api2.cursor.sh#frag",
    "not a url",
  ]) {
    assert.throws(() => validateCursorBackendUrl(bad), InvalidCursorBackendUrlError, bad);
    assert.throws(() => cursorVerificationUrl(bad), InvalidCursorBackendUrlError, bad);
  }

  // catalog.ts and auth.ts wrap cursorVerificationUrl errors safely
  await assert.rejects(
    fetchCursorCatalog("sk-secret-value", "data:application/json,{}"),
    (error: unknown) => {
      assert.ok(error instanceof CursorCatalogError);
      assert.ok(!error.message.includes("sk-secret-value"));
      return true;
    },
  );
  await assert.rejects(
    verifyCursorApiKey("sk-secret-value", "http://evil.example", () => "http://evil.example"),
    (error: unknown) => {
      assert.ok(error instanceof Error);
      assert.match(error.message, /Could not verify/);
      assert.ok(!error.message.includes("sk-secret-value"));
      return true;
    },
  );
});

test("readSecurityCliKeychain passes timeout + SIGTERM and maps killed child to CursorKeychainTimeoutError", async () => {
  let capturedOptions: { timeout: number; killSignal: NodeJS.Signals } | undefined;
  await assert.rejects(
    readSecurityCliKeychain(1234, (_file, _args, options, cb) => {
      capturedOptions = { timeout: options.timeout, killSignal: options.killSignal };
      cb(Object.assign(new Error("killed"), { killed: true, signal: "SIGTERM" }), "");
    }),
    CursorKeychainTimeoutError,
  );
  assert.deepEqual(capturedOptions, { timeout: 1234, killSignal: "SIGTERM" });

  // Exit code 44 (not found) resolves null
  const missing = await readSecurityCliKeychain(500, (_file, _args, _options, cb) => {
    cb(Object.assign(new Error("not found"), { code: 44 }), "");
  });
  assert.equal(missing, null);

  // Unexpected failure wraps into CursorKeychainReadError without raw stderr
  await assert.rejects(
    readSecurityCliKeychain(500, (_file, _args, _options, cb) => {
      cb(new Error("secret-stderr-text"), "");
    }),
    (error: unknown) => {
      assert.ok(error instanceof CursorKeychainReadError);
      assert.ok(!error.message.includes("secret-stderr-text"));
      return true;
    },
  );
});

type StoredCredentials = NonNullable<Awaited<ReturnType<SdkCredentialStore["load"]>>>;

test("CursorAuthController.cancel awaits an in-flight persistentStore.save and rolls it back before resolving", async () => {
  const server = await startMockCursorServer({ expectedTokens: ["in-flight-secret"] });
  try {
    let saveStarted!: () => void;
    const saveStartedPromise = new Promise<void>((resolve) => {
      saveStarted = resolve;
    });
    let releaseSave!: () => void;
    const saveGate = new Promise<void>((resolve) => {
      releaseSave = resolve;
    });

    let stored: StoredCredentials | undefined;
    let clearCalls = 0;
    const fakePersistentStore: SdkCredentialStore = {
      async load() {
        return stored;
      },
      async save(creds) {
        saveStarted();
        await saveGate;
        stored = creds;
      },
      async clear() {
        clearCalls++;
        stored = undefined;
      },
    };

    const events: unknown[] = [];
    const controller = new CursorAuthController();
    controller.start(
      {
        protocol: 1,
        engine: "cursor",
        instanceId: "cursor",
        credentialPath: "/tmp/unused-gated-store.json",
        launch: null,
        flowId: "flow-inflight-save",
      },
      {
        emit: (event) => events.push(event),
        log: () => {},
        fail: () => {},
        now: () => new Date().toISOString(),
      },
      {
        login: async (options) => {
          options.onLoginUrl?.("https://cursor.com/login?c=1");
          await options.store?.save({
            version: 1,
            backendUrl: server.baseUrl,
            apiKey: "in-flight-secret",
            createdAtMs: Date.now(),
          });
          return { apiKey: "in-flight-secret", apiKeyExpiresAtMs: Date.now() + 60_000 };
        },
        makePendingStore: () => new InMemoryCursorCredentialStore(),
        makePersistentStore: () => fakePersistentStore,
        currentBackendUrl: () => server.baseUrl,
        usesApiKey: () => false,
      },
    );

    // Wait until persistentStore.save is actively in flight
    await saveStartedPromise;

    let cancelResolved = false;
    const cancelPromise = controller
      .cancel({
        protocol: 1,
        engine: "cursor",
        instanceId: "cursor",
        credentialPath: "/tmp/unused-gated-store.json",
        launch: null,
        flowId: "flow-inflight-save",
      })
      .then((state) => {
        cancelResolved = true;
        return state;
      });

    // Give microtasks a chance: cancel MUST still be waiting on the in-flight save
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.equal(cancelResolved, false);

    // Release the save; cancel must await it, run clear(), and only then resolve cancelled
    releaseSave();
    const cancelled = await cancelPromise;
    assert.equal(cancelled.phase, "cancelled");
    assert.equal(stored, undefined);
    assert.ok(clearCalls >= 1);
  } finally {
    await server.close();
  }
});

test("FileCursorCredentialStore.save catches mkdir failures with a safe fixed error", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-cursor-mkdir-fail-"));
  try {
    // Create a regular file where a parent directory would need to be created
    const blockingFile = join(dir, "not-a-dir");
    const { writeFile } = await import("node:fs/promises");
    await writeFile(blockingFile, "x");
    const store = new FileCursorCredentialStore(join(blockingFile, "nested", "cursor.json"));
    await assert.rejects(
      store.save({
        version: 1,
        backendUrl: "https://api2.cursor.sh",
        apiKey: "secret-key",
        createdAtMs: Date.now(),
      }),
      (error: unknown) => {
        assert.ok(error instanceof Error);
        assert.equal(error.message, "Could not save the Cursor sign-in. Try again.");
        assert.ok(!error.message.includes(blockingFile));
        assert.ok(!error.message.includes("secret-key"));
        return true;
      },
    );
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("CursorKeychain applies cooldown after a timed-out read settles instead of piling up prompts (keychain-locked-headless)", async () => {
  let calls = 0;
  let nowMs = 10_000;
  let failWithTimeout = true;
  const kc = createCursorKeychain({
    read: async () => {
      calls++;
      if (failWithTimeout) throw new CursorKeychainTimeoutError();
      return "recovered-token";
    },
    timeoutMs: 50,
    timeoutCooldownMs: 60_000,
    now: () => nowMs,
  });

  await assert.rejects(kc.accessToken(), CursorKeychainTimeoutError);
  assert.equal(calls, 1);

  // During cooldown, repeated unattended calls fail fast without re-invoking Keychain.
  nowMs += 1_000;
  await assert.rejects(kc.accessToken(), CursorKeychainTimeoutError);
  assert.equal(calls, 1, "must not re-invoke Keychain during timeout cooldown");

  // clearCache() resets cooldown immediately (explicit user retry).
  failWithTimeout = false;
  kc.clearCache();
  assert.equal(await kc.accessToken(), "recovered-token");
  assert.equal(calls, 2);

  // Cooldown also expires once timeoutCooldownMs elapses.
  kc.clearCache();
  failWithTimeout = true;
  await assert.rejects(kc.accessToken(), CursorKeychainTimeoutError);
  assert.equal(calls, 3);
  nowMs += 60_001;
  failWithTimeout = false;
  assert.equal(await kc.accessToken(), "recovered-token");
  assert.equal(calls, 4);
});
