import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { createBrowserSessionManager, isBrowserPartition, resolvePartitionScope } from "./BrowserSession.ts";
import { partitionMatchesProfile } from "./automation/AutomationLeapfrogActions.ts";
import { previewWebviewConfig } from "./ipc.ts";
import { GOAT2_BROWSER_PARTITION } from "./previewContracts.ts";

const session = (partition: string, storagePath: string | null = null) => ({
  partition, storagePath, clearCache: async () => {},
  clearStorageData: mock.fn(async () => {}), closeAllConnections: mock.fn(async () => {}),
});

it("lists, revokes, and clears persisted certificate approvals with atomic .tmp rename and ENOSPC cleanup", async () => {
  const files = new Map<string, string>();
  const read = async (path: string) => {
    const value = files.get(path);
    if (value === undefined) throw Object.assign(new Error(path), { code: "ENOENT" });
    return value;
  };
  const removeFile = mock.fn(async (path: string) => { files.delete(path); });
  const renameFile = mock.fn(async (from: string, to: string) => {
    files.set(to, await read(from));
    files.delete(from);
  });
  const profile = async (storagePath: string) => {
    const manager = createBrowserSessionManager({
      fromPartition: partition => session(partition, storagePath),
      showMessageBox: async () => ({ response: 0 }), showErrorBox: () => {},
      readFile: read, writeFile: async (path, content) => { files.set(path, content); },
      renameFile, removeFile, mkdir: async () => {},
    });
    const current = await manager.getSession({ environmentId: "local" });
    const approve = (url: string) => new Promise<boolean>(resolve => manager.handleCertificateError(
      { preventDefault() {} }, { session: current, isDestroyed: () => false, once() {}, off() {}, on() {} },
      url, "net::ERR_CERT_AUTHORITY_INVALID", cert, resolve, true,
    ));
    return { manager, current, approve };
  };
  const cert = {
    fingerprint: "sha256/LOCALDEVCERT1234567890", subjectName: "localhost", issuerName: "Local Dev CA",
    validStart: 1_700_000_000, validExpiry: 1_800_000_000,
  };
  const { manager, current, approve } = await profile("/tmp/profile-default");
  const origin = "https://localhost:5173";
  assert.equal(await approve(origin + "/"), true);
  assert.equal(renameFile.mock.callCount(), 1);
  const listed = await manager.listCertificateApprovals();
  assert.equal(listed.length, 1);
  assert.equal(listed[0]?.origin, origin);
  assert.equal(listed[0]?.fingerprint, cert.fingerprint);
  const revoke = (partition: string) => manager.revokeCertificateApproval({ partition, origin, fingerprint: cert.fingerprint });
  assert.equal(await revoke("persist:other-app"), false);
  assert.equal(await revoke(GOAT2_BROWSER_PARTITION), true);
  assert.equal((await manager.listCertificateApprovals()).length, 0);
  assert.equal(current.closeAllConnections.mock.callCount(), 1);

  await approve("https://127.0.0.1:8443/");
  assert.equal((await manager.listCertificateApprovals()).length, 1);
  await manager.revokeAllCertificateApprovals();
  assert.equal((await manager.listCertificateApprovals()).length, 0);

  renameFile.mock.mockImplementation(async () => { throw Object.assign(new Error("ENOSPC"), { code: "ENOSPC" }); });
  removeFile.mock.resetCalls();
  const full = await profile("/tmp/profile-enospc");
  assert.equal(await full.approve("https://localhost:9999/"), false);
  assert.ok(removeFile.mock.calls.some(call => call.arguments[0].includes(".tmp")));
});

const environmentId = "goat2-local";
const incognito = (tabNonce: string) => ({ environmentId, profileId: "incognito", tabNonce });
const scope = (tab?: string) => resolvePartitionScope(environmentId, "incognito", true, tab);

it("gives every incognito tab its own in-memory partition and leaves the other profiles alone", () => {
  const a = scope("tab-a");
  const b = scope("tab-b");
  assert.notEqual(a.partition, b.partition);
  assert.notEqual(a.partition, scope().partition);
  assert.deepEqual(scope("tab-a"), a);
  for (const { persistent, incognito, partition } of [a, b]) {
    assert.equal(persistent, false);
    assert.equal(incognito, true);
    assert.equal(isBrowserPartition(partition), true);
    assert.equal(partition.startsWith("persist:"), false);
  }
  assert.equal(resolvePartitionScope(environmentId, undefined, undefined, "tab-a").partition, GOAT2_BROWSER_PARTITION);
  const work = resolvePartitionScope(environmentId, "work");
  assert.equal(resolvePartitionScope(environmentId, "work", undefined, "tab-a").partition, work.partition);
  assert.equal(previewWebviewConfig(incognito("tab-a")).partition, a.partition);
});

it("accepts an agent incognito tab only in that tab's own partition", () => {
  const accepts = (partition: string) => partitionMatchesProfile(partition, "goat2-local:thread-1", { incognito: true }, "tab-a");
  assert.equal(accepts(scope("tab-a").partition), true);
  assert.equal(accepts(scope("tab-b").partition), false);
  assert.equal(accepts(GOAT2_BROWSER_PARTITION), false);
});

it("keeps two incognito tabs in separate sessions and wipes one without touching the other", async () => {
  const fromPartition = mock.fn((partition: string) => session(partition));
  const manager = createBrowserSessionManager({
    fromPartition, showMessageBox: async () => ({ response: 1 }), showErrorBox: () => {},
  });
  const a = await manager.getSession(incognito("tab-a"));
  const b = await manager.getSession(incognito("tab-b"));
  assert.notEqual(a, b);
  assert.equal(fromPartition.mock.callCount(), 2);
  const partition = manager.resolvePartition(incognito("tab-a")).partition;
  assert.equal(await manager.releaseEphemeralSession(partition), true);
  assert.equal(a.clearStorageData.mock.callCount(), 1);
  assert.equal(b.clearStorageData.mock.callCount(), 0);
  assert.equal(manager.getSessionByPartition(partition), undefined);
  assert.equal(manager.listPartitions().includes(b.partition), true);
});
