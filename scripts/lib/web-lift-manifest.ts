// The files Stage 3 PR-6 moved out of the GOAT 1 lift folder into apps/web/src (apps/web/v1-lift-manifest.json, devlog
// 2026-12-11-stage3-pr6-flatten-web-v1). The ratchets read it where they read that folder's prefix before: lifted
// GOAT 1 files stay outside the code budget and the hardcoded-text gate, and the seam files keep their own counts.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

interface WebLiftManifest {
  readonly css: readonly string[];
  readonly lifted: readonly string[];
  readonly seam: readonly string[];
}

/** apps/web/v1-lift-manifest.json, the list postcss.config.js and apps/web/scripts/check-web-flat.mjs read too. */
export const WEB_LIFT_MANIFEST = "apps/web/v1-lift-manifest.json";

const manifest = JSON.parse(
  NodeFS.readFileSync(NodePath.join(NodePath.dirname(fileURLToPath(import.meta.url)), "../..", WEB_LIFT_MANIFEST), "utf8"),
) as WebLiftManifest;
const repoPath = (file: string) => "apps/web/" + file;

/** Lifted GOAT 1 files (verbatim or adapted), repo-relative. */
export const LIFTED_WEB_FILES: ReadonlySet<string> = new Set(manifest.lifted.map(repoPath));
/** GOAT 2 seam files written around the lift, repo-relative. */
export const SEAM_WEB_FILES: ReadonlySet<string> = new Set(manifest.seam.map(repoPath));
