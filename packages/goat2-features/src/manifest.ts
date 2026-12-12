// The feature manifest contract. A manifest is data plus one static import: load() resolves the feature's own chunk,
// so the bundler splits every feature out of the entry and nothing is discovered or fetched at runtime.

/** Where a feature can render. The app shell hosts a slot by rendering its slot host there. */
export const SLOT_IDS = [
  "thread.sidePanel",
  "thread.stage",
  "composer.chip",
  "timeline.itemRenderer",
  "settings.section",
  "palette.command",
  "sidebar.section",
] as const;

export type SlotId = (typeof SLOT_IDS)[number];

export type SlotCardinality = "one" | "many";

/**
 * How many registrations one slot instance renders: "one" renders the first registration that matches (a panel, a
 * page, the renderer of one timeline item), "many" renders every match in order (chips, sections, commands).
 */
export const SLOT_CARDINALITY: Readonly<Record<SlotId, SlotCardinality>> = {
  "thread.sidePanel": "one",
  "thread.stage": "one",
  "timeline.itemRenderer": "one",
  "composer.chip": "many",
  "settings.section": "many",
  "palette.command": "many",
  "sidebar.section": "many",
};

export function isSlotId(value: unknown): value is SlotId {
  return typeof value === "string" && (SLOT_IDS as readonly string[]).includes(value);
}

export const FEATURE_SURFACES = ["desktop", "web", "mobile"] as const;

export type FeatureSurface = (typeof FEATURE_SURFACES)[number];

export interface FeatureSurfaces {
  readonly desktop?: true;
  readonly web?: true;
  readonly mobile?: true;
}

export interface FeatureSlotRegistration {
  readonly slot: SlotId;
  /** Lower renders first; 0 when absent. Ties break on the feature id. */
  readonly order?: number;
  /** A condition on the slot instance's context: "key" (set), "!key" (not set) or "key=value" (when.ts). */
  readonly when?: string;
}

export interface FeatureRequirements<Capability extends string = string> {
  /** Host capability flags that must all be on (on the web, host_status flags that are true). */
  readonly hostCapabilities: readonly Capability[];
  /** The lowest host contracts version the feature works with (host_status.contractsVersion; a host without it is 0). */
  readonly contractsMin: number;
}

export interface FeatureBudget {
  /** Bytes the feature adds to the app's entry closure: always 0, load() is its only way in. */
  readonly entryBytes: 0;
  /** Gzip bytes the feature's own chunk may reach (checked on the production build). */
  readonly chunkGzipMax: number;
  /** Timers the feature keeps running while nothing of it is on screen: always 0. */
  readonly idleTimers: 0;
  /** Wire scenarios (scripts/metrics/wire) that measure the feature's traffic. */
  readonly wireScenarios?: readonly string[];
}

/** What load() resolves: the feature's renderer for each slot it registers in (a component on the web). */
export interface FeatureModule<Slots extends Partial<Record<SlotId, unknown>> = Partial<Record<SlotId, unknown>>> {
  readonly slots: Slots;
}

export interface FeatureManifest<Module extends FeatureModule = FeatureModule, Capability extends string = string> {
  readonly id: `goat.${string}`;
  readonly manifestVersion: 1;
  readonly requires: FeatureRequirements<Capability>;
  readonly surfaces: FeatureSurfaces;
  readonly slots: readonly FeatureSlotRegistration[];
  readonly load: () => Promise<{ readonly default: Module }>;
  readonly budget: FeatureBudget;
}
