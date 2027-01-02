import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  BrowserStateConsentError,
  createBrowserSessionManager,
  type BrowserSessionCookiesLike,
  type BrowserSessionLike,
} from "./BrowserSession.ts";
import { computeDownloadSha256, isBlockedAutoSaveExecutable, matchesDownloadFilename } from "./Downloads.ts";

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
                  path: "/",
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

  // 1. Missing or expired consent fails closed.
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

  // 2. Consented export captures ONLY consented origin cookies + storage.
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
  assert.equal(exported.cookies[0]?.value, CANARY);
  assert.equal(exported.storage.length, 1);
  assert.equal(exported.storage[0]?.origin, "https://app.example.test");

  // 3. Cross-origin tampering on import is rejected BEFORE any mutation.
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

  // 4. Consented import transfers cookies & storage and returns a non-secret receipt.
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
    assert.equal(await computeDownloadSha256(safePath), expected);
    // Size cap rejects files exceeding maxBytes.
    assert.equal(await computeDownloadSha256(safePath, 4), undefined);
    // Symlinks are refused fail-closed.
    const linkPath = join(dir, "link.csv");
    symlinkSync(safePath, linkPath);
    assert.equal(await computeDownloadSha256(linkPath), undefined);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
