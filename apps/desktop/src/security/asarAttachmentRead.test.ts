import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { loadRawFsPromises, loadRawFsSync } from "../updates/rawFs.ts";
import { executeFileDrag } from "../shell/fileDrag.ts";

describe(".asar attachment reads via original-fs (Workstream 1f)", () => {
  it("loads original-fs promises and sync APIs under Electron and fails closed if absent", () => {
    const fakeRawPromises = { lstat: async () => ({}) };
    const fakeRawSync = { lstatSync: () => ({}), promises: fakeRawPromises };
    const loadedPromises = loadRawFsPromises("35.0.0", (id) => {
      assert.equal(id, "original-fs");
      return fakeRawSync;
    });
    assert.equal(loadedPromises, fakeRawPromises);

    const loadedSync = loadRawFsSync("35.0.0", (id) => {
      assert.equal(id, "original-fs");
      return fakeRawSync;
    });
    assert.equal(loadedSync, fakeRawSync);

    assert.throws(() => loadRawFsPromises("35.0.0", () => ({})), /original-fs/i);
    assert.throws(() => loadRawFsSync("35.0.0", () => ({})), /original-fs/i);
  });

  it("allows dragging an .asar attachment when original-fs reports it as a regular file", async () => {
    const dragged: string[] = [];
    const ok = await executeFileDrag("/tmp/bundle.asar", {
      platform: "linux",
      fs: {
        realpath: async (p) => p,
        stat: async () => ({ isFile: () => true }),
      },
      getFileIcon: async () => ({ isEmpty: () => false }),
      fallbackIcon: () => ({ isEmpty: () => false }),
      isSenderStillValid: () => true,
      startDrag: (item) => dragged.push(item.file),
    });
    assert.equal(ok, true);
    assert.deepEqual(dragged, ["/tmp/bundle.asar"]);
  });
});
