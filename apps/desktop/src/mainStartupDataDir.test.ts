// The real main.ts, started with a data folder it must not or cannot use. A throw while main.ts is evaluated comes before
// the #5639 dialog: Electron then stays open with no GOAT message.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { closeSync, constants, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { cleanHostTestEnv } from "./test-fixtures/cleanTestEnv.ts";

const MAIN = fileURLToPath(new URL("./main.ts", import.meta.url));
const ELECTRON = new URL("./test-fixtures/startupElectron.mjs", import.meta.url).href;

interface Startup {
  readonly code: number;
  /** True when main.ts went on to boot: it asked for the single-instance lock. */
  readonly lock: boolean;
  readonly dialogs: ReadonlyArray<{ readonly message: string; readonly detail: string }>;
  readonly copied: readonly string[];
  readonly userData: string;
  readonly stderr: string;
}

const roots: string[] = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

/** A scratch folder that also holds the run's home and temp folders. */
function scratch(): string {
  const root = mkdtempSync(join(tmpdir(), "goat2-main-startup-"));
  roots.push(root);
  mkdirSync(join(root, "home"));
  mkdirSync(join(root, "temp"));
  return root;
}

async function startMain(root: string, dataDir: string, extra: { readonly temp?: string; readonly env?: Record<string, string> } = {}): Promise<Startup> {
  const temp = extra.temp ?? join(root, "temp");
  const home = join(root, "home");
  const child = spawn(process.execPath, ["--import", ELECTRON, MAIN], {
    cwd: root,
    env: cleanHostTestEnv({ GOAT2_DATA_DIR: dataDir, HOME: home, USERPROFILE: home, TMPDIR: temp, TEMP: temp, TMP: temp, ...extra.env }),
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 60_000,
  });
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", (chunk) => void (stdout += String(chunk)));
  child.stderr.on("data", (chunk) => void (stderr += String(chunk)));
  const code = await new Promise((resolve, reject) => child.on("error", reject).on("close", resolve));
  assert.notEqual(stdout, "", "main.ts ended before Electron was ready (exit " + String(code) + "): " + stderr);
  const report = JSON.parse(stdout) as Omit<Startup, "stderr">;
  assert.equal(code, report.code);
  return { ...report, stderr };
}

describe("main.ts and its data folder", () => {
  for (const segment of ["backup.keychain-db", "app-firebase-adminsdk-prod", "da\u202Eta"]) {
    it("shows the startup error for a refused path and never creates or names it: " + segment.replace("\u202E", "<U+202E>"), async () => {
      const root = scratch();
      const run = await startMain(root, join(root, segment, "data"));
      assert.equal(run.lock, false);
      assert.equal(run.code, 78);
      assert.equal(run.dialogs.length, 1);
      assert.equal(run.dialogs[0]!.message, "GOAT can't use its data folder");
      assert.match(run.dialogs[0]!.detail, /GOAT2_DATA_DIR/u);
      assert.equal(run.copied.length, 1);
      assert.equal(existsSync(join(root, segment)), false, "the refused folder was created");
      assert.deepEqual(readdirSync(join(root, "temp")), [], "the run left files behind");
      assert.deepEqual(readdirSync(join(root, "home")), [], "Chromium used its default profile folder");
      for (const text of [run.dialogs[0]!.detail, run.copied[0]!, run.userData, run.stderr]) {
        assert.ok(!text.includes(segment), "the refused path was repeated: " + text);
      }
    });
  }

  it("writes nothing into a refused folder that already exists", async () => {
    const root = scratch();
    const refused = join(root, "backup.keychain-db");
    mkdirSync(refused);
    const run = await startMain(root, refused);
    assert.equal(run.code, 78);
    assert.equal(run.dialogs.length, 1);
    assert.deepEqual(readdirSync(refused), []);
  });

  // The temp folder and the refused folder can be one place under several names.
  for (const [name, layout] of [
    ["is inside it", (root: string) => ({ dataDir: join(root, "backup.keychain-db"), temp: join(root, "backup.keychain-db", "temp") })],
    ["is a link into it", (root: string) => {
      mkdirSync(join(root, "backup.keychain-db", "temp"), { recursive: true });
      symlinkSync(join(root, "backup.keychain-db", "temp"), join(root, "link"), "junction");
      return { dataDir: join(root, "backup.keychain-db"), temp: join(root, "link") };
    }],
    ["is the folder it links to", (root: string) => {
      mkdirSync(join(root, "clean"));
      symlinkSync(join(root, "clean"), join(root, "backup.keychain-db"), "junction");
      return { dataDir: join(root, "backup.keychain-db"), temp: join(root, "clean") };
    }],
  ] as const) {
    it("writes nothing into a refused folder when the temp folder " + name, async () => {
      const root = scratch();
      const { dataDir, temp } = layout(root);
      mkdirSync(temp, { recursive: true });
      const before = readdirSync(dataDir);
      const run = await startMain(root, dataDir, { temp });
      assert.equal(run.code, 78);
      assert.equal(run.dialogs.length, 1);
      assert.equal(existsSync(run.userData), false);
      assert.ok(!run.userData.startsWith(root), run.userData);
      assert.deepEqual(readdirSync(dataDir), before);
      assert.deepEqual(readdirSync(temp), []);
      assert.deepEqual(readdirSync(join(root, "home")), []);
    });
  }

  it("starts no bench run after a refusal", { skip: process.platform === "win32" }, async () => {
    const root = scratch();
    const refused = join(root, "backup.keychain-db");
    mkdirSync(refused);
    const marks = join(refused, "marks");
    execFileSync("mkfifo", [marks]);
    const reader = openSync(marks, constants.O_RDWR | constants.O_NONBLOCK);
    try {
      const run = await startMain(root, refused, { env: { GOAT2_BENCH: "1", GOAT2_BENCH_MARKS: marks } });
      assert.equal(run.code, 78);
      assert.throws(() => readSync(reader, Buffer.alloc(4096)), { code: "EAGAIN" }, "bench marks were written");
    } finally {
      closeSync(reader);
    }
  });

  it("shows the startup error for a folder that cannot be created", async () => {
    const root = scratch();
    writeFileSync(join(root, "file"), "not a folder");
    const dataDir = join(root, "file", "data");
    const run = await startMain(root, dataDir);
    assert.equal(run.lock, false);
    assert.equal(run.code, 78);
    assert.equal(run.dialogs.length, 1);
    assert.equal(run.dialogs[0]!.message, "GOAT can't use its data folder");
    assert.ok(run.dialogs[0]!.detail.startsWith(dataDir), run.dialogs[0]!.detail);
    assert.match(run.stderr, /^GOAT 2 cannot use its data folder /mu);
  });

  it("boots with a folder it can create, private and with the profile in it", async () => {
    const root = scratch();
    const dataDir = join(root, "data");
    const run = await startMain(root, dataDir);
    assert.equal(run.lock, true, run.stderr);
    assert.deepEqual(run.dialogs, []);
    assert.equal(run.userData, join(dataDir, "desktop"));
    assert.ok(existsSync(join(dataDir, "logs")));
    if (process.platform !== "win32") assert.equal(statSync(dataDir).mode & 0o777, 0o700);
  });
});
