// Bot Inspector: the bot chat's right panel (Activity, Library, Settings). scripts/generate-feature-index.ts reads this
// file without running it and copies it into apps/web/src/feature-slots/featureIndex.gen.ts.
import type { WebFeatureManifest } from "../../feature-sdk/slots.ts";

export const manifest = {
  id: "goat.bot-inspector",
  manifestVersion: 1,
  requires: { hostCapabilities: [], contractsMin: 0 },
  surfaces: { desktop: true, web: true },
  slots: [{ slot: "thread.sidePanel", when: "panel=bot" }],
  load: () => import("./feature.tsx"),
  budget: { entryBytes: 0, chunkGzipMax: 26_000, idleTimers: 0 },
} satisfies WebFeatureManifest;
