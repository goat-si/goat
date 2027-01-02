import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  createBrowserSessionManager,
  type BrowserSessionCookiesLike,
  type BrowserSessionLike,
} from "./BrowserSession.ts";
import { isBlockedAutoSaveExecutable } from "./Downloads.ts";
import { matchesDownloadFilename, verifyAndHashDownloadFile } from "./DownloadVerify.ts";
import {
  BrowserStateConsentError,
  importBrowserSessionState,
  normalizeBrowserStateOrigin,
} from "./StateHandoff.ts";
import { createTabCdpStorageAdapter } from "./StateHandoffCdp.ts";

interface StoredCookie {
  name: string;
  value: string;
  domain: string;
  path: string;
  secure: boolean;
  httpOnly: boolean;
  sameSite?: "unspecified" | "no_restriction" | "lax" | "strict";
  expirationDate?: number;
}

const makeFakeSession = (initialCookies: StoredCookie[] = []): BrowserSessionLike & {
  readonly cookiesStore: StoredCookie[];
  flushed: number;
} => {
  const cookiesStore = [...initialCookies];
  let flushed = 0;
  const cookies: BrowserSessionCookiesLike = {
    get: async (filter) => {
      const host = filter.url ? new URL(filter.url).hostname.toLowerCase() : null;
      return cookiesStore.filter((c) => {
        if (!host) return true;
        const d = c.domain.replace(/^\./, "").toLowerCase();
        return host === d || (c.domain.startsWith(".") && host.endsWith(`.${d}`));
      });
    },
    set: async (details) => {
      const host = details.domain ?? new URL(details.url).hostname;
      const path = details.path ?? "/";
      const idx = cookiesStore.findIndex((c) => c.name === details.name && c.domain === host && c.path === path);
      const next: StoredCookie = {
        name: details.name ?? "",
        value: details.value ?? "",
        domain: host,
        path,
        secure: details.secure === true,
        httpOnly: details.httpOnly === true,
        ...(details.sameSite !== undefined ? { sameSite: details.sameSite } : {}),
        ...(details.expirationDate !== undefined ? { expirationDate: details.expirationDate } : {}),
      };
      if (idx >= 0) cookiesStore[idx] = next;
      else cookiesStore.push(next);
    },
    remove: async (url, name) => {
      const host = new URL(url).hostname.toLowerCase();
      for (let i = cookiesStore.length - 1; i >= 0; i -= 1) {
        const entry = cookiesStore[i];
        if (!entry) continue;
        const d = entry.domain.replace(/^\./, "").toLowerCase();
        if (entry.name === name && (host === d || (entry.domain.startsWith(".") && host.endsWith(`.${d}`)))) {
          cookiesStore.splice(i, 1);
        }
      }
    },
    flushStore: async () => {
      flushed += 1;
    },
  };
  return {
    storagePath: null,
    cookies,
    cookiesStore,
    get flushed() {
      return flushed;
    },
    set flushed(v: number) {
      flushed = v;
    },
    clearStorageData: async () => {},
    clearCache: async () => {},
    closeAllConnections: async () => {},
  };
};

test("BrowserSession exportState/importState enforces consent, origin isolation, and transfers authenticated session", async () => {
  const CANARY = "DESKTOP_SESSION_SECRET_CANARY_42";
  const sessionsByPartition = new Map<string, ReturnType<typeof makeFakeSession>>();
  let clockMs = 100_000;
  const manager = createBrowserSessionManager({
    now: () => clockMs,
    fromPartition: (partition) => {
      let s = sessionsByPartition.get(partition);
      if (!s) {
        s = makeFakeSession(
          partition.includes("profile")
            ? []
            : [
                {
                  name: "sid",
                  value: CANARY,
                  domain: "app.example.test",
                  path: "/app",
                  secure: true,
                  httpOnly: true,
                  sameSite: "lax",
                },
                {
                  name: "bank_sid",
                  value: "UNCONSENTED_BANK_TOKEN",
                  domain: "bank.example.test",
                  path: "/",
                  secure: true,
                  httpOnly: true,
                  sameSite: "strict",
                },
              ],
        );
        sessionsByPartition.set(partition, s);
      }
      return s;
    },
    showMessageBox: async () => ({ response: 1 }),
    showErrorBox: () => {},
  });

  const srcScope = manager.resolvePartition({ environmentId: "env-1" });
  const dstScope = manager.resolvePartition({ environmentId: "env-1", profileId: "target" });
  await manager.getSession({ environmentId: "env-1" });
  const dstSession = await manager.getSession({ environmentId: "env-1", profileId: "target" });

  await assert.rejects(
    () =>
      manager.exportState(srcScope.partition, {
        consentId: "",
        allowedOrigins: ["https://app.example.test"],
        includeCookies: true,
        includeStorage: false,
        expiresAtMs: clockMs + 60_000,
      }),
    (err: unknown) => err instanceof BrowserStateConsentError && err.code === "state_handoff_consent_required",
  );
  await assert.rejects(
    () =>
      manager.exportState(srcScope.partition, {
        consentId: "cons-expired",
        allowedOrigins: ["https://app.example.test"],
        includeCookies: true,
        includeStorage: false,
        expiresAtMs: clockMs - 1,
      }),
    (err: unknown) => err instanceof BrowserStateConsentError && err.code === "state_handoff_consent_required",
  );

  const exported = await manager.exportState(
    srcScope.partition,
    {
      consentId: "cons-export-1",
      allowedOrigins: ["https://APP.EXAMPLE.TEST/settings"],
      includeCookies: true,
      includeStorage: true,
      expiresAtMs: clockMs + 60_000,
    },
    {
      readOriginStorage: async (origin) => ({
        origin,
        localStorage: [["jwt_hint", "LOCAL_STORAGE_CANARY"]],
        sessionStorage: [],
      }),
    },
  );
  assert.equal(exported.cookies.length, 1);
  assert.equal(exported.cookies[0]?.domain, "app.example.test");
  assert.equal(exported.cookies[0]?.path, "/app");
  assert.equal(exported.cookies[0]?.value, CANARY);
  assert.equal(exported.storage.length, 1);
  assert.equal(exported.storage[0]?.origin, "https://app.example.test");

  await assert.rejects(
    () =>
      manager.importState(
        dstScope.partition,
        {
          consentId: "cons-import-wrong",
          allowedOrigins: ["https://other.example.test"],
          includeCookies: true,
          includeStorage: true,
          expiresAtMs: clockMs + 60_000,
        },
        exported,
        { applyOriginStorage: async () => 1 },
      ),
    (err: unknown) => err instanceof BrowserStateConsentError && err.code === "state_handoff_consent_required",
  );
  assert.equal(dstSession.cookiesStore.length, 0, "rejected import must not mutate cookies");

  const writtenStorage: Array<readonly [string, string]> = [];
  const receipt = await manager.importState(
    dstScope.partition,
    {
      consentId: "cons-import-ok",
      allowedOrigins: ["https://app.example.test"],
      includeCookies: true,
      includeStorage: true,
      expiresAtMs: clockMs + 60_000,
    },
    exported,
    {
      applyOriginStorage: async (record) => {
        writtenStorage.push(...record.localStorage);
        return record.localStorage.length + record.sessionStorage.length;
      },
    },
  );
  const serializedReceipt = JSON.stringify(receipt);
  assert.ok(!serializedReceipt.includes(CANARY), "receipt must never contain cookie plaintext");
  assert.ok(!serializedReceipt.includes("LOCAL_STORAGE_CANARY"), "receipt must never contain storage plaintext");
  assert.deepEqual(receipt, { ok: true, appliedCookies: 1, deletedCookies: 0, appliedStorage: 1 });
  assert.equal(dstSession.cookiesStore.length, 1);
  assert.equal(dstSession.cookiesStore[0]?.value, CANARY);
  assert.equal(dstSession.flushed, 1);
  assert.deepEqual(writtenStorage, [["jwt_hint", "LOCAL_STORAGE_CANARY"]]);
});

test("Downloads glob matcher, executable blocklist, and SHA-256 verifier enforce safety bounds", async () => {
  assert.equal(matchesDownloadFilename("Q4-report.csv", "*.csv"), true);
  assert.equal(matchesDownloadFilename("Q4-report.CSV", "q4-*.csv"), true);
  assert.equal(matchesDownloadFilename("Q4-report.csv.exe", "*.csv"), false);
  assert.equal(matchesDownloadFilename("report-1.pdf", "report-?.pdf"), true);
  assert.equal(matchesDownloadFilename("report-12.pdf", "report-?.pdf"), false);
  assert.equal(matchesDownloadFilename("monthly-report.csv", ".csv"), true);

  assert.equal(isBlockedAutoSaveExecutable("installer.exe"), true);
  assert.equal(isBlockedAutoSaveExecutable("run.sh"), true);
  assert.equal(isBlockedAutoSaveExecutable("report.csv"), false);

  const dir = mkdtempSync(join(tmpdir(), "goat2-dl-sha-"));
  try {
    const safePath = join(dir, "report.csv");
    const content = "col1,col2\n1,2\n";
    writeFileSync(safePath, content, "utf8");
    const expected = createHash("sha256").update(content, "utf8").digest("hex");
    assert.deepEqual(await verifyAndHashDownloadFile(safePath), {
      ok: true,
      bytes: Buffer.byteLength(content, "utf8"),
      sha256: expected,
    });
    assert.deepEqual(await verifyAndHashDownloadFile(safePath, 4), { ok: false, reason: "too_large" });
    const linkPath = join(dir, "link.csv");
    symlinkSync(safePath, linkPath);
    assert.deepEqual(await verifyAndHashDownloadFile(linkPath), { ok: false, reason: "verification_failed" });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("createTabCdpStorageAdapter executes only in a CDP-verified isolated world and enforces origin parity", async () => {
  assert.equal(normalizeBrowserStateOrigin("https://App.Example.Test/path"), "https://app.example.test");
  assert.equal(normalizeBrowserStateOrigin("http://127.0.0.1:8080/a"), "http://127.0.0.1:8080");
  assert.equal(normalizeBrowserStateOrigin("http://localhost:3000"), "http://localhost:3000");
  assert.equal(normalizeBrowserStateOrigin("http://example.com/a"), null);
  assert.equal(normalizeBrowserStateOrigin("https://user:pass@app.example.test"), null);

  const hostileCalls: string[] = [];
  const hostileAdapter = createTabCdpStorageAdapter({
    sendCommand: async (method) => {
      hostileCalls.push(method);
      if (method === "Page.getFrameTree") {
        return { frameTree: { frame: { id: "F1", securityOrigin: "https://evil.example.test" } } };
      }
      throw new Error(`unexpected CDP call: ${method}`);
    },
  });
  assert.equal(await hostileAdapter.readOriginStorage?.("https://app.example.test"), null);
  assert.equal(
    await hostileAdapter.applyOriginStorage?.({
      origin: "https://app.example.test",
      localStorage: [["token", "SECRET_VALUE"]],
      sessionStorage: [],
    }),
    -1,
  );
  assert.deepEqual(hostileCalls, ["Page.getFrameTree", "Page.getFrameTree"]);

  const verifiedCalls: Array<{ method: string; params?: Record<string, unknown> }> = [];
  const verifiedAdapter = createTabCdpStorageAdapter({
    sendCommand: async (method, params) => {
      verifiedCalls.push({ method, ...(params ? { params } : {}) });
      if (method === "Page.getFrameTree") {
        return { frameTree: { frame: { id: "F1", securityOrigin: "https://app.example.test" } } };
      }
      if (method === "Page.createIsolatedWorld") return { executionContextId: 42 };
      if (method === "Runtime.evaluate") {
        assert.equal(params?.["contextId"], 42, "Runtime.evaluate must execute in the isolated world contextId");
        return { result: { value: 2 } };
      }
      return {};
    },
  });
  const written = await verifiedAdapter.applyOriginStorage?.({
    origin: "https://app.example.test",
    localStorage: [["a", "1"]],
    sessionStorage: [["b", "2"]],
  });
  assert.equal(written, 2);
  assert.deepEqual(
    verifiedCalls.map((c) => c.method),
    ["Page.getFrameTree", "Page.createIsolatedWorld", "Page.getFrameTree", "Runtime.evaluate"],
  );
});

test("importBrowserSessionState orders cookies -> navigate -> storage, returns navigatedUrl, and reports post-mutation failure as non-consent Error", async () => {
  const session = makeFakeSession();
  const order: string[] = [];
  let currentOrigin = "about:blank";
  const storageAdapter = {
    verifyCurrentOrigin: async (expected: string) => currentOrigin === expected,
    applyOriginStorage: async (record: { readonly origin: string; readonly localStorage: ReadonlyArray<readonly [string, string]> }) => {
      order.push(`storage:${currentOrigin}`);
      if (currentOrigin !== record.origin) return -1;
      return record.localStorage.length;
    },
  };
  const consent = {
    consentId: "cons-nav-1",
    allowedOrigins: ["https://app.example.test"],
    includeCookies: true,
    includeStorage: true,
    expiresAtMs: 200_000,
  };
  const payload = {
    cookies: [{ name: "sid", value: "S1", domain: "app.example.test", path: "/", secure: true, httpOnly: true }],
    storage: [{ origin: "https://app.example.test", localStorage: [["k", "v"]] as const, sessionStorage: [] as const }],
  };
  const origSet = session.cookies?.set;
  assert.ok(session.cookies && origSet);
  session.cookies.set = async (details) => {
    order.push(`cookie:${details.name}`);
    await origSet(details);
  };

  // 1. Without navigateUrl while on about:blank, fails closed BEFORE writing any cookies.
  await assert.rejects(
    () => importBrowserSessionState(session, consent, 100_000, payload, storageAdapter),
    (err: unknown) => err instanceof BrowserStateConsentError,
  );
  assert.equal(session.cookiesStore.length, 0, "pre-mutation origin check must prevent cookie writes");

  // 2. With beforeStorageNavigate, writes cookies -> navigates -> writes storage and returns navigatedUrl.
  const receipt = await importBrowserSessionState(session, consent, 100_000, payload, storageAdapter, async () => {
    order.push("navigate");
    currentOrigin = "https://app.example.test";
    return "https://app.example.test/home";
  });
  assert.deepEqual(order, ["cookie:sid", "navigate", "storage:https://app.example.test"]);
  assert.deepEqual(receipt, {
    ok: true,
    appliedCookies: 1,
    deletedCookies: 0,
    appliedStorage: 1,
    navigatedUrl: "https://app.example.test/home",
  });

  // 3. If storage fails AFTER cookies were written, throws a plain Error (not BrowserStateConsentError)
  //    so AutomationPort reports unknown outcome rather than nothingSent: true.
  currentOrigin = "about:blank";
  await assert.rejects(
    () =>
      importBrowserSessionState(session, consent, 100_000, payload, storageAdapter, async () => {
        currentOrigin = "https://other.example.test";
        return "https://app.example.test/home";
      }),
    (err: unknown) => err instanceof Error && !(err instanceof BrowserStateConsentError),
  );
});
