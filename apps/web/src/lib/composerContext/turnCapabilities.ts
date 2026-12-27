import {
  TURN_CAPABILITIES,
  type CapabilityContextApp,
  type CapabilityContextRecord,
  type TurnCapability,
} from "@goat2/contracts";

import { collectComposerContextReferences, toKindScopedComposerContextId } from "./composerContextReferences.ts";
import { appContextId, appIdForContextId, capabilityRecordApp } from "@goat2/client/runtime/shared/appContextId";

export {
  APP_CONTEXT_ID_MAX_BYTES,
  appIdFitsContextId,
  appIdForContextId,
  capabilityRecordApp,
} from "@goat2/client/runtime/shared/appContextId";

/** The chip text for `@computer` and `@browser`, the same on every client. */
export const TURN_CAPABILITY_LABEL: Record<TurnCapability, string> = {
  "computer-use": "Computer",
  browser: "Browser",
};

export function turnCapabilityContextRecord(capability: TurnCapability): CapabilityContextRecord {
  return {
    version: 1,
    kind: "capability",
    // One record per capability: a second chip for the same capability shares it.
    contextId: toKindScopedComposerContextId("capability", capability),
    label: TURN_CAPABILITY_LABEL[capability],
    capability,
  };
}

/**
 * The chip for `@Finder`: computer use for this turn, aimed at one app. The app travels in the
 * context id itself (`app_<hex id>`), so a draft keeps no record for it and the chip survives a
 * copy or a reload like `@computer` does. Throws for an id that does not fit.
 */
export function appCapabilityContextRecord(app: CapabilityContextApp): CapabilityContextRecord {
  return {
    version: 1,
    kind: "capability",
    contextId: appContextId(app.id),
    label: app.name.slice(0, 200),
    capability: "computer-use",
    app: { id: app.id, name: app.name.slice(0, 200) },
  };
}

/** The capability a chip's context id names, or undefined for any other id. */
export function turnCapabilityForContextId(contextId: string): TurnCapability | undefined {
  if (appIdForContextId(contextId) !== undefined) return "computer-use";
  return TURN_CAPABILITIES.find(
    (capability) => turnCapabilityContextRecord(capability).contextId === contextId,
  );
}

/**
 * The capability records a composer's text refers to. A capability chip carries nothing beyond
 * its id, so a client rebuilds the records from the text at send instead of keeping them in
 * the draft.
 */
export function capabilityContextRecordsInText(text: string): CapabilityContextRecord[] {
  const capabilities = new Set<TurnCapability>();
  const apps = new Map<string, CapabilityContextRecord>();
  for (const occurrence of collectComposerContextReferences(text)) {
    if (occurrence.kind !== "capability") continue;
    const appId = appIdForContextId(occurrence.contextId);
    if (appId !== undefined) {
      // The chip's label is the app's name; the id is what the host's driver admits.
      if (!apps.has(occurrence.contextId))
        apps.set(
          occurrence.contextId,
          appCapabilityContextRecord({ id: appId, name: occurrence.label || appId }),
        );
      continue;
    }
    const capability = turnCapabilityForContextId(occurrence.contextId);
    if (capability !== undefined) capabilities.add(capability);
  }
  return [...[...capabilities].map(turnCapabilityContextRecord), ...apps.values()];
}
