// @goat2/features: the compile-time feature manifest contract (P15-10). Apps list their features as static manifests
// (apps/web/src/slot-features/<name>/manifest.ts), scripts/generate-feature-index.ts collects them into a generated index,
// and the app's slot host renders each registration. Pure: no React, no DOM, no dependencies.
export {
  FEATURE_SURFACES,
  SLOT_CARDINALITY,
  SLOT_IDS,
  isSlotId,
  type FeatureBudget,
  type FeatureManifest,
  type FeatureModule,
  type FeatureRequirements,
  type FeatureSlotRegistration,
  type FeatureSurface,
  type FeatureSurfaces,
  type SlotCardinality,
  type SlotId,
} from "./manifest.ts";
export { parseWhen, whenMatches, type WhenClause, type WhenContext } from "./when.ts";
export { selectForSlot, slotRegistrations, slotTable, type ManifestLike, type SlotRegistrationEntry } from "./slots.ts";
export { gateFeature, type FeatureGate, type HostHello } from "./gate.ts";
export { validateFeatureManifest, type ManifestValidationOptions } from "./validate.ts";
