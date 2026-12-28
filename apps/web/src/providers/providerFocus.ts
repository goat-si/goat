// After a jump from a model picker (navigation.ts openProviders), the provider page takes focus: its row scrolls into view and
// its next step (Sign in, Install) gets the keyboard. Without a next step the heading does, so a screen reader says where
// the person is. ProvidersMode calls this from its main column's ref, once the provider is on screen.
// Deleting an account takes the pressed button away, and with the account on the page the whole page; the second half of
// this file gives the focus a new place.
import type { HostProviderPort } from "./hostProviderPort.ts";
import { takeProviderFocus } from "./navigation.ts";

export function focusOpenedProvider(main: HTMLElement | null, instanceId: string | null, machineId: string | null): void {
  if (main === null || instanceId === null || !takeProviderFocus(instanceId, machineId)) return;
  const detail = main.querySelector<HTMLElement>("[data-provider-detail]");
  if (detail?.dataset.providerDetail !== instanceId) return;
  main.parentElement?.querySelector('[data-provider-row][aria-current="page"]')?.scrollIntoView?.({ block: "nearest" });
  (detail.querySelector<HTMLElement>("button[data-provider-primary]:not(:disabled)") ?? detail.querySelector<HTMLElement>("h1"))?.focus();
}

/** How long a deletion may take to show and still move the focus. */
const DELETE_FOCUS_MS = 30_000;
let deletion: { readonly port: HostProviderPort | null; readonly id: string; readonly near: ReadonlyArray<string>; readonly pressed: Element | null; readonly at: number; refused: boolean } | null = null;

/** Call before the host is asked to delete an account. "near": the cards that may take the focus, best first; none when the
 * page itself goes. It outlives the page, because deleting the account on the page mounts another one, and "port" keeps it to
 * the machine it was asked on. */
export function holdDeleteFocus(port: HostProviderPort | null, id: string, near: ReadonlyArray<string>, pressed: Element | null): { readonly refused: () => void } {
  const mine = { port, id, near, pressed, at: Date.now(), refused: false };
  deletion = mine;
  return { refused: () => { mine.refused = true; } };
}

/** Moves the focus once the deleted account has left the list, or back to the pressed button when the host refused. A
 * person who has gone on to another control keeps it. */
export function settleDeleteFocus(page: HTMLElement | null, port: HostProviderPort | null, entries: ReadonlyArray<{ readonly instanceId: string }>): void {
  const asked = deletion;
  if (asked === null || page === null) return;
  if (asked.port !== port) { deletion = null; return; }
  const gone = !entries.some((e) => e.instanceId === asked.id);
  if (!gone && !asked.refused) return;
  deletion = null;
  const active = document.activeElement;
  if (Date.now() - asked.at > DELETE_FOCUS_MS || (active !== null && active !== document.body && active.closest('[role="alertdialog"]') === null)) return;
  if (!gone) { if (asked.pressed instanceof HTMLElement) asked.pressed.focus(); return; }
  const card = asked.near.map((id) => page.querySelector<HTMLElement>('[data-account-card="' + CSS.escape(id) + '"] [data-account-name]')).find((name) => name != null);
  const target = card ?? page.querySelector<HTMLElement>("h1");
  target?.focus();
  // A narrow page may have gone back to the list, which hides this one.
  if (document.activeElement !== target) page.closest("[data-settings-list-detail]")?.querySelector<HTMLElement>('[data-provider-row][aria-current="page"]')?.focus();
}
