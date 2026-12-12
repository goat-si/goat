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
  budget: { entryBytes: 0, chunkGzipMax: 18_500, idleTimers: 0 },
} satisfies WebFeatureManifest;
