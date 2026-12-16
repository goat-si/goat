// The public, renderer-independent entry point. Keep internal segment projection
// helpers private to the package so both renderers consume the same timeline.
export type * from "./types.ts";
export {
  normalizeDisplay,
  joinSegments,
  detectLang,
  keepAllForDisplay,
  tailForPill,
} from "./normalize.ts";
export { createLiveTimeline, reduceLiveTimeline, nextFlushAtMs } from "./reduce.ts";
export { adaptLegacyLiveEvent, type LegacyLiveEvent } from "./legacy.ts";
export { legacyActivity, workToLiveActivity } from "./activity.ts";
export { liveTranscriptFixtures } from "./fixtures.ts";
