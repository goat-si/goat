import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as os from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  createDesktopMemtrace,
  DESKTOP_MEMTRACE_FILE,
  desktopMemtraceEnabled,
  redactMemtraceField,
} from "./memtrace.ts";

describe("desktop memtrace", () => {
  it("writes redacted 0600 NDJSON when enabled and refuses symlinks", () => {
    const dir = fs.mkdtempSync(join(os.tmpdir(), "goat2-memtrace-on-"));
    try {
      assert.equal(desktopMemtraceEnabled({ GOAT2_MEMTRACE: "1" }), true);
      assert.equal(desktopMemtraceEnabled({ GOAT2_MEMTRACE: "0" }), false);
      assert.ok(!redactMemtraceField("Bearer sk-abcdefghijklmnop").includes("sk-abcdef"));

      const trace = createDesktopMemtrace({
        enabled: true,
        dataDir: dir,
        schedule: false,
        now: () => 1_700_000_000_000,
        readMemory: () => ({ rss: 300_000_000, heapUsed: 100_000_000 }),
      });
      assert.equal(
        trace.recordEvent("watchdog\nreclaim", "token=ghp_1234567890abcdef123456"),
        true,
      );
      const filePath = join(dir, DESKTOP_MEMTRACE_FILE);
      const content = fs.readFileSync(filePath, "utf8");
      assert.ok(!content.includes("ghp_1234567890"));
      assert.ok(content.includes("watchdog reclaim"));
      if (process.platform !== "win32") {
        assert.equal(fs.statSync(filePath).mode & 0o777, 0o600);
      }

      if (process.platform !== "win32") {
        fs.unlinkSync(filePath);
        const victim = join(dir, "victim.txt");
        fs.writeFileSync(victim, "keep", "utf8");
        fs.symlinkSync(victim, filePath);
        assert.equal(trace.recordEvent("symlink-test"), false);
        assert.equal(fs.readFileSync(victim, "utf8"), "keep");
      }
      trace.dispose();
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
