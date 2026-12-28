import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";

import { checkDataDirWritable, dataDirProblemLine, dataDirProblemOf, type DataDirFs } from "./dataDirBootstrap.ts";

const failing = (code: string, at: "mkdir" | "write"): DataDirFs => ({
  mkdirSync: (path) => {
    if (at === "mkdir") throw Object.assign(new Error(code + ": cannot mkdir '" + path + "'"), { code, path });
  },
  writeFileSync: (path) => {
    if (at === "write") throw Object.assign(new Error(code + ": cannot open '" + path + "'"), { code, path });
  },
  rmSync: () => undefined,
});

describe("data folder check (#5639)", () => {
  it("takes a writable folder, makes its logs folder and leaves no probe behind", () => {
    const root = mkdtempSync(join(tmpdir(), "goat2-data-dir-"));
    try {
      const dataDir = join(root, "data");
      assert.equal(checkDataDirWritable({ dataDir, logsDir: join(dataDir, "logs"), pid: 42 }), null);
      assert.ok(existsSync(join(dataDir, "logs")));
      assert.deepEqual(readdirSync(dataDir), ["logs"]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses a read-only folder that exists (mkdir alone would succeed there)", { skip: process.platform === "win32" || process.getuid?.() === 0 }, () => {
    const root = mkdtempSync(join(tmpdir(), "goat2-data-dir-"));
    const dataDir = join(root, "readonly");
    try {
      checkDataDirWritable({ dataDir, logsDir: join(dataDir, "logs"), pid: 1 });
      chmodSync(dataDir, 0o555);
      chmodSync(join(dataDir, "logs"), 0o555);
      const problem = checkDataDirWritable({ dataDir, logsDir: join(dataDir, "logs"), pid: 2 });
      assert.equal(problem?.kind, "unwritable");
      assert.equal(problem?.code, "EACCES");
    } finally {
      chmodSync(dataDir, 0o755);
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("tells a full disk from a folder it may not write, and anything else from both", () => {
    for (const [code, kind] of [["EACCES", "unwritable"], ["EPERM", "unwritable"], ["EROFS", "unwritable"], ["ENOSPC", "full"], ["EDQUOT", "full"], ["EIO", "failed"]] as const) {
      const problem = checkDataDirWritable({ dataDir: "/data", logsDir: "/data/logs", pid: 3, fs: failing(code, code === "EROFS" ? "mkdir" : "write") });
      assert.equal(problem?.kind, kind, code);
      assert.equal(problem?.code, code);
    }
  });

  it("names the failing path, falls back to the data folder, and says it on one stderr line", () => {
    const problem = dataDirProblemOf(Object.assign(new Error("EACCES: permission denied, mkdir '/data/logs'"), { code: "EACCES", path: "/data/logs" }), "/data");
    assert.equal(problem.path, "/data/logs");
    assert.equal(dataDirProblemOf(new Error("odd"), "/data").path, "/data");
    const line = dataDirProblemLine(problem);
    assert.match(line, /^GOAT 2 cannot use its data folder \/data\/logs \(EACCES\): /);
    assert.ok(!line.includes("\n"));
    assert.equal(dataDirProblemLine({ kind: "refused", path: null, code: null, message: "why" }), "GOAT 2 cannot use its data folder: why");
    assert.ok(!dataDirProblemLine({ kind: "failed", path: "/a\nb", code: null, message: "x\r\ny" }).match(/[\r\n]/u));
  });
});
