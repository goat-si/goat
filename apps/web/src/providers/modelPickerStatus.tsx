// What a model chip shows about its provider without the picker panel: whether the provider needs a step from the person
// (sign in, install, repair) and the small dot that says so. Split from ModelPickerPanel.tsx so the chip renders it while
// the panel stays its own chunk (deferredModelPicker.ts).
import { DOT_COLOR, providerState, type Dot } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

export const needsYou = (e: ServerProviderEntry | undefined) => {
  const need = e ? providerState(e).need : "none";
  return need === "sign-in" || need === "install" || need === "repair" ? need : null;
};

export type NeedsYou = NonNullable<ReturnType<typeof needsYou>>;

/** A sign-in or an install is running: the person has nothing to do until it ends. */
export const setupUnderWay = (e: ServerProviderEntry | undefined) => e !== undefined && providerState(e).busy !== null;

/** The Providers screen's colours: red for Needs repair, the amber of "needs you" for a sign-in (owner 2026-12-25), blue for
 * an install and for a step that is running. */
const NEED_DOT: Record<NeedsYou, Dot> = { repair: "red", "sign-in": "needs", install: "blue" };

/** v1 ProviderInstanceIcon statusDot: 8px, top-left, ringed in the surface colour behind it. */
export function StatusDot({ ring, need, underWay = false, corner = "logo" }: { ring: string; need: NeedsYou; underWay?: boolean; corner?: "logo" | "tile" }) {
  return <span data-status-dot={need} aria-hidden="true" style={{ backgroundColor: DOT_COLOR[underWay ? "blue" : NEED_DOT[need]], borderRadius: 99, boxShadow: ring + " 0px 0px 0px 2px", height: 7, position: "absolute", width: 7, ...(corner === "tile" ? { right: 2, top: 2 } : { right: -3, top: -3 }) }} />;
}
