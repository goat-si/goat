import type { HostAvailability } from "@goat2/contracts-rs";
import { HintTooltip } from "../../HintTooltip.tsx";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { MUTED, mText } from "./MachineControls.tsx";

const KNOWN = new Map<string, { readonly label: WebTranslationKey; readonly hint: WebTranslationKey }>([
  ["always_on", { label: "settings.machines.availability.alwaysOn", hint: "settings.machines.availability.alwaysOnHint" }],
  ["sleeps", { label: "settings.machines.availability.sleeps", hint: "settings.machines.availability.sleepsHint" }],
  ["learning", { label: "settings.machines.availability.learning", hint: "settings.machines.availability.learningHint" }],
]);

/**
 * P15-9: how a machine stayed on over its last 72 hours, as the machine classified itself: "Always on", "Sleeps" (off
 * or asleep for 20 minutes or more) or "Learning" (its first 3 days), beside the route badge, with what it means as
 * its hint. A host from before it, or a value a newer host sends, shows nothing.
 */
export function MachineAvailabilityBadge({ availability }: { readonly availability: HostAvailability | undefined }) {
  const webT = useWebT();
  const known = availability === undefined ? undefined : KNOWN.get(availability);
  if (known === undefined) return null;
  return (
    <HintTooltip label={webT(known.hint)} describe>
      <span
        data-machine-availability={availability}
        style={{
          ...mText(11, 16, MUTED, 500),
          borderRadius: 999,
          boxShadow: "var(--goat2-border) 0px 0px 0px 1px inset",
          flexShrink: 0,
          paddingInline: 7,
        }}
      >
        {webT(known.label)}
      </span>
    </HintTooltip>
  );
}
