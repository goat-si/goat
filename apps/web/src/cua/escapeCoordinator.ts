// One Escape, one owner. Every co-driving surface (emergency stop, phone preview, browser and
// desktop live control) answers Escape through this coordinator, so a single key press never yields a
// phone preview and also closes a panel or stops the turn behind it.
//
// Tiers, strongest first. A layer answers only events its `claims` accepts; the first claiming layer
// in tier order (newest registration first within a tier) handles the key, and the event stops there.
//   0 emergencyStop       panic chords (Cmd/Ctrl+. and Cmd/Ctrl+Shift+Escape) halt every agent surface
//   1 imeComposition      an open IME composition: Escape only ends it, unless a layer opts in
//   2 modalDialog         a modal dialog closes
//   3 menuPopover         a menu or popover closes
//   4 liveDeviceControl   the person's phone preview hands the keyboard back (yield capture)
//   5 liveBrowserControl  the person's browser live control hands the keyboard back
//   6 liveDesktopControl  the person's desktop live control hands the keyboard back
//   7 overlayPanel        an overlay panel closes
//   8 appDefault          everything else (stop turn and other app shortcuts keep their own listeners)
// Layers not registered here keep their own listeners; the coordinator only orders the ones it knows.

export const ESCAPE_TIERS = [
  "emergencyStop",
  "imeComposition",
  "modalDialog",
  "menuPopover",
  "liveDeviceControl",
  "liveBrowserControl",
  "liveDesktopControl",
  "overlayPanel",
  "appDefault",
] as const;

export type EscapeTier = (typeof ESCAPE_TIERS)[number];

export interface EscapeLayer {
  readonly tier: EscapeTier;
  /** Whether this layer owns `event` (focus inside its surface, a matching chord, ...). */
  readonly claims: (event: KeyboardEvent) => boolean;
  readonly onEscape: (event: KeyboardEvent) => void;
  /** Also answer while an IME composition is open (the key that ends it). Off by default. */
  readonly duringComposition?: boolean;
}

interface Registered extends EscapeLayer {
  readonly seq: number;
}

interface Registry {
  readonly layers: Set<Registered>;
  readonly listener: (event: Event) => void;
}

const registries = new WeakMap<EventTarget, Registry>();
let nextSeq = 0;

export function isComposingKeyEvent(event: KeyboardEvent): boolean {
  return event.isComposing || event.key === "Process" || event.keyCode === 229;
}

/** Escape or a chord on it: the physical key code counts, since IMEs report Escape as "Process". */
export function isEscapeKey(event: KeyboardEvent): boolean {
  return event.key === "Escape" || event.code === "Escape";
}

function tierRank(tier: EscapeTier): number {
  return ESCAPE_TIERS.indexOf(tier);
}

/** Runs the owning layer for `event`. Returns whether a layer handled it. Exported for tests. */
export function dispatchEscape(layers: Iterable<Registered>, event: KeyboardEvent): boolean {
  if (event.type !== "keydown" || event.repeat) return false;
  const composing = isComposingKeyEvent(event);
  // Only the emergency-stop tier answers a chord on another key (Cmd/Ctrl+.); every other tier is Escape only.
  const escape = isEscapeKey(event);
  const ordered = [...layers].sort((a, b) => tierRank(a.tier) - tierRank(b.tier) || b.seq - a.seq);
  for (const layer of ordered) {
    if (!escape && layer.tier !== "emergencyStop") continue;
    if (composing && !layer.duringComposition) continue;
    if (!layer.claims(event)) continue;
    event.preventDefault();
    event.stopImmediatePropagation();
    layer.onEscape(event);
    return true;
  }
  return false;
}

/** Registers `layer` on `target` (the window by default). Returns the function that removes it. */
export function registerEscapeLayer(layer: EscapeLayer, target: EventTarget | null = typeof window !== "undefined" ? window : null): () => void {
  if (!target) return () => undefined;
  let registry = registries.get(target);
  if (!registry) {
    const layers = new Set<Registered>();
    const listener = (event: Event) => {
      if (event instanceof KeyboardEvent) dispatchEscape(layers, event);
    };
    registry = { layers, listener };
    registries.set(target, registry);
    target.addEventListener("keydown", listener, true);
  }
  const entry: Registered = { ...layer, seq: nextSeq++ };
  registry.layers.add(entry);
  return () => {
    const current = registries.get(target);
    if (!current) return;
    current.layers.delete(entry);
    if (current.layers.size === 0) {
      target.removeEventListener("keydown", current.listener, true);
      registries.delete(target);
    }
  };
}
