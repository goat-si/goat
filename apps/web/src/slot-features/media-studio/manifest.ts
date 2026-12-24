// Media Studio: the rail's Media page (gallery, prompt bar, providers). scripts/generate-feature-index.ts reads this file
// without running it and copies it into apps/web/src/feature-slots/featureIndex.gen.ts.
import type { WebFeatureManifest } from "../../feature-sdk/slots.ts";

export const manifest = {
  id: "goat.media-studio",
  manifestVersion: 1,
  requires: { hostCapabilities: [], contractsMin: 0 },
  surfaces: { desktop: true, web: true },
  slots: [{ slot: "thread.stage", when: "mode=media" }],
  load: () => import("./feature.tsx"),
  // 18_500 until the options stack (PR #7058): one Size decision, Quality, Format and Transparent chips, the model
  // picker, the Options sheet and per-option menus all render on open, so they belong in this chunk (17_545 B gzip at
  // the base, 22_532 B with them; the providers panel moved to its own lazy chunk to keep the rise to this).
  budget: { entryBytes: 0, chunkGzipMax: 23_000, idleTimers: 0 },
} satisfies WebFeatureManifest;
