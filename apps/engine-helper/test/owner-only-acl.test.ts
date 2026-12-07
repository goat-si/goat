import assert from "node:assert/strict";
import { mkdtemp, readdir, readFile, rename, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { FileCursorCredentialStore } from "../src/engines/cursor/credentialStore.ts";
import {
  type AclCommandRunner,
  foreignSids,
  isOwnerOnlySddl,
  OwnerOnlyAclError,
  type OwnerOnlyOptions,
  ownerOnlyIcaclsArgs,
  type PathIdentity,
  restrictToOwner,
} from "../src/ownerOnlyAcl.ts";

const SID = "S-1-5-21-1111111111-2222222222-3333333333-1001";
const ROOT = "C:\\Windows";
const WHOAMI = join(ROOT, "System32", "whoami.exe");
const ICACLS = join(ROOT, "System32", "icacls.exe");
const CREDENTIAL = { version: 1 as const, backendUrl: "https://api2.cursor.sh", apiKey: "SECRET", createdAtMs: 1 };

interface FakeWindows {
  /** What each `icacls /save` reads back, in order (the last one repeats). */
  readonly sddl?: string | string[];
  readonly failOn?: (args: ReadonlyArray<string>) => boolean;
  readonly identities?: PathIdentity[];
}

/** A Windows stand-in: whoami prints SID, icacls /save writes `sddl` (UTF-16LE, as icacls does). */
function fakeWindows(fake: FakeWindows, tempRoot: string) {
  const calls: Array<{ file: string; args: ReadonlyArray<string> }> = [];
  const identities = [...(fake.identities ?? [{ isLink: false, ino: 7n }, { isLink: false, ino: 7n }])];
  const saves = Array.isArray(fake.sddl) ? [...fake.sddl] : [fake.sddl ?? `D:PAI(A;;FA;;;${SID})`];
  const run: AclCommandRunner = async (file, args) => {
    calls.push({ file, args });
    if (fake.failOn?.(args)) throw Object.assign(new Error("exit 5"), { code: 5 });
    if (file === WHOAMI) return `"desktop\\me","${SID}"\r\n`;
    if (args[1] === "/save") {
      const sddl = saves.length > 1 ? saves.shift() : saves[0];
      const body = `cred.json\r\n${sddl}\r\n`;
      await writeFile(args[2] ?? "", Buffer.from(`\uFEFF${body}`, "utf16le"));
    }
    return "Successfully processed 1 files; Failed processing 0 files\r\n";
  };
  const options: OwnerOnlyOptions = {
    platform: "win32",
    run,
    systemRoot: ROOT,
    tempRoot,
    identify: async () => identities.shift() ?? { isLink: false, ino: 7n },
  };
  return { calls, options };
}

async function withTemp(body: (dir: string) => Promise<void>): Promise<void> {
  const dir = await mkdtemp(join(tmpdir(), "owner-only-"));
  try {
    await body(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

test("Windows: icacls by absolute path on this SID, never widening, then the SDDL read back", async () => {
  await withTemp(async (temp) => {
    const target = "C:\\Users\\me\\AppData\\cursor\\cred.json";
    const { calls, options } = fakeWindows({}, temp);
    await restrictToOwner(target, "file", options);
    assert.deepEqual(
      calls.map((c) => [c.file, ...c.args.slice(0, 2)]),
      [
        [WHOAMI, "/user", "/fo"],
        [ICACLS, target, "/inheritance:r"],
        [ICACLS, target, "/setowner"],
        [ICACLS, target, "/save"],
      ],
    );
    assert.ok(!calls.some((c) => c.args.includes("/reset")), "never resets to the parent's entries");
    assert.deepEqual(calls[1]?.args, [target, "/inheritance:r", "/grant:r", `*${SID}:F`]);
    assert.deepEqual(calls[2]?.args, [target, "/setowner", `*${SID}`]);
    assert.deepEqual(ownerOnlyIcaclsArgs("C:\\d", "dir", SID)[0], [
      "C:\\d",
      "/inheritance:r",
      "/grant:r",
      `*${SID}:(OI)(CI)F`,
    ]);
    assert.deepEqual(await readdir(temp), [], "the read back is removed");
  });
});

test("Windows: explicit entries for other accounts (a legacy grant) are removed, then read back again", async () => {
  await withTemp(async (temp) => {
    const target = "C:\\x\\cursor";
    const legacy = `D:PAI(A;OICI;FA;;;${SID})(A;OICI;FR;;;WD)(A;;0x1200a9;;;S-1-5-21-9-9-9-1002)(D;;FA;;;BU)`;
    const { calls, options } = fakeWindows({ sddl: [legacy, `D:PAI(A;OICI;FA;;;${SID})`] }, temp);
    await restrictToOwner(target, "dir", options);
    const remove = calls.find((c) => c.args[1] === "/remove");
    assert.deepEqual(remove?.args, [target, "/remove", "*S-1-1-0", "*S-1-5-21-9-9-9-1002", "*S-1-5-32-545"]);
    assert.equal(calls.filter((c) => c.args[1] === "/save").length, 2);
    // Still wider after the removal: fails closed.
    await assert.rejects(
      restrictToOwner(target, "dir", fakeWindows({ sddl: [legacy, legacy] }, temp).options),
      OwnerOnlyAclError,
    );
    // An account icacls cannot be told about (unknown alias): fails closed, nothing removed blindly.
    const unknown = fakeWindows({ sddl: `D:PAI(A;;FA;;;${SID})(A;;FR;;;ZZ)` }, temp);
    await assert.rejects(restrictToOwner(target, "file", unknown.options), OwnerOnlyAclError);
    assert.ok(!unknown.calls.some((c) => c.args[1] === "/remove"));
  });
});

test("foreignSids names every other account and refuses unknown aliases", () => {
  assert.deepEqual(foreignSids(`D:PAI(A;;FA;;;${SID})`, SID), []);
  assert.deepEqual(foreignSids(`D:AI(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;FA;;;${SID})`, SID), [
    "*S-1-5-18",
    "*S-1-5-32-544",
  ]);
  assert.equal(foreignSids("D:(A;;FA;;;QQ)", SID), undefined);
});

test("Windows: a failed call, a bad SID, a wider ACL, a link or a swap fails closed", async () => {
  await withTemp(async (temp) => {
    const target = "C:\\x\\cred.json";
    const rejects = (options: OwnerOnlyOptions, kind: "file" | "dir" = "file") =>
      assert.rejects(restrictToOwner(target, kind, options), OwnerOnlyAclError);
    await rejects(fakeWindows({ failOn: (a) => a.includes("/grant:r") }, temp).options);
    const ownerFails = fakeWindows({ failOn: (a) => a.includes("/setowner") }, temp);
    await rejects(ownerFails.options);
    assert.ok(!ownerFails.calls.some((c) => c.args.includes("/save")), "stops at the first failure");
    await rejects(fakeWindows({ failOn: (a) => a.includes("/save") }, temp).options);
    await rejects(fakeWindows({ sddl: `D:PAI(A;;FA;;;${SID})(A;;FR;;;WD)` }, temp).options);
    await rejects(fakeWindows({ sddl: `D:AI(A;;FA;;;${SID})` }, temp).options);
    await rejects(fakeWindows({ sddl: "D:PAI(A;;FA;;;S-1-5-21-9-9-9-500)" }, temp).options);
    await rejects(fakeWindows({ sddl: `D:PAI(A;;FA;;;${SID})` }, temp).options, "dir");
    const link = fakeWindows({ identities: [{ isLink: true, ino: 7n }] }, temp);
    await rejects(link.options);
    assert.ok(!link.calls.some((c) => c.file === ICACLS), "a link is never touched");
    await rejects(
      fakeWindows({ identities: [{ isLink: false, ino: 7n }, { isLink: false, ino: 8n }] }, temp).options,
    );
    const badSid: AclCommandRunner = async () => '"desktop\\me","not-a-sid"';
    await rejects({ platform: "win32", run: badSid, systemRoot: ROOT, tempRoot: temp });
    assert.deepEqual(await readdir(temp), []);
  });
});

test("the SDDL read back accepts only the exact owner-only descriptor", () => {
  assert.equal(isOwnerOnlySddl(`D:PAI(A;OICI;FA;;;${SID})`, "dir", SID), true);
  assert.equal(isOwnerOnlySddl(`O:${SID}D:P(A;;0x1f01ff;;;${SID})`, "file", SID), true);
  assert.equal(isOwnerOnlySddl(`O:BAD:P(A;;FA;;;${SID})`, "file", SID), false);
  assert.equal(isOwnerOnlySddl(`D:PAI(A;OICIID;FA;;;${SID})`, "dir", SID), false);
  assert.equal(isOwnerOnlySddl(`D:PAI(A;;FR;;;${SID})`, "file", SID), false);
  assert.equal(isOwnerOnlySddl(`D:PAI(D;;FA;;;${SID})`, "file", SID), false);
  assert.equal(isOwnerOnlySddl(`D:PAI`, "file", SID), false);
  assert.equal(isOwnerOnlySddl("", "file", SID), false);
});

test("POSIX: folders 0700 and files 0600", async (t) => {
  if (process.platform === "win32") return t.skip("POSIX modes");
  await withTemp(async (dir) => {
    const store = new FileCursorCredentialStore(join(dir, "nested", "cred.json"));
    await store.save(CREDENTIAL);
    assert.equal((await stat(join(dir, "nested"))).mode & 0o777, 0o700);
    assert.equal((await stat(join(dir, "nested", "cred.json"))).mode & 0o777, 0o600);
    assert.equal((await store.load())?.apiKey, "SECRET");
  });
});

test("a credential is never written when its file cannot be made owner-only", async () => {
  await withTemp(async (dir) => {
    const path = join(dir, "cred.json");
    const kinds: string[] = [];
    const store = new FileCursorCredentialStore(path, async (_target, kind) => {
      kinds.push(kind);
      if (kind === "file") throw new OwnerOnlyAclError("denied");
    });
    await assert.rejects(store.save(CREDENTIAL), /Could not save the Cursor sign-in/);
    assert.deepEqual(kinds, ["dir", "file"]);
    assert.deepEqual(await readdir(dir), [], "no credential and no temp file left");
    const dirFails = new FileCursorCredentialStore(path, async () => {
      throw new OwnerOnlyAclError("denied");
    });
    await assert.rejects(dirFails.save(CREDENTIAL));
    assert.deepEqual(await readdir(dir), []);
  });
});

test("an older credential is secured before it is read, and not used when it cannot be", async () => {
  await withTemp(async (dir) => {
    const path = join(dir, "cred.json");
    await new FileCursorCredentialStore(path).save(CREDENTIAL);
    const secured: string[] = [];
    const store = new FileCursorCredentialStore(path, async (target, kind) => {
      secured.push(`${kind}:${target}`);
    });
    assert.equal((await store.load())?.apiKey, "SECRET");
    assert.deepEqual(secured, [`dir:${dir}`, `file:${path}`]);
    const refused = new FileCursorCredentialStore(path, async () => {
      throw new OwnerOnlyAclError("denied");
    });
    assert.equal(await refused.load(), undefined);
    const missing = new FileCursorCredentialStore(join(dir, "none.json"), async () => {
      throw new Error("not called for a missing file");
    });
    assert.equal(await missing.load(), undefined);
  });
});

test("a temp file swapped while it is secured never receives the credential", async () => {
  await withTemp(async (dir) => {
    const path = join(dir, "cred.json");
    const store = new FileCursorCredentialStore(path, async (target, kind) => {
      if (kind !== "file") return;
      // Someone moves the secured file away and puts another at its name.
      await rename(target, `${target}.moved`);
      await writeFile(target, "");
    });
    await assert.rejects(store.save(CREDENTIAL), /Could not save the Cursor sign-in/);
    for (const name of await readdir(dir)) {
      assert.ok(!(await readFile(join(dir, name), "utf8")).includes("SECRET"), name);
    }
    assert.ok(!(await readdir(dir)).includes("cred.json"));
  });
});
