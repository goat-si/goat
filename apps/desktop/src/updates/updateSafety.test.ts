import assert from "node:assert/strict";
import { mkdtemp, mkdir, rm, utimes, writeFile, lstat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { assertUpdateWritable } from "./applyVerifiedUpdate.ts";
import { claimStagingDir, sweepSwapSiblings, STALE_STAGING_MS } from "./updateLeftovers.ts";

it("distinguishes read-only volumes from permission errors", async () => {
  for (const [code, id] of [["EROFS", "updateInstallReadOnlyVolume"], ["EACCES", "updateInstallNeedsAdmin"]] as const) {
    await assert.rejects(assertUpdateWritable("/app", async () => { throw Object.assign(new Error(code), { code }); }), { textId: id });
  }
});

it("sweeps only stale swap siblings when no helper or staging claim is active", async () => {
  const root = await mkdtemp(join(tmpdir(), "goat2-swap-sweep-"));
  try {
    const updates = join(root, "updates");
    const app = join(root, "GOAT.app");
    await mkdir(updates);
    const names = [".GOAT.app.goat2-update-new-ab12", ".GOAT.app.goat2-update-old-ab12", ".GOAT.app.goat2-update-new-ff", "GOAT.app.previous-ab12", ".GOAT.app.goat2-update-old-nothex"];
    for (const name of names) { await mkdir(join(root, name)); await utimes(join(root, name), 1, 1); }
    await utimes(join(root, names[2]!), new Date(), new Date());
    const stage = join(updates, "staging-live");
    await mkdir(stage);
    await writeFile(join(stage, "helper.pid"), String(process.pid));
    assert.deepEqual(await sweepSwapSiblings(app, updates), []);
    await rm(join(stage, "helper.pid"));
    const release = await claimStagingDir(stage);
    assert.deepEqual(await sweepSwapSiblings(app, updates), []);
    release();
    await rm(stage, { recursive: true });
    assert.deepEqual((await sweepSwapSiblings(app, updates)).sort(), names.slice(0, 2).sort());
    for (const name of names.slice(2)) assert.ok(await lstat(join(root, name)));
    assert.ok(STALE_STAGING_MS > 0);
  } finally { await rm(root, { recursive: true, force: true }); }
});
