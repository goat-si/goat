// Which registrations a slot instance renders, and in what order. Pure, so the slot host, the codegen and the tests
// share one answer.
import { SLOT_CARDINALITY, SLOT_IDS, type FeatureSlotRegistration, type FeatureSurface, type FeatureSurfaces, type SlotId } from "./manifest.ts";
import { whenMatches, type WhenContext } from "./when.ts";

/** The parts of a manifest slot selection reads. */
export interface ManifestLike {
  readonly id: string;
  readonly surfaces: FeatureSurfaces;
  readonly slots: readonly FeatureSlotRegistration[];
}

export interface SlotRegistrationEntry<M extends ManifestLike> {
  readonly manifest: M;
  readonly registration: FeatureSlotRegistration;
}

function byOrderThenId<M extends ManifestLike>(a: SlotRegistrationEntry<M>, b: SlotRegistrationEntry<M>): number {
  const order = (a.registration.order ?? 0) - (b.registration.order ?? 0);
  if (order !== 0) return order;
  return a.manifest.id < b.manifest.id ? -1 : a.manifest.id > b.manifest.id ? 1 : 0;
}

/** Every registration for `slot` on `surface` whose condition holds in `context`, by order and then id. */
export function slotRegistrations<M extends ManifestLike>(
  manifests: readonly M[],
  slot: SlotId,
  surface: FeatureSurface,
  context: WhenContext,
): SlotRegistrationEntry<M>[] {
  const out: SlotRegistrationEntry<M>[] = [];
  for (const manifest of manifests) {
    if (manifest.surfaces[surface] !== true) continue;
    for (const registration of manifest.slots) {
      if (registration.slot === slot && whenMatches(registration.when, context)) out.push({ manifest, registration });
    }
  }
  return out.sort(byOrderThenId);
}

/** What one slot instance renders: the first match for a "one" slot, every match for a "many" slot. */
export function selectForSlot<M extends ManifestLike>(
  manifests: readonly M[],
  slot: SlotId,
  surface: FeatureSurface,
  context: WhenContext,
): SlotRegistrationEntry<M>[] {
  const all = slotRegistrations(manifests, slot, surface, context);
  return SLOT_CARDINALITY[slot] === "one" ? all.slice(0, 1) : all;
}

/** The feature ids registered in each slot, by order and then id, whatever the surface or condition. */
export function slotTable(manifests: readonly ManifestLike[]): Record<SlotId, string[]> {
  const table = Object.fromEntries(SLOT_IDS.map((slot) => [slot, [] as string[]])) as Record<SlotId, string[]>;
  for (const slot of SLOT_IDS) {
    const entries: SlotRegistrationEntry<ManifestLike>[] = [];
    for (const manifest of manifests) {
      for (const registration of manifest.slots) if (registration.slot === slot) entries.push({ manifest, registration });
    }
    for (const entry of entries.sort(byOrderThenId)) {
      if (!table[slot].includes(entry.manifest.id)) table[slot].push(entry.manifest.id);
    }
  }
  return table;
}
