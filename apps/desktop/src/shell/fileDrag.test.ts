import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { executeFileDrag, validateFileDragPath, type DragIconLike } from "./fileDrag.ts";

const makeIcon = (label: string, empty = false): DragIconLike & { readonly label: string } => ({
  label,
  isEmpty: () => empty,
});

describe("fileDrag", () => {
  it("validates file drag paths per platform", () => {
    assert.equal(validateFileDragPath("/Users/jun/report.pdf", "darwin"), "/Users/jun/report.pdf");
    assert.equal(validateFileDragPath("relative/file.txt", "darwin"), null);
    assert.equal(validateFileDragPath("//network/share/file.txt", "darwin"), null);
    assert.equal(validateFileDragPath("/Users/jun/\0bad", "darwin"), null);
    assert.equal(validateFileDragPath("/Users/jun/line\nbreak.txt", "darwin"), null);
    assert.equal(validateFileDragPath("/Users/jun/tab\tfile.txt", "darwin"), null);
    assert.equal(validateFileDragPath("/Users/jun/del\x7ffile.txt", "darwin"), null);
    assert.equal(validateFileDragPath("   ", "darwin"), null);
    assert.equal(validateFileDragPath("C:\\Users\\jun\\file.txt", "win32"), "C:\\Users\\jun\\file.txt");
    assert.equal(validateFileDragPath("D:/Users/jun/file.txt", "win32"), "D:/Users/jun/file.txt");
    assert.equal(validateFileDragPath("relative\\file.txt", "win32"), null);
    assert.equal(validateFileDragPath("\\\\server\\share\\file.txt", "win32"), null);
    assert.equal(validateFileDragPath("//server/share/file.txt", "win32"), null);
    assert.equal(validateFileDragPath("\\\\?\\C:\\Users\\jun\\file.txt", "win32"), null);
    assert.equal(validateFileDragPath("\\\\.\\COM1", "win32"), null);
    assert.equal(validateFileDragPath("C:relative\\file.txt", "win32"), null);
  });

  it("starts drag with realpath and OS icon for regular files", async () => {
    const started: Array<{ file: string; icon: DragIconLike & { label: string } }> = [];
    const ok = await executeFileDrag("/Users/jun/link.txt", {
      platform: "darwin",
      fs: {
        realpath: async () => "/Users/jun/real.txt",
        stat: async () => ({ isFile: () => true }),
      },
      getFileIcon: async () => makeIcon("os-icon"),
      fallbackIcon: () => makeIcon("fallback"),
      isSenderStillValid: () => true,
      startDrag: (item) => started.push(item),
    });

    assert.equal(ok, true);
    assert.equal(started.length, 1);
    assert.equal(started[0]!.file, "/Users/jun/real.txt");
    assert.equal(started[0]!.icon.label, "os-icon");
  });

  it("falls back to fallback icon when getFileIcon throws or returns empty", async () => {
    const started: Array<{ file: string; icon: DragIconLike & { label: string } }> = [];
    const okEmpty = await executeFileDrag("/Users/jun/a.txt", {
      platform: "darwin",
      fs: {
        realpath: async (p) => p,
        stat: async () => ({ isFile: () => true }),
      },
      getFileIcon: async () => makeIcon("empty", true),
      fallbackIcon: () => makeIcon("fallback"),
      isSenderStillValid: () => true,
      startDrag: (item) => started.push(item),
    });
    const okThrow = await executeFileDrag("/Users/jun/b.txt", {
      platform: "darwin",
      fs: {
        realpath: async (p) => p,
        stat: async () => ({ isFile: () => true }),
      },
      getFileIcon: async () => {
        throw new Error("icon lookup failed");
      },
      fallbackIcon: () => makeIcon("fallback"),
      isSenderStillValid: () => true,
      startDrag: (item) => started.push(item),
    });

    assert.equal(okEmpty, true);
    assert.equal(okThrow, true);
    assert.deepEqual(
      started.map((entry) => entry.icon.label),
      ["fallback", "fallback"],
    );
  });

  it("refuses directories and stale senders", async () => {
    let dragged = false;
    const dirResult = await executeFileDrag("/Users/jun/folder", {
      platform: "darwin",
      fs: {
        realpath: async (p) => p,
        stat: async () => ({ isFile: () => false }),
      },
      getFileIcon: async () => makeIcon("icon"),
      fallbackIcon: () => makeIcon("fallback"),
      isSenderStillValid: () => true,
      startDrag: () => {
        dragged = true;
      },
    });
    const staleResult = await executeFileDrag("/Users/jun/file.txt", {
      platform: "darwin",
      fs: {
        realpath: async (p) => p,
        stat: async () => ({ isFile: () => true }),
      },
      getFileIcon: async () => makeIcon("icon"),
      fallbackIcon: () => makeIcon("fallback"),
      isSenderStillValid: () => false,
      startDrag: () => {
        dragged = true;
      },
    });

    assert.equal(dirResult, false);
    assert.equal(staleResult, false);
    assert.equal(dragged, false);
  });
});
