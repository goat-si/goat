import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  isDiskFullError,
  writeFileAtomicGraceful,
  type GracefulWriteFs,
} from "./enospcFallback.ts";

describe("ENOSPC disk-full graceful fallback", () => {
  it("classifies ENOSPC, EDQUOT, and disk-full messages", () => {
    assert.equal(isDiskFullError(Object.assign(new Error("no space"), { code: "ENOSPC" })), true);
    assert.equal(isDiskFullError(Object.assign(new Error("quota"), { code: "EDQUOT" })), true);
    assert.equal(isDiskFullError(new Error("write failed: No space left on device")), true);
    assert.equal(isDiskFullError(Object.assign(new Error("perm"), { code: "EACCES" })), false);
  });

  it("cleans up .tmp file and returns non-throwing diskFull result on ENOSPC, with rate-limited callback", () => {
    const unlinked: string[] = [];
    const notices: unknown[] = [];
    let clock = 1_000_000;
    const fakeFs: GracefulWriteFs = {
      mkdirSync() {},
      writeFileSync() {
        throw Object.assign(new Error("ENOSPC: no space left on device"), { code: "ENOSPC" });
      },
      renameSync() {},
      unlinkSync(p) {
        unlinked.push(p);
      },
    };

    const first = writeFileAtomicGraceful("/data/window-state.json", "{}", {
      fs: fakeFs,
      pid: 42,
      now: () => clock,
      onDiskFull: (e) => notices.push(e),
    });
    assert.equal(first.ok, false);
    assert.equal(first.diskFull, true);
    assert.deepEqual(unlinked, ["/data/window-state.json.42.tmp"]);
    assert.equal(notices.length, 1);

    // Within cooldown: does not spam logs
    clock += 10_000;
    const second = writeFileAtomicGraceful("/data/window-state.json", "{}", {
      fs: fakeFs,
      pid: 42,
      now: () => clock,
      onDiskFull: (e) => notices.push(e),
    });
    assert.equal(second.diskFull, true);
    assert.equal(notices.length, 1);

    // After cooldown: notifies again
    clock += 60_000;
    writeFileAtomicGraceful("/data/window-state.json", "{}", {
      fs: fakeFs,
      pid: 42,
      now: () => clock,
      onDiskFull: (e) => notices.push(e),
    });
    assert.equal(notices.length, 2);
  });

  it("still rethrows non-disk-full errors such as EACCES after .tmp cleanup", () => {
    const unlinked: string[] = [];
    const fakeFs: GracefulWriteFs = {
      mkdirSync() {},
      writeFileSync() {
        throw Object.assign(new Error("EACCES: permission denied"), { code: "EACCES" });
      },
      renameSync() {},
      unlinkSync(p) {
        unlinked.push(p);
      },
    };
    assert.throws(
      () => writeFileAtomicGraceful("/data/window-state.json", "{}", { fs: fakeFs, pid: 7 }),
      /EACCES/,
    );
    assert.deepEqual(unlinked, ["/data/window-state.json.7.tmp"]);
  });
});
