// Unit tests for BrowserSession.ts: multi-profile & incognito partitions (S2-11), cookie/cache clearing,
// and fail-closed local self-signed HTTPS certificate-error overrides (S2-14).
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  CERTIFICATE_APPROVALS_FILE,
  CLEARABLE_STORAGE_TYPES,
  createBrowserSessionManager,
  DEFAULT_BROWSER_PROFILE_ID,
  encodeScopeForDigest,
  GOAT2_BROWSER_EPHEMERAL_PARTITION_PREFIX,
  GOAT2_BROWSER_PROFILE_PARTITION_PREFIX,
  INCOGNITO_BROWSER_PROFILE_ID,
  isBrowserPartition,
  isLocalDevCertHost,
  OVERRIDABLE_CERTIFICATE_ERRORS,
  resolvePartitionScope,
  certificateOrigin,
  type BrowserCertificateLike,
  type BrowserCertificateMessageBoxOptions,
  type BrowserCertificateNavigationEvent,
  type BrowserCertificateWebContents,
  type BrowserSessionLike,
  type ClearableStorageType,
} from "./BrowserSession.ts";
import { GOAT2_BROWSER_PARTITION } from "./previewContracts.ts";

interface FakeSession extends BrowserSessionLike {
  readonly partition: string;
  readonly clearedStorages: Array<ReadonlyArray<ClearableStorageType> | undefined>;
  clearCacheCalls: number;
  closeAllConnectionsCalls: number;
  failClearStorageWith?: Error;
}

const makeFakeSession = (partition: string, storagePath: string | null): FakeSession => {
  const fake: FakeSession = {
    partition,
    storagePath,
    clearedStorages: [],
    clearCacheCalls: 0,
    closeAllConnectionsCalls: 0,
    async clearStorageData(options) {
      fake.clearedStorages.push(options?.storages);
      if (fake.failClearStorageWith !== undefined) {
        throw fake.failClearStorageWith;
      }
    },
    async clearCache() {
      fake.clearCacheCalls += 1;
    },
    async closeAllConnections() {
      fake.closeAllConnectionsCalls += 1;
    },
  };
  return fake;
};

interface FakeWebContents extends BrowserCertificateWebContents<FakeSession> {
  destroy(): void;
  emitNavigation(event: BrowserCertificateNavigationEvent): void;
}

const makeFakeWebContents = (session: FakeSession): FakeWebContents => {
  let destroyed = false;
  const destroyedListeners = new Set<() => void>();
  const navListeners = new Set<(event: BrowserCertificateNavigationEvent) => void>();
  return {
    session,
    isDestroyed: () => destroyed,
    once(event, listener) {
      if (event === "destroyed") destroyedListeners.add(listener);
    },
    off(event, listener) {
      if (event === "destroyed") destroyedListeners.delete(listener as () => void);
      if (event === "did-start-navigation") {
        navListeners.delete(listener as (event: BrowserCertificateNavigationEvent) => void);
      }
    },
    on(event, listener) {
      if (event === "did-start-navigation") navListeners.add(listener);
    },
    destroy() {
      destroyed = true;
      for (const listener of [...destroyedListeners]) {
        destroyedListeners.delete(listener);
        listener();
      }
    },
    emitNavigation(event) {
      for (const listener of [...navListeners]) {
        listener(event);
      }
    },
  };
};

const sampleCert: BrowserCertificateLike = {
  fingerprint: "sha256/LOCALDEVCERT1234567890",
  subjectName: "localhost\nmultiline",
  issuerName: "Local Dev CA",
  validStart: 1_700_000_000,
  validExpiry: 1_800_000_000,
};

const enoent = (filePath: string): NodeJS.ErrnoException =>
  Object.assign(new Error(`ENOENT: ${filePath}`), { code: "ENOENT" });

const makeMemoryFs = (initial: Record<string, string> = {}) => {
  const files = new Map<string, string>(Object.entries(initial));
  const createdDirs: Array<string> = [];
  return {
    files,
    createdDirs,
    readFile: async (filePath: string) => {
      const value = files.get(filePath);
      if (value === undefined) throw enoent(filePath);
      return value;
    },
    writeFile: async (filePath: string, content: string) => {
      files.set(filePath, content);
    },
    removeFile: async (filePath: string) => {
      files.delete(filePath);
    },
    mkdir: async (dirPath: string) => {
      createdDirs.push(dirPath);
    },
  };
};

describe("BrowserSession partitions & host rules", () => {
  it("resolves default, named profile, and ephemeral incognito partitions deterministically", () => {
    assert.deepEqual(resolvePartitionScope("local"), {
      partition: GOAT2_BROWSER_PARTITION,
      persistent: true,
      incognito: false,
    });
    assert.deepEqual(resolvePartitionScope("local", ""), {
      partition: GOAT2_BROWSER_PARTITION,
      persistent: true,
      incognito: false,
    });
    assert.deepEqual(resolvePartitionScope("local", "   "), {
      partition: GOAT2_BROWSER_PARTITION,
      persistent: true,
      incognito: false,
    });
    assert.deepEqual(resolvePartitionScope("local", DEFAULT_BROWSER_PROFILE_ID), {
      partition: GOAT2_BROWSER_PARTITION,
      persistent: true,
      incognito: false,
    });

    const work = resolvePartitionScope("local", "work");
    const staging = resolvePartitionScope("local", "staging");
    const remoteWork = resolvePartitionScope("remote", "work");
    assert.equal(work.persistent, true);
    assert.equal(work.incognito, false);
    assert.ok(work.partition.startsWith(GOAT2_BROWSER_PROFILE_PARTITION_PREFIX));
    assert.ok(isBrowserPartition(work.partition));
    assert.notEqual(work.partition, staging.partition);
    assert.notEqual(work.partition, remoteWork.partition);

    const incFlag = resolvePartitionScope("local", undefined, true);
    const incProfile = resolvePartitionScope("local", INCOGNITO_BROWSER_PROFILE_ID);
    assert.equal(incFlag.persistent, false);
    assert.equal(incFlag.incognito, true);
    assert.ok(incFlag.partition.startsWith(GOAT2_BROWSER_EPHEMERAL_PARTITION_PREFIX));
    assert.ok(!incFlag.partition.startsWith("persist:"));
    assert.ok(isBrowserPartition(incFlag.partition));
    assert.deepEqual(incFlag, incProfile);

    const incNamed = resolvePartitionScope("local", "work", true);
    assert.equal(incNamed.persistent, false);
    assert.equal(incNamed.incognito, true);
    assert.notEqual(incNamed.partition, incFlag.partition);
    assert.ok(isBrowserPartition(incNamed.partition));
  });

  it("escapes backslashes and lone UTF-16 surrogates before hashing partition scopes", () => {
    const a = Buffer.from(encodeScopeForDigest("\ud800")).toString("utf8");
    const b = Buffer.from(encodeScopeForDigest("\ud801")).toString("utf8");
    const c = Buffer.from(encodeScopeForDigest("\ufffd")).toString("utf8");
    const d = Buffer.from(encodeScopeForDigest("\\ud800")).toString("utf8");
    assert.equal(a, "\\ud800");
    assert.equal(b, "\\ud801");
    assert.equal(d, "\\\\ud800");
    assert.notEqual(a, b);
    assert.notEqual(a, c);
    assert.notEqual(a, d);
    assert.notEqual(
      resolvePartitionScope("env", "\ud800").partition,
      resolvePartitionScope("env", "\ud801").partition,
    );
  });

  it("validates partitions fail-closed in isBrowserPartition", () => {
    assert.equal(isBrowserPartition(GOAT2_BROWSER_PARTITION), true);
    assert.equal(isBrowserPartition("persist:goat2-browser-profile-0123456789abcdef0123"), true);
    assert.equal(isBrowserPartition("goat2-browser-ephemeral-0123456789abcdef0123"), true);

    assert.equal(isBrowserPartition(""), false);
    assert.equal(isBrowserPartition("persist:default"), false);
    assert.equal(isBrowserPartition("persist:goat2-browser-profile-0123456789ABCDEF0123"), false);
    assert.equal(isBrowserPartition("persist:goat2-browser-profile-0123456789abcdef012"), false);
    assert.equal(isBrowserPartition("persist:goat2-browser-profile-0123456789abcdef01234"), false);
    assert.equal(isBrowserPartition("persist:goat2-browser-ephemeral-0123456789abcdef0123"), false);
    assert.equal(isBrowserPartition("goat2-browser-ephemeral-0123456789abcdef0123\n"), false);
    assert.equal(isBrowserPartition("persist:goat2-browser/../../escape"), false);
  });

  it("strictly restricts local dev certificate hosts to provable loopback and fails closed on *.test and external hosts", () => {
    for (const allowed of [
      "localhost",
      "LOCALHOST",
      "sub.localhost",
      "app.localhost",
      "api.v2.localhost",
      "127.0.0.1",
      "127.0.0.2",
      "127.42.0.1",
      "127.255.255.254",
      "[::1]",
      "::1",
    ]) {
      assert.equal(isLocalDevCertHost(allowed), true, `expected ${allowed} to be allowed`);
    }

    for (const denied of [
      "",
      "foo.test",
      "app.local.test",
      "myapp.test",
      "api.myapp.test",
      "My-App.TEST",
      "example.com",
      "google.com",
      "test",
      ".test",
      "evil.test.com",
      "127.0.0.1.evil.com",
      "localhost.evil.com",
      ".localhost",
      "a..localhost",
      "a..test",
      "127.0.0.256",
      "127.0.01.1",
      "127.00.0.1",
      "127.0.1",
      "127.0.0.1.5",
      "192.168.1.1",
      "10.0.0.1",
      "0.0.0.0",
      "myapp.local",
      "[::ffff:127.0.0.1]",
    ]) {
      assert.equal(isLocalDevCertHost(denied), false, `expected ${denied} to be rejected`);
    }

    assert.equal(certificateOrigin("https://localhost:3000/app"), "https://localhost:3000");
    assert.equal(certificateOrigin("https://sub.localhost:3000/app"), "https://sub.localhost:3000");
    assert.equal(certificateOrigin("wss://localhost:3000/ws"), "https://localhost:3000");
    assert.equal(certificateOrigin("https://127.0.0.1:8443/x"), "https://127.0.0.1:8443");
    assert.equal(certificateOrigin("https://127.42.0.1:8443/x"), "https://127.42.0.1:8443");
    assert.equal(certificateOrigin("https://[::1]:5173/"), "https://[::1]:5173");
    assert.equal(certificateOrigin("http://localhost:3000/"), null);
    assert.equal(certificateOrigin("https://foo.test:8443/x"), null);
    assert.equal(certificateOrigin("https://app.local.test:8443/x"), null);
    assert.equal(certificateOrigin("https://127.0.0.1.evil.com/"), null);
    assert.equal(certificateOrigin("https://example.com/"), null);
    assert.equal(certificateOrigin("https://[::ffff:127.0.0.1]/"), null);
    assert.equal(certificateOrigin("https://test/"), null);
  });
});

describe("BrowserSessionManager", () => {
  it("caches sessions and invokes onSessionCreated once even under concurrent getSession calls", async () => {
    const fs = makeMemoryFs();
    const created: Array<string> = [];
    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, partition.startsWith("persist:") ? `/data/${partition}` : null),
      showMessageBox: async () => ({ response: 1 }),
      showErrorBox: () => undefined,
      ...fs,
      onSessionCreated: (_session, partition) => {
        created.push(partition);
      },
    });

    const [s1, s2, s3] = await Promise.all([
      manager.getSession({ environmentId: "local", profileId: "work" }),
      manager.getSession({ environmentId: "local", profileId: "work" }),
      manager.getSession({ environmentId: "local", profileId: "work" }),
    ]);

    assert.equal(s1, s2);
    assert.equal(s2, s3);
    assert.equal(created.length, 1);
    assert.equal(manager.listPartitions().length, 1);
  });

  it("hands a session out only once its creation hooks are ready, and tries again after they failed", async () => {
    const attempts: PromiseWithResolvers<void>[] = [];
    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, null),
      showMessageBox: async () => ({ response: 1 }),
      showErrorBox: () => undefined,
      ...makeMemoryFs(),
      onSessionCreated: () => { const ready = Promise.withResolvers<void>(); attempts.push(ready); return { ready: ready.promise }; },
    });
    const until = async (count: number) => { while (attempts.length < count) await new Promise((resolve) => { setImmediate(resolve); }); };
    const failed = assert.rejects(manager.getSession({ environmentId: "local", profileId: "work" }), /not cleared/);
    await until(1);
    attempts[0]!.reject(new Error("not cleared"));
    await failed;
    assert.equal(manager.listPartitions().length, 0);
    const opened = manager.getSession({ environmentId: "local", profileId: "work" });
    await until(2);
    assert.equal(manager.listPartitions().length, 0, "a guest could attach before the session was ready");
    attempts[1]!.resolve();
    await opened;
    assert.equal(manager.listPartitions().length, 1);
  });

  for (const operation of ["clearCookies", "clearCache"] as const) {
    it(operation + " still clears open profiles when opening the default partition fails", async () => {
      const failure = new Error("default profile unavailable");
      let decisionsCleared = false;
      const manager = createBrowserSessionManager({
        fromPartition: (partition) => {
          if (partition === GOAT2_BROWSER_PARTITION) throw failure;
          return makeFakeSession(partition, "/data/" + partition);
        },
        onSessionCreated: () => ({ clearOriginDecisions: () => { decisionsCleared = true; } }),
        showMessageBox: async () => ({ response: 1 }),
        showErrorBox: () => undefined,
        ...makeMemoryFs(),
      });
      const work = await manager.getSession({ environmentId: "local", profileId: "work" });
      await assert.rejects(manager[operation](), (error) => error === failure);
      if (operation === "clearCookies") {
        assert.deepEqual(work.clearedStorages, [[...CLEARABLE_STORAGE_TYPES]]);
        assert.equal(decisionsCleared, true);
      } else {
        assert.equal(work.clearCacheCalls, 1);
      }
    });

    it(operation + " includes the unopened default profile only for a global clear", async () => {
      const created: string[] = [];
      const manager = createBrowserSessionManager({
        fromPartition: (partition) => makeFakeSession(partition, "/data/" + partition),
        onSessionCreated: (_session, partition) => { created.push(partition); },
        showMessageBox: async () => ({ response: 1 }),
        showErrorBox: () => undefined,
        ...makeMemoryFs(),
      });
      const work = await manager.getSession({ environmentId: "local", profileId: "work" });
      await manager[operation]([work.partition]);
      assert.deepEqual(created, [work.partition]);
      await manager[operation]();
      const session = await manager.getSession({ environmentId: "local" });
      assert.deepEqual(created, [work.partition, session.partition]);
      const clears = (target: FakeSession) =>
        operation === "clearCookies" ? target.clearedStorages.length : target.clearCacheCalls;
      assert.equal(clears(session), 1);
      assert.equal(clears(work), 2);
    });
  }

  it("clears cookies, permission decisions, cert approvals, and cache for selected or all partitions", async () => {
    const fs = makeMemoryFs();
    const clearedDecisions: Array<string> = [];
    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, `/data/${partition}`),
      showMessageBox: async () => ({ response: 0 }),
      showErrorBox: () => undefined,
      ...fs,
      onSessionCreated: (_session, partition) => ({
        clearOriginDecisions: () => {
          clearedDecisions.push(partition);
        },
      }),
    });

    const defaultSession = await manager.getSession({ environmentId: "local" });
    const workSession = await manager.getSession({ environmentId: "local", profileId: "work" });

    // Approve a cert on defaultSession so revocation must delete disk file and closeAllConnections.
    const contents = makeFakeWebContents(defaultSession);
    const trusted = await new Promise<boolean>((resolve) => {
      manager.handleCertificateError(
        { preventDefault: () => undefined },
        contents,
        "https://localhost:3000/app",
        "net::ERR_CERT_AUTHORITY_INVALID",
        sampleCert,
        resolve,
        true,
      );
    });
    assert.equal(trusted, true);
    const certFile = `/data/${defaultSession.partition}/${CERTIFICATE_APPROVALS_FILE}`;
    assert.ok(fs.files.has(certFile));

    // Clear only workSession first: defaultSession stays untouched.
    await manager.clearCookies([workSession.partition]);
    assert.deepEqual(clearedDecisions, [workSession.partition]);
    assert.deepEqual(workSession.clearedStorages, [[...CLEARABLE_STORAGE_TYPES]]);
    assert.equal(workSession.closeAllConnectionsCalls, 0);
    assert.equal(defaultSession.clearedStorages.length, 0);
    assert.ok(fs.files.has(certFile));

    // Clear all sessions: defaultSession storage cleared, cert file removed, connections closed.
    await manager.clearCookies();
    assert.deepEqual(defaultSession.clearedStorages, [[...CLEARABLE_STORAGE_TYPES]]);
    assert.equal(defaultSession.closeAllConnectionsCalls, 1);
    assert.equal(fs.files.has(certFile), false);

    // Clear cache selectively and globally.
    await manager.clearCache([workSession.partition]);
    assert.equal(workSession.clearCacheCalls, 1);
    assert.equal(defaultSession.clearCacheCalls, 0);
    await manager.clearCache();
    assert.equal(workSession.clearCacheCalls, 2);
    assert.equal(defaultSession.clearCacheCalls, 1);
  });

  it("still revokes certificate approvals and rethrows when clearStorageData fails", async () => {
    const fs = makeMemoryFs();
    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, `/data/${partition}`),
      showMessageBox: async () => ({ response: 0 }),
      showErrorBox: () => undefined,
      ...fs,
    });

    const session = await manager.getSession({ environmentId: "local" });
    const contents = makeFakeWebContents(session);
    const trusted = await new Promise<boolean>((resolve) => {
      manager.handleCertificateError(
        { preventDefault: () => undefined },
        contents,
        "https://app.localhost/",
        "net::ERR_CERT_AUTHORITY_INVALID",
        sampleCert,
        resolve,
        true,
      );
    });
    assert.equal(trusted, true);
    const certFile = `/data/${session.partition}/${CERTIFICATE_APPROVALS_FILE}`;
    assert.ok(fs.files.has(certFile));

    session.failClearStorageWith = new Error("storage boom");
    await assert.rejects(manager.clearCookies([session.partition]), /storage boom/);
    assert.equal(fs.files.has(certFile), false);
    assert.equal(session.closeAllConnectionsCalls, 1);
  });

  it("keeps external hosts, non-overridable errors, unmanaged sessions, and destroyed contents fail-closed", async () => {
    const fs = makeMemoryFs();
    let promptCount = 0;
    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, `/data/${partition}`),
      showMessageBox: async () => {
        promptCount += 1;
        return { response: 0 };
      },
      showErrorBox: () => undefined,
      ...fs,
    });

    const session = await manager.getSession({ environmentId: "local" });
    const contents = makeFakeWebContents(session);

    const expectUntouched = (
      targetContents: FakeWebContents,
      url: string,
      error: string,
      isMainFrame = true,
    ) => {
      let prevented = false;
      let called = false;
      manager.handleCertificateError(
        { preventDefault: () => { prevented = true; } },
        targetContents,
        url,
        error,
        sampleCert,
        () => { called = true; },
        isMainFrame,
      );
      assert.equal(prevented, false);
      assert.equal(called, false);
    };

    expectUntouched(contents, "https://foo.test/", "net::ERR_CERT_AUTHORITY_INVALID");
    expectUntouched(contents, "https://app.local.test/", "net::ERR_CERT_AUTHORITY_INVALID");
    expectUntouched(contents, "https://127.0.0.1.evil.com/", "net::ERR_CERT_AUTHORITY_INVALID");
    expectUntouched(contents, "https://example.com/", "net::ERR_CERT_AUTHORITY_INVALID");
    expectUntouched(contents, "https://[::ffff:127.0.0.1]/", "net::ERR_CERT_AUTHORITY_INVALID");
    expectUntouched(contents, "https://evil.test.com/", "net::ERR_CERT_AUTHORITY_INVALID");
    expectUntouched(contents, "https://test/", "net::ERR_CERT_AUTHORITY_INVALID");
    expectUntouched(contents, "http://localhost:3000/", "net::ERR_CERT_AUTHORITY_INVALID");
    expectUntouched(contents, "https://localhost:3000/", "net::ERR_CERT_REVOKED");

    const unmanaged = makeFakeWebContents(makeFakeSession("persist:other", "/data/other"));
    expectUntouched(unmanaged, "https://localhost:3000/", "net::ERR_CERT_AUTHORITY_INVALID");

    const destroyed = makeFakeWebContents(session);
    destroyed.destroy();
    expectUntouched(destroyed, "https://localhost:3000/", "net::ERR_CERT_AUTHORITY_INVALID");

    assert.equal(promptCount, 0);
  });

  it("prompts with Cancel default, persists approval, and reuses it for main-frame and wss/subresource requests", async () => {
    const fs = makeMemoryFs();
    const prompts: Array<BrowserCertificateMessageBoxOptions> = [];
    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, `/data/${partition}`),
      showMessageBox: async (options) => {
        prompts.push(options);
        return { response: 0 };
      },
      showErrorBox: () => undefined,
      ...fs,
    });

    const session = await manager.getSession({ environmentId: "local" });
    const contents = makeFakeWebContents(session);

    // Subresource before main-frame approval is denied without prompting.
    let subPrevented = false;
    let subResult: boolean | undefined;
    manager.handleCertificateError(
      { preventDefault: () => { subPrevented = true; } },
      contents,
      "wss://localhost:3000/ws",
      "net::ERR_CERT_AUTHORITY_INVALID",
      sampleCert,
      (trusted) => { subResult = trusted; },
      false,
    );
    assert.equal(subPrevented, true);
    assert.equal(subResult, false);
    assert.equal(prompts.length, 0);

    // Main-frame prompt approves and saves to disk.
    const mainTrusted = await new Promise<boolean>((resolve) => {
      manager.handleCertificateError(
        { preventDefault: () => undefined },
        contents,
        "https://localhost:3000/dashboard",
        "net::ERR_CERT_AUTHORITY_INVALID",
        sampleCert,
        resolve,
        true,
      );
    });
    assert.equal(mainTrusted, true);
    assert.equal(prompts.length, 1);
    assert.equal(prompts[0]?.defaultId, 1);
    assert.equal(prompts[0]?.cancelId, 1);
    assert.deepEqual(prompts[0]?.buttons, ["Trust and Remember", "Cancel"]);
    assert.ok(prompts[0]?.detail.includes(OVERRIDABLE_CERTIFICATE_ERRORS.get("net::ERR_CERT_AUTHORITY_INVALID")!));

    // Subsequent wss subresource reuses the approval without prompting.
    let wssResult: boolean | undefined;
    manager.handleCertificateError(
      { preventDefault: () => undefined },
      contents,
      "wss://localhost:3000/ws",
      "net::ERR_CERT_AUTHORITY_INVALID",
      sampleCert,
      (trusted) => { wssResult = trusted; },
      false,
    );
    assert.equal(wssResult, true);
    assert.equal(prompts.length, 1);

    // A fresh manager reloads saved approvals from disk without re-prompting.
    let freshPrompts = 0;
    const freshManager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, `/data/${partition}`),
      showMessageBox: async () => {
        freshPrompts += 1;
        return { response: 1 };
      },
      showErrorBox: () => undefined,
      ...fs,
    });
    const reloadedSession = await freshManager.getSession({ environmentId: "local" });
    let reloadedResult: boolean | undefined;
    freshManager.handleCertificateError(
      { preventDefault: () => undefined },
      makeFakeWebContents(reloadedSession),
      "https://localhost:3000/other",
      "net::ERR_CERT_AUTHORITY_INVALID",
      sampleCert,
      (trusted) => { reloadedResult = trusted; },
      true,
    );
    assert.equal(reloadedResult, true);
    assert.equal(freshPrompts, 0);
  });

  it("coalesces identical concurrent prompts and denies unrelated concurrent prompts", async () => {
    const fs = makeMemoryFs();
    let resolveDialog: ((result: { response: number }) => void) | undefined;
    let promptCount = 0;
    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, `/data/${partition}`),
      showMessageBox: () => {
        promptCount += 1;
        return new Promise((resolve) => {
          resolveDialog = resolve;
        });
      },
      showErrorBox: () => undefined,
      ...fs,
    });

    const session = await manager.getSession({ environmentId: "local" });
    const contents = makeFakeWebContents(session);

    const results: Array<boolean> = [];
    const first = new Promise<boolean>((resolve) => {
      manager.handleCertificateError(
        { preventDefault: () => undefined },
        contents,
        "https://127.0.0.1:4443/a",
        "net::ERR_CERT_DATE_INVALID",
        sampleCert,
        (trusted) => {
          results.push(trusted);
          resolve(trusted);
        },
        true,
      );
    });
    const second = new Promise<boolean>((resolve) => {
      manager.handleCertificateError(
        { preventDefault: () => undefined },
        contents,
        "https://127.0.0.1:4443/b",
        "net::ERR_CERT_DATE_INVALID",
        sampleCert,
        (trusted) => {
          results.push(trusted);
          resolve(trusted);
        },
        true,
      );
    });

    // Unrelated local-dev origin while prompt is open is immediately denied without opening a second dialog.
    let unrelatedResult: boolean | undefined;
    manager.handleCertificateError(
      { preventDefault: () => undefined },
      contents,
      "https://sub.localhost:5000/",
      "net::ERR_CERT_DATE_INVALID",
      sampleCert,
      (trusted) => { unrelatedResult = trusted; },
      true,
    );
    assert.equal(unrelatedResult, false);
    assert.equal(promptCount, 1);

    resolveDialog!({ response: 0 });
    assert.deepEqual(await Promise.all([first, second]), [true, true]);
    assert.deepEqual(results, [true, true]);
  });

  it("aborts prompt on main-frame navigation or contents destruction, and refuses trust when disk write fails", async () => {
    const fs = makeMemoryFs();
    let resolveDialog: ((result: { response: number }) => void) | undefined;
    let activeSignal: AbortSignal | undefined;
    let failWrite = false;
    const errorBoxes: Array<string> = [];
    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, `/data/${partition}`),
      showMessageBox: (options) => {
        activeSignal = options.signal;
        return new Promise((resolve) => {
          resolveDialog = resolve;
        });
      },
      showErrorBox: (title) => {
        errorBoxes.push(title);
      },
      ...fs,
      writeFile: async (filePath, content) => {
        if (failWrite) throw new Error("ENOSPC");
        await fs.writeFile(filePath, content);
      },
    });

    const session = await manager.getSession({ environmentId: "local" });
    const contents = makeFakeWebContents(session);

    const navAborted = new Promise<boolean>((resolve) => {
      manager.handleCertificateError(
        { preventDefault: () => undefined },
        contents,
        "https://localhost:4000/",
        "net::ERR_CERT_COMMON_NAME_INVALID",
        sampleCert,
        resolve,
        true,
      );
    });
    // Same-document or subframe navigations do not abort the prompt.
    contents.emitNavigation({ isMainFrame: true, isSameDocument: true });
    contents.emitNavigation({ isMainFrame: false, isSameDocument: false });
    assert.equal(activeSignal?.aborted, false);
    // Main-frame cross-document navigation aborts it.
    contents.emitNavigation({ isMainFrame: true, isSameDocument: false });
    assert.equal(activeSignal?.aborted, true);
    resolveDialog!({ response: 0 });
    assert.equal(await navAborted, false);
    assert.equal(fs.files.size, 0);

    // Failed write shows error box and keeps cert untrusted.
    failWrite = true;
    const writeFailed = new Promise<boolean>((resolve) => {
      manager.handleCertificateError(
        { preventDefault: () => undefined },
        contents,
        "https://localhost:4000/",
        "net::ERR_CERT_COMMON_NAME_INVALID",
        sampleCert,
        resolve,
        true,
      );
    });
    resolveDialog!({ response: 0 });
    assert.equal(await writeFailed, false);
    assert.equal(errorBoxes.length, 1);
  });

  it("prevents stale prompt or mid-write approval from surviving a concurrent clearCookies revocation", async () => {
    const fs = makeMemoryFs();
    let releaseWrite: (() => void) | undefined;
    let writeStarted: (() => void) | undefined;
    const writeGate = new Promise<void>((resolve) => {
      writeStarted = resolve;
    });
    let interceptNextWrite = true;

    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, `/data/${partition}`),
      showMessageBox: async () => ({ response: 0 }),
      showErrorBox: () => undefined,
      ...fs,
      writeFile: async (filePath, content) => {
        if (interceptNextWrite) {
          interceptNextWrite = false;
          writeStarted?.();
          await new Promise<void>((resolve) => {
            releaseWrite = resolve;
          });
        }
        await fs.writeFile(filePath, content);
      },
    });

    const session = await manager.getSession({ environmentId: "local" });
    const contents = makeFakeWebContents(session);
    const certFile = `/data/${session.partition}/${CERTIFICATE_APPROVALS_FILE}`;

    const approvalPromise = new Promise<boolean>((resolve) => {
      manager.handleCertificateError(
        { preventDefault: () => undefined },
        contents,
        "https://localhost:5000/",
        "net::ERR_CERT_AUTHORITY_INVALID",
        sampleCert,
        resolve,
        true,
      );
    });

    // Wait until rememberCertificate is mid-write, then trigger clearCookies concurrently.
    await writeGate;
    const clearPromise = manager.clearCookies([session.partition]);
    releaseWrite!();

    const [trusted] = await Promise.all([approvalPromise, clearPromise]);
    assert.equal(trusted, false);
    assert.equal(fs.files.has(certFile), false);
  });

  it("keeps incognito certificate approvals strictly in memory without touching disk", async () => {
    const fs = makeMemoryFs();
    let writeCount = 0;
    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, null),
      showMessageBox: async () => ({ response: 0 }),
      showErrorBox: () => undefined,
      ...fs,
      writeFile: async (filePath, content) => {
        writeCount += 1;
        await fs.writeFile(filePath, content);
      },
    });

    const incognitoSession = await manager.getSession({ environmentId: "local", incognito: true });
    const contents = makeFakeWebContents(incognitoSession);
    const trusted = await new Promise<boolean>((resolve) => {
      manager.handleCertificateError(
        { preventDefault: () => undefined },
        contents,
        "https://localhost:6000/",
        "net::ERR_CERT_AUTHORITY_INVALID",
        sampleCert,
        resolve,
        true,
      );
    });
    assert.equal(trusted, true);
    assert.equal(writeCount, 0);
  });

  it("allows handleCertificateError prompts for localhost, *.localhost, 127.0.0.0/8, and [::1]", async () => {
    const fs = makeMemoryFs();
    const prompts: Array<string> = [];
    const manager = createBrowserSessionManager({
      fromPartition: (partition) => makeFakeSession(partition, null),
      showMessageBox: async (options) => {
        prompts.push(options.detail);
        return { response: 0 };
      },
      showErrorBox: () => undefined,
      ...fs,
    });

    const session = await manager.getSession({ environmentId: "local", incognito: true });
    const contents = makeFakeWebContents(session);

    for (const url of [
      "https://localhost:3000/",
      "https://sub.localhost:3000/",
      "https://127.0.0.1:8443/",
      "https://127.42.0.1:8443/",
      "https://[::1]:5173/",
    ]) {
      let prevented = false;
      const trusted = await new Promise<boolean>((resolve) => {
        manager.handleCertificateError(
          { preventDefault: () => { prevented = true; } },
          contents,
          url,
          "net::ERR_CERT_AUTHORITY_INVALID",
          sampleCert,
          resolve,
          true,
        );
      });
      assert.equal(prevented, true, `expected preventDefault for ${url}`);
      assert.equal(trusted, true, `expected cert approval for ${url}`);
    }
    assert.equal(prompts.length, 5);
  });
});

it("releases only idle ephemeral sessions and serializes reopening", async () => {
  const created: FakeSession[] = [];
  let finish = () => {};
  let started = () => {};
  const cacheStarted = new Promise<void>((resolve) => { started = resolve; });
  const manager = createBrowserSessionManager({
    fromPartition: (partition) => { const s = makeFakeSession(partition, null); created.push(s); return s; },
    showMessageBox: async () => ({ response: 1 }), showErrorBox: () => undefined,
  });
  const input = { environmentId: "test", incognito: true };
  const first = await manager.getSession(input);
  first.clearCache = async () => { first.clearCacheCalls++; await new Promise<void>((resolve) => { finish = resolve; started(); }); };
  const partition = manager.resolvePartition(input).partition;
  assert.equal(await manager.releaseEphemeralSession("persist:goat2-browser"), false);
  const releasing = manager.releaseEphemeralSession(partition);
  assert.equal(manager.getSessionByPartition(partition), undefined);
  const reopen = manager.getSession(input);
  await cacheStarted;
  assert.equal(created.length, 1);
  finish();
  assert.equal(await releasing, true);
  const second = await reopen;
  assert.notEqual(second, first);
  assert.equal(first.closeAllConnectionsCalls, 1);
  assert.equal(first.clearCacheCalls, 1);
  assert.equal(first.clearedStorages.length, 1);
  assert.equal(second.clearCacheCalls, 0);
});

it("protects pending out-of-order admissions and reclaims the final guest", async () => {
  const { trackEphemeralGuest, releaseEphemeralGuest } = await import("./BrowserSession.ts");
  const manager = createBrowserSessionManager({ fromPartition: (p) => makeFakeSession(p, null), showMessageBox: async () => ({ response: 1 }), showErrorBox: () => undefined });
  const input = { environmentId: "pending", incognito: true };
  const session = await manager.getSession(input);
  const partition = manager.resolvePartition(input).partition;
  manager.getSessionByPartition(partition);
  manager.getSessionByPartition(partition);
  trackEphemeralGuest(session, 2);
  assert.equal(await manager.releaseEphemeralSession(partition), false);
  assert.equal(await releaseEphemeralGuest(session, 2), false);
  assert.equal(session.clearCacheCalls, 0);
  trackEphemeralGuest(session, 1);
  assert.equal(await releaseEphemeralGuest(session, 1), true);
  assert.equal(session.clearCacheCalls, 1);
});

it("reclaims after an abandoned admission expires", async () => {
  const { trackEphemeralGuest, releaseEphemeralGuest } = await import("./BrowserSession.ts");
  let finished = () => {};
  const cleared = new Promise<void>((resolve) => { finished = resolve; });
  const manager = createBrowserSessionManager({
    fromPartition: (p) => { const session = makeFakeSession(p, null); session.clearStorageData = async () => { finished(); }; return session; },
    showMessageBox: async () => ({ response: 1 }), showErrorBox: () => undefined, admissionTtlMs: 10,
  });
  const input = { environmentId: "abandoned", incognito: true };
  const session = await manager.getSession(input);
  const partition = manager.resolvePartition(input).partition;
  trackEphemeralGuest(session, 1);
  manager.getSessionByPartition(partition);
  assert.equal(await manager.releaseEphemeralSession(partition), false);
  assert.equal(await releaseEphemeralGuest(session, 1), false);
  await cleared;
  assert.equal(manager.listPartitions().includes(partition), false);
});

it("forgets in-memory certificate approvals and clears session hooks on release", async () => {
  let prompts = 0;
  let hooksCleared = 0;
  const session = makeFakeSession("ephemeral", null);
  const manager = createBrowserSessionManager({
    fromPartition: () => session, showMessageBox: async () => { prompts++; return { response: 0 }; },
    showErrorBox: () => undefined, onSessionCreated: () => ({ clearOriginDecisions: () => { hooksCleared++; } }),
  });
  const input = { environmentId: "cert-release", incognito: true };
  const approve = async () => new Promise<boolean>((resolve) => manager.handleCertificateError(
    { preventDefault: () => {} }, makeFakeWebContents(session), "https://localhost/", "net::ERR_CERT_AUTHORITY_INVALID", sampleCert, resolve, true,
  ));
  await manager.getSession(input);
  assert.equal(await approve(), true);
  assert.equal(await approve(), true);
  assert.equal(prompts, 1);
  assert.equal(await manager.releaseEphemeralSession(manager.resolvePartition(input).partition), true);
  assert.equal(hooksCleared, 1);
  await manager.getSession(input);
  assert.equal(await approve(), true);
  assert.equal(prompts, 2);
});
