// Unit tests for certTrust management APIs and atomic ENOSPC-safe persistence in BrowserSession.ts (PRD Part 6).
import assert from "node:assert/strict";
import { it } from "node:test";
import {
  createBrowserSessionManager,
  type BrowserCertificateLike,
  type BrowserCertificateWebContents,
  type BrowserSessionLike,
} from "./BrowserSession.ts";
import { GOAT2_BROWSER_PARTITION } from "./previewContracts.ts";

interface FakeSession extends BrowserSessionLike {
  closeAllConnectionsCalls: number;
}

const makeFakeSession = (storagePath: string | null): FakeSession => {
  const fake: FakeSession = {
    storagePath,
    closeAllConnectionsCalls: 0,
    async clearStorageData() {},
    async clearCache() {},
    async closeAllConnections() {
      fake.closeAllConnectionsCalls += 1;
    },
  };
  return fake;
};

const makeFakeWebContents = (session: FakeSession): BrowserCertificateWebContents<FakeSession> => ({
  session,
  isDestroyed: () => false,
  once() {},
  off() {},
  on() {},
});

const sampleCert: BrowserCertificateLike = {
  fingerprint: "sha256/LOCALDEVCERT1234567890",
  subjectName: "localhost",
  issuerName: "Local Dev CA",
  validStart: 1_700_000_000,
  validExpiry: 1_800_000_000,
};

const enoent = (filePath: string): NodeJS.ErrnoException =>
  Object.assign(new Error(`ENOENT: ${filePath}`), { code: "ENOENT" });

it("lists, revokes, and clears persisted certificate approvals with atomic .tmp rename and ENOSPC cleanup", async () => {
  const files = new Map<string, string>();
  const unlinked: string[] = [];
  const renamed: Array<[string, string]> = [];
  const session = makeFakeSession("/tmp/profile-default");
  const manager = createBrowserSessionManager({
    fromPartition: () => session,
    showMessageBox: async () => ({ response: 0 }),
    showErrorBox: () => undefined,
    readFile: async (filePath) => {
      const value = files.get(filePath);
      if (value === undefined) throw enoent(filePath);
      return value;
    },
    writeFile: async (filePath, content) => {
      files.set(filePath, content);
    },
    renameFile: async (from, to) => {
      renamed.push([from, to]);
      const data = files.get(from);
      if (data === undefined) throw enoent(from);
      files.set(to, data);
      files.delete(from);
    },
    removeFile: async (filePath) => {
      unlinked.push(filePath);
      files.delete(filePath);
    },
    mkdir: async () => undefined,
  });

  await manager.getSession({ environmentId: "local" });
  const approved = await new Promise<boolean>((resolve) =>
    manager.handleCertificateError(
      { preventDefault: () => {} },
      makeFakeWebContents(session),
      "https://localhost:5173/",
      "net::ERR_CERT_AUTHORITY_INVALID",
      sampleCert,
      resolve,
      true,
    ),
  );
  assert.equal(approved, true);
  assert.equal(renamed.length, 1);

  const listed = await manager.listCertificateApprovals();
  assert.equal(listed.length, 1);
  assert.equal(listed[0]?.origin, "https://localhost:5173");
  assert.equal(listed[0]?.fingerprint, sampleCert.fingerprint);

  assert.equal(
    await manager.revokeCertificateApproval({
      partition: "persist:other-app",
      origin: "https://localhost:5173",
      fingerprint: sampleCert.fingerprint,
    }),
    false,
  );

  assert.equal(
    await manager.revokeCertificateApproval({
      partition: GOAT2_BROWSER_PARTITION,
      origin: "https://localhost:5173",
      fingerprint: sampleCert.fingerprint,
    }),
    true,
  );
  assert.equal((await manager.listCertificateApprovals()).length, 0);
  assert.equal(session.closeAllConnectionsCalls, 1);

  await new Promise<boolean>((resolve) =>
    manager.handleCertificateError(
      { preventDefault: () => {} },
      makeFakeWebContents(session),
      "https://127.0.0.1:8443/",
      "net::ERR_CERT_AUTHORITY_INVALID",
      sampleCert,
      resolve,
      true,
    ),
  );
  assert.equal((await manager.listCertificateApprovals()).length, 1);
  await manager.revokeAllCertificateApprovals();
  assert.equal((await manager.listCertificateApprovals()).length, 0);

  const enospcManager = createBrowserSessionManager({
    fromPartition: () => makeFakeSession("/tmp/profile-enospc"),
    showMessageBox: async () => ({ response: 0 }),
    showErrorBox: () => undefined,
    readFile: async (filePath) => {
      const value = files.get(filePath);
      if (value === undefined) throw enoent(filePath);
      return value;
    },
    writeFile: async (filePath, content) => {
      files.set(filePath, content);
    },
    renameFile: async () => {
      throw Object.assign(new Error("ENOSPC"), { code: "ENOSPC" });
    },
    removeFile: async (filePath) => {
      unlinked.push(filePath);
      files.delete(filePath);
    },
    mkdir: async () => undefined,
  });
  const enospcSession = await enospcManager.getSession({ environmentId: "local" });
  const saved = await new Promise<boolean>((resolve) =>
    enospcManager.handleCertificateError(
      { preventDefault: () => {} },
      makeFakeWebContents(enospcSession),
      "https://localhost:9999/",
      "net::ERR_CERT_AUTHORITY_INVALID",
      sampleCert,
      resolve,
      true,
    ),
  );
  assert.equal(saved, false);
  assert.ok(unlinked.some((p) => p.includes(".tmp")));
});
