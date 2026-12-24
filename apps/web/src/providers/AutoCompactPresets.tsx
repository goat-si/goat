// Claude's auto-compact window: the presets Settings > Providers > Claude and the context usage popover both offer, and
// how a provider entry says which one is saved.
import "../i18n/groups/contextUsage.ts";
import "./autoCompactPresets.css";
import { useWebT } from "../i18n/index.ts";
import { wireInstance } from "./providerInstance.ts";
import type { ServerProviderEntry } from "./wire.ts";

/** null is Auto: nothing saved, Claude uses its own default. */
export const AUTO_COMPACT_PRESETS: readonly (number | null)[] = [null, 200_000, 400_000, 1_000_000];

/** The saved window in tokens, null for Auto, or "unknown" when the host only says that one is saved (an older host). */
export type SavedAutoCompactWindow = number | null | "unknown";

export function savedAutoCompactWindow(entry: ServerProviderEntry): SavedAutoCompactWindow {
  if (entry.autoCompactWindow !== undefined) return entry.autoCompactWindow;
  return entry.config?.includes("autoCompactWindow") ? "unknown" : null;
}

/** 200000 -> "200k", 1000000 -> "1M", 123456 -> "123.5k". */
export function formatAutoCompactWindow(tokens: number): string {
  return tokens >= 1_000_000 ? `${tokens / 1_000_000}M` : `${Math.round(tokens / 100) / 10}k`;
}

/** The settings write for one window: the entry as it is, and this one config key. The host keeps every other key. */
export const autoCompactWindowPayload = (entry: ServerProviderEntry, tokens: number | null) => ({
  ...wireInstance(entry, {}),
  config: { autoCompactWindow: tokens === null ? null : String(tokens) },
});

/** A saved value outside the presets presses none of them. While busy the buttons keep focus and ignore clicks. */
export function AutoCompactPresets({ value, disabled, label, onPick }: {
  readonly value: SavedAutoCompactWindow;
  readonly disabled: boolean;
  readonly label: string;
  readonly onPick: (tokens: number | null) => void;
}) {
  const t = useWebT();
  return (
    <div role="group" aria-label={label} className="goat2-segmented" data-fill="" data-auto-compact-presets="" data-disabled={disabled ? "" : undefined}>
      {AUTO_COMPACT_PRESETS.map((tokens) => (
        <button
          key={tokens ?? "auto"}
          type="button"
          className="goat2-segment"
          aria-pressed={value === tokens}
          aria-disabled={disabled || undefined}
          data-auto-compact-preset={tokens ?? "auto"}
          onClick={() => { if (!disabled && value !== tokens) onPick(tokens); }}
        >
          {tokens === null ? t("contextUsage.autoCompactAuto") : formatAutoCompactWindow(tokens)}
        </button>
      ))}
    </div>
  );
}
