import assert from "node:assert/strict";
import { mkdtemp, readdir, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { FileCursorCredentialStore } from "../src/engines/cursor/credentialStore.ts";
import {
  type AclCommandRunner,
  isOwnerOnlyListing,
  OwnerOnlyAclError,
  ownerOnlyIcaclsArgs,
  restrictToOwner,
} from "../src/ownerOnlyAcl.ts";

const SID = "S-1-5-21-1111111111-2222222222-3333333333-1001";
const ROOT = "C:\\Windows";
const WHOAMI = join(ROOT, "System32", "whoami.exe");
const ICACLS = join(ROOT, "System32", "icacls.exe");

function fakeWindows(listing: string, failOn?: (file: string, args: ReadonlyArray<string>) => boolean) {
  const calls: Array<{ file: string; args: ReadonlyArray<string> }> = [];
  const run: AclCommandRunner = async (file, args) => {
    calls.push({ file, args });
    if (failOn?.(file, args)) throw Object.assign(new Error("exit 5"), { code: 5 });
    if (file === WHOAMI) return `"desktop\\me","${SID}"\r\n`;
    if (args.length === 1) return listing;
    return "processed file: x\r\nSuccessfully processed 1 files; Failed processing 0 files\r\n";
  };
  return { calls, options: { platform: "win32" as const, run, systemRoot: ROOT } };
}

test("Windows: icacls runs by absolute path on this account's SID and reads the ACL back", async () => {
  const target = "C:\\Users\\me\\AppData\\cursor\\cred.json";
  const { calls, options } = fakeWindows(`${target} DESKTOP\\me:(F)\r\n\r\nSuccessfully processed 1 files\r\n`);
  await restrictToOwner(target, "file", options);
  assert.deepEqual(calls, [
    { file: WHOAMI, args: ["/user", "/fo", "csv", "/nh"] },
    { file: ICACLS, args: [target, "/reset"] },
    { file: ICACLS, args: [target, "/inheritance:r", "/grant:r", `*${SID}:F`] },
    { file: ICACLS, args: [target] },
  ]);
  assert.deepEqual(ownerOnlyIcaclsArgs("C:\\d", "dir", SID)[1], [
    "C:\\d",
    "/inheritance:r",
    "/grant:r",
    `*${SID}:(OI)(CI)F`,
  ]);
});

test("Windows: a failed icacls call, a bad SID or a wider ACL read back fails closed", async () => {
  const target = "C:\\x\\cred.json";
  const ok = `${target} DESKTOP\\me:(F)\r\n\r\n`;
  const grantFails = fakeWindows(ok, (_file, args) => args.includes("/grant:r"));
  await assert.rejects(restrictToOwner(target, "file", grantFails.options), OwnerOnlyAclError);
  const resetFails = fakeWindows(ok, (_file, args) => args.includes("/reset"));
  await assert.rejects(restrictToOwner(target, "file", resetFails.options), OwnerOnlyAclError);
  assert.ok(!resetFails.calls.some((c) => c.args.includes("/grant:r")), "stops at the first failure");
  const wider = fakeWindows(`${target} DESKTOP\\me:(F)\r\n         Everyone:(R)\r\n\r\n`);
  await assert.rejects(restrictToOwner(target, "file", wider.options), OwnerOnlyAclError);
  const badSid: AclCommandRunner = async () => '"desktop\\me","not-a-sid"';
  await assert.rejects(
    restrictToOwner(target, "file", { platform: "win32", run: badSid, systemRoot: ROOT }),
    OwnerOnlyAclError,
  );
});

test("the read back accepts only one full-control entry of the right kind", () => {
  assert.equal(isOwnerOnlyListing("C:\\d D\\me:(OI)(CI)(F)\r\n\r\nok", "dir"), true);
  assert.equal(isOwnerOnlyListing("C:\\d D\\me:(F)\r\n\r\nok", "dir"), false);
  assert.equal(isOwnerOnlyListing("C:\\f D\\me:(I)(F)\r\n\r\n", "file"), false);
  assert.equal(isOwnerOnlyListing("C:\\f D\\me:(RX)\r\n\r\n", "file"), false);
  assert.equal(isOwnerOnlyListing("\r\n", "file"), false);
});

test("POSIX: folders 0700 and files 0600", async (t) => {
  if (process.platform === "win32") return t.skip("POSIX modes");
  const dir = await mkdtemp(join(tmpdir(), "owner-only-"));
  try {
    const store = new FileCursorCredentialStore(join(dir, "nested", "cred.json"));
    await store.save({ version: 1, backendUrl: "https://api2.cursor.sh", apiKey: "k", createdAtMs: 1 });
    assert.equal((await stat(join(dir, "nested"))).mode & 0o777, 0o700);
    assert.equal((await stat(join(dir, "nested", "cred.json"))).mode & 0o777, 0o600);
    await restrictToOwner(join(dir, "nested", "cred.json"), "file", { platform: "linux" });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("a credential is never written when its file cannot be made owner-only", async () => {
  const dir = await mkdtemp(join(tmpdir(), "owner-only-"));
  try {
    const path = join(dir, "cred.json");
    const kinds: string[] = [];
    const store = new FileCursorCredentialStore(path, async (_target, kind) => {
      kinds.push(kind);
      if (kind === "file") throw new OwnerOnlyAclError("denied");
    });
    await assert.rejects(
      store.save({ version: 1, backendUrl: "https://api2.cursor.sh", apiKey: "SECRET", createdAtMs: 1 }),
      /Could not save the Cursor sign-in/,
    );
    assert.deepEqual(kinds, ["dir", "file"]);
    assert.deepEqual(await readdir(dir), [], "no credential and no temp file left");
    const dirFails = new FileCursorCredentialStore(path, async () => {
      throw new OwnerOnlyAclError("denied");
    });
    await assert.rejects(
      dirFails.save({ version: 1, backendUrl: "https://api2.cursor.sh", apiKey: "SECRET", createdAtMs: 1 }),
    );
    assert.deepEqual(await readdir(dir), []);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
