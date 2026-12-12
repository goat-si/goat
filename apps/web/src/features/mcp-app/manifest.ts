// The MCP app frame: an MCP server's interactive app in a sandboxed iframe on its timeline row.
// scripts/generate-feature-index.ts reads this file without running it and copies it into
// apps/web/src/feature-slots/featureIndex.gen.ts.
import type { WebFeatureManifest } from "../../feature-sdk/slots.ts";

export const manifest = {
  id: "goat.mcp-app",
  manifestVersion: 1,
  requires: { hostCapabilities: [], contractsMin: 0 },
  surfaces: { desktop: true, web: true },
  slots: [{ slot: "timeline.itemRenderer", when: "item=mcp-app" }],
  load: () => import("./feature.tsx"),
  budget: { entryBytes: 0, chunkGzipMax: 12_000, idleTimers: 0 },
} satisfies WebFeatureManifest;
