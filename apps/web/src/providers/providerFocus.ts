// After a jump from a model picker (navigation.ts openProviders), the provider page takes focus: its row scrolls into view and
// its next step (Sign in, Install) gets the keyboard. Without a next step the heading does, so a screen reader says where
// the person is. ProvidersMode calls this from its main column's ref, once the provider is on screen.
import { takeProviderFocus } from "./navigation.ts";

export function focusOpenedProvider(main: HTMLElement | null, instanceId: string | null, machineId: string | null): void {
  if (main === null || instanceId === null || !takeProviderFocus(instanceId, machineId)) return;
  const detail = main.querySelector<HTMLElement>("[data-provider-detail]");
  if (detail?.dataset.providerDetail !== instanceId) return;
  main.parentElement?.querySelector('[data-provider-row][aria-current="page"]')?.scrollIntoView?.({ block: "nearest" });
  (detail.querySelector<HTMLElement>("button[data-provider-primary]:not(:disabled)") ?? detail.querySelector<HTMLElement>("h1"))?.focus();
}
