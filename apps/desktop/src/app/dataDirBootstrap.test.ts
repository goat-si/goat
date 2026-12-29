import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";

import { checkDataDirWritable, type DataDirFs } from "./dataDirBootstrap.ts";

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
});
