import * as NodeFs from "node:fs";
import * as NodeOs from "node:os";
import * as NodePath from "node:path";
import { describe, expect, it } from "vitest";
import { stageUploadFiles, sweepOrphanUploadStaging } from "../src/uploadSecurity.ts";

describe("uploadSecurity", () => {
  it("sweeps old staging directories owned by dead processes, preserving live and fresh directories", async () => {
    const baseDir = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-sweep-test-"));
    try {
      const old = NodePath.join(baseDir, "goat2-bh-up-99999999-old");
      const live = NodePath.join(baseDir, `goat2-bh-up-${process.pid}-live`);
      const fresh = NodePath.join(baseDir, "goat2-bh-up-99999999-fresh");
      for (const dir of [old, live, fresh]) NodeFs.mkdirSync(dir);
      const nowMs = Date.now();
      for (const dir of [old, live]) NodeFs.utimesSync(dir, new Date(nowMs - 21 * 60_000), new Date(nowMs - 21 * 60_000));
      await sweepOrphanUploadStaging({ baseDir, nowMs });
      expect(NodeFs.existsSync(old)).toBe(false);
      expect(NodeFs.existsSync(live)).toBe(true);
      expect(NodeFs.existsSync(fresh)).toBe(true);
    } finally { NodeFs.rmSync(baseDir, { recursive: true, force: true }); }
  });
  it("fails closed when allowedRoots is missing or empty, and allows regular files strictly inside root", () => {
    const tmpRoot = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-bh-upload-sec-"));
    const outsideDir = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-bh-upload-out-"));
    try {
      const subDir = NodePath.join(tmpRoot, "nested");
      NodeFs.mkdirSync(subDir, { recursive: true });
      const goodFile = NodePath.join(subDir, "report.txt");
      NodeFs.writeFileSync(goodFile, "ok");
      const outsideFile = NodePath.join(outsideDir, "secret.txt");
      NodeFs.writeFileSync(outsideFile, "top-secret");

      // Empty or undefined roots -> always refused (fail closed)
      expect(stageUploadFiles([goodFile], undefined)).toEqual({ ok: false, reason: "params_not_allowed" });
      expect(stageUploadFiles([goodFile], [])).toEqual({ ok: false, reason: "params_not_allowed" });

      // Regular file inside authorized root -> staged with its bytes
      const ok = stageUploadFiles([goodFile], [tmpRoot]);
      expect(ok.ok).toBe(true);
      if (ok.ok) {
        try {
          expect(ok.stagedFiles.map((file) => NodeFs.readFileSync(file, "utf8"))).toEqual(["ok"]);
        } finally {
          ok.cleanup();
        }
      }

      // File outside authorized root -> refused
      expect(stageUploadFiles([outsideFile], [tmpRoot])).toEqual({ ok: false, reason: "params_not_allowed" });

      // Traversal via .. -> refused
      const traversal = `${tmpRoot}/nested/../../${NodePath.basename(outsideDir)}/secret.txt`;
      expect(stageUploadFiles([traversal], [tmpRoot])).toEqual({ ok: false, reason: "params_not_allowed" });

      // Relative path, directory, nonexistent -> refused
      expect(stageUploadFiles(["nested/report.txt"], [tmpRoot])).toEqual({ ok: false, reason: "params_not_allowed" });
      expect(stageUploadFiles([subDir], [tmpRoot])).toEqual({ ok: false, reason: "params_not_allowed" });
      expect(stageUploadFiles([NodePath.join(tmpRoot, "missing.txt")], [tmpRoot])).toEqual({
        ok: false,
        reason: "params_not_allowed",
      });
    } finally {
      NodeFs.rmSync(tmpRoot, { recursive: true, force: true });
      NodeFs.rmSync(outsideDir, { recursive: true, force: true });
    }
  });

  it("refuses leaf symlinks and intermediate directory symlinks (O_NOFOLLOW containment)", () => {
    const tmpRoot = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-bh-upload-sym-"));
    const outsideDir = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-bh-upload-sym-out-"));
    try {
      const realInside = NodePath.join(tmpRoot, "inside.txt");
      NodeFs.writeFileSync(realInside, "inside");
      const realOutside = NodePath.join(outsideDir, "passwd.txt");
      NodeFs.writeFileSync(realOutside, "secret");

      // Symlink inside root pointing outside root
      const escapeLink = NodePath.join(tmpRoot, "escape.txt");
      NodeFs.symlinkSync(realOutside, escapeLink);
      expect(stageUploadFiles([escapeLink], [tmpRoot])).toEqual({ ok: false, reason: "params_not_allowed" });

      // Symlink inside root pointing to another file inside root (O_NOFOLLOW rejects all symlinks below root)
      const internalLink = NodePath.join(tmpRoot, "alias.txt");
      NodeFs.symlinkSync(realInside, internalLink);
      expect(stageUploadFiles([internalLink], [tmpRoot])).toEqual({ ok: false, reason: "params_not_allowed" });

      // Intermediate directory symlink pointing outside root
      const dirLink = NodePath.join(tmpRoot, "linked-dir");
      NodeFs.symlinkSync(outsideDir, dirLink);
      expect(stageUploadFiles([NodePath.join(dirLink, "passwd.txt")], [tmpRoot])).toEqual({
        ok: false,
        reason: "params_not_allowed",
      });
    } finally {
      NodeFs.rmSync(tmpRoot, { recursive: true, force: true });
      NodeFs.rmSync(outsideDir, { recursive: true, force: true });
    }
  });

  it("stages verified bytes from the open O_NOFOLLOW fd so post-check workspace swaps cannot leak outside files", () => {
    const tmpRoot = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-bh-upload-stage-"));
    const outsideDir = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-bh-upload-stage-out-"));
    try {
      const goodFile = NodePath.join(tmpRoot, "invoice.txt");
      NodeFs.writeFileSync(goodFile, "authorized-contents");
      const outsideSecret = NodePath.join(outsideDir, "secret.txt");
      NodeFs.writeFileSync(outsideSecret, "TOP-SECRET-OUTSIDE");

      const staged = stageUploadFiles([goodFile], [tmpRoot]);
      expect(staged.ok).toBe(true);
      if (!staged.ok) return;

      try {
        // Simulate a concurrent workspace TOCTOU swap right after validation: replace file with symlink to outside secret
        NodeFs.unlinkSync(goodFile);
        NodeFs.symlinkSync(outsideSecret, goodFile);

        const stagedFile = staged.stagedFiles[0] ?? "";
        expect(NodePath.basename(stagedFile)).toBe("invoice.txt");
        expect(NodeFs.readFileSync(stagedFile, "utf8")).toBe("authorized-contents");
        if (process.platform !== "win32") {
          const dirMode = NodeFs.statSync(NodePath.dirname(stagedFile)).mode & 0o777;
          expect(dirMode).toBe(0o700);
        }
      } finally {
        staged.cleanup();
      }
      expect(NodeFs.existsSync(staged.stagedFiles[0] ?? "")).toBe(false);
    } finally {
      NodeFs.rmSync(tmpRoot, { recursive: true, force: true });
      NodeFs.rmSync(outsideDir, { recursive: true, force: true });
    }
  });
});
