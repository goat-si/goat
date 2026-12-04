import assert from "node:assert/strict";
import { mkdir, mkdtemp, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { TEMP_REMOVE_ATTEMPTS, removeTempTree, type TempTreeRm } from "./temp-cleanup.ts";

function fsError(code: string, path: string): NodeJS.ErrnoException {
  const err: NodeJS.ErrnoException = new Error(`${code}: operation failed, unlink '${path}'`);
  err.code = code;
  return err;
}

function scriptedRm(codes: readonly (string | null)[]): { rm: TempTreeRm; calls: string[] } {
  const calls: string[] = [];
  const rm: TempTreeRm = async (path, options) => {
    assert.deepEqual(options, { recursive: true, force: true });
    calls.push(path);
    const code = codes[Math.min(calls.length - 1, codes.length - 1)];
    if (code !== null && code !== undefined) throw fsError(code, join(path, "hc.exe"));
  };
  return { rm, calls };
}

function recordingSleep(): { sleep: (ms: number) => Promise<void>; waits: number[] } {
  const waits: number[] = [];
  return { sleep: async (ms) => { waits.push(ms); }, waits };
}

const TREE = join(tmpdir(), "goat2-verify-windows-test");

describe("removeTempTree", () => {
  it("retries a Windows EPERM lock on a just-run binary and succeeds on the third call", async () => {
    const { rm, calls } = scriptedRm(["EPERM", "EPERM", null]);
    const { sleep, waits } = recordingSleep();
    await removeTempTree(TREE, { rm, sleep });
    assert.equal(calls.length, 3);
    assert.deepEqual(calls, [TREE, TREE, TREE]);
    assert.equal(waits.length, 2);
  });

  it("retries EBUSY and ENOTEMPTY as well", async () => {
    const { rm, calls } = scriptedRm(["EBUSY", "ENOTEMPTY", null]);
    const { sleep } = recordingSleep();
    await removeTempTree(TREE, { rm, sleep });
    assert.equal(calls.length, 3);
  });

  it("gives up after a bounded number of attempts with an error naming the path, code and attempts", async () => {
    const { rm, calls } = scriptedRm(["EPERM"]);
    const { sleep, waits } = recordingSleep();
    await assert.rejects(removeTempTree(TREE, { rm, sleep }), (err: unknown) => {
      assert.ok(err instanceof Error);
      assert.match(err.message, new RegExp(TREE.replaceAll("\\", "\\\\")));
      assert.match(err.message, /EPERM/u);
      assert.match(err.message, new RegExp(`after ${TEMP_REMOVE_ATTEMPTS} attempts`));
      assert.equal((err as NodeJS.ErrnoException).code, "EPERM");
      assert.ok(err.cause instanceof Error);
      return true;
    });
    assert.equal(calls.length, TEMP_REMOVE_ATTEMPTS);
    assert.equal(waits.length, TEMP_REMOVE_ATTEMPTS - 1);
    const total = waits.reduce((a, b) => a + b, 0);
    assert.ok(total > 0 && total <= 10_000, `total backoff ${total} ms must stay within 10 s`);
    assert.ok(waits.every((ms, i) => i === 0 || ms >= (waits[i - 1] ?? 0)), "backoff never shrinks");
  });

  it("does not retry an error that waiting cannot fix", async () => {
    const { rm, calls } = scriptedRm(["EACCES", null]);
    const { sleep, waits } = recordingSleep();
    await assert.rejects(removeTempTree(TREE, { rm, sleep }), (err: unknown) => {
      assert.ok(err instanceof Error);
      assert.match(err.message, /EACCES/u);
      assert.match(err.message, /after 1 attempt\b/u);
      return true;
    });
    assert.equal(calls.length, 1);
    assert.equal(waits.length, 0);
  });

  it("removes a real tree with the default rm, and a missing tree is not an error", async () => {
    const root = await mkdtemp(join(tmpdir(), "goat2-temp-cleanup-test-"));
    await mkdir(join(root, "goat2-host-windows-arm64"));
    await writeFile(join(root, "goat2-host-windows-arm64", "hc.exe"), "x");
    await removeTempTree(root);
    await assert.rejects(stat(root), { code: "ENOENT" });
    await removeTempTree(root);
  });
});
