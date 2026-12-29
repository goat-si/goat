import type { HostAvailability } from "@goat2/contracts-rs";
import { HintTooltip } from "../../HintTooltip.tsx";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { MUTED, mText } from "./MachineControls.tsx";

const KNOWN = new Map<string, { readonly label: WebTranslationKey; readonly hint: WebTranslationKey }>([
  ["always_on", { label: "settings.machines.availability.alwaysOn", hint: "settings.machines.availability.alwaysOnHint" }],
  ["sleeps", { label: "settings.machines.availability.sleeps", hint: "settings.machines.availability.sleepsHint" }],
  ["learning", { label: "settings.machines.availability.learning", hint: "settings.machines.availability.learningHint" }],
]);

/** The host learns for three days, then flags downtime of at least 20 minutes in the last 72 hours.
 * Hide missing or unknown classifications. */
export function MachineAvailabilityBadge({ availability }: { readonly availability: HostAvailability | undefined }) {
  const webT = useWebT();
  const known = availability === undefined ? undefined : KNOWN.get(availability);
  if (known === undefined) return null;
  return (
    <HintTooltip label={webT(known.hint)} describe>
      <span
        data-machine-availability={availability}
        style={{
          ...mText(12, 16, MUTED),
          flexShrink: 0,
        }}
      >
        {webT(known.label)}
      </span>
    </HintTooltip>
  );
}
