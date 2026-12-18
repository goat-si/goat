import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  classifyLocalFileOpen,
  decideLocalFileOpenAction,
} from "./localFileOpenGuard.ts";

describe("localFileOpenGuard (Workstream 1d)", () => {
  it("classifies executables, Office macros, shortcuts, and POSIX +x files as reveal-only", () => {
    for (const file of [
      "/tmp/setup.exe",
      "/tmp/script.sh",
      "/tmp/run.command",
      "/tmp/install.msi",
      "/tmp/payload.ps1",
      "/tmp/report.docm",
      "/tmp/budget.xlsm",
      "/tmp/slides.pptm",
      "/tmp/link.lnk",
      "/tmp/site.url",
      "/tmp/app.desktop",
      "/tmp/bookmark.webloc",
    ]) {
      const verdict = classifyLocalFileOpen(file, { isFile: true, isDirectory: false, mode: 0o644 }, "linux");
      assert.equal(verdict.action, "reveal", `expected reveal for ${file}`);
    }

    // POSIX executable bit on an extensionless or .txt regular file must also reveal instead of launching
    const posixExec = classifyLocalFileOpen("/tmp/notes.txt", { isFile: true, isDirectory: false, mode: 0o755 }, "linux");
    assert.equal(posixExec.action, "reveal");
    assert.equal(posixExec.reason, "posix_executable_bit");

    // Non-executable plain text file is safe to open
    const plain = classifyLocalFileOpen("/tmp/notes.txt", { isFile: true, isDirectory: false, mode: 0o644 }, "linux");
    assert.equal(plain.action, "open");
  });

  it("rejects explicit userGesture === false and resolves symlinks before deciding open vs reveal", async () => {
    const fakeFs = {
      realpath: async (p: string) => (p === "/tmp/harmless.txt" ? "/tmp/evil.command" : p),
      stat: async () => ({ isFile: () => true, isDirectory: () => false, mode: 0o644 }),
    };

    await assert.rejects(
      () =>
        decideLocalFileOpenAction("/tmp/harmless.txt", {
          platform: "darwin",
          userGesture: false,
          fs: fakeFs,
        }),
      /user gesture/i,
    );

    const decision = await decideLocalFileOpenAction("/tmp/harmless.txt", {
      platform: "darwin",
      userGesture: true,
      fs: fakeFs,
    });
    assert.equal(decision.action, "reveal");
    assert.equal(decision.resolvedPath, "/tmp/evil.command");
  });
});
