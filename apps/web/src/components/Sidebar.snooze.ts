// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/Sidebar.snooze.ts @916b5cc. Snooze is later in GOAT 2 (structure/72: no Snoozed shelf in the first cut); the row only names the preset type.
// Listed in docs/PROVENANCE.md (v1 bridge table).
export interface SnoozePreset {
  readonly id: string;
  readonly label: string;
  readonly snoozedUntil: string;
}
