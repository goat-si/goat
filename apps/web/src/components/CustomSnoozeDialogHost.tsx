// The custom snooze request (v1 Sidebar.tsx "Custom…") and the host that shows its dialog. The dialog, with its
// calendar (react-day-picker, date-fns and their locales), is its own chunk: a request fetches it, so the entry chunk
// carries only this store (entryIsolation.ts).
import { useEffect } from "react";
import { create } from "zustand";
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";

export type SnoozeChoice = { readonly snoozedUntil: string };
type Request = { readonly resolve: (choice: SnoozeChoice | null) => void; readonly seq: number };
const useRequest = create<{ request: Request | null }>(() => ({ request: null }));
let seq = 0;

const CustomSnoozeDialog = deferredSurface(
  () => import("./CustomSnoozeDialog.tsx").then((m) => m.CustomSnoozeDialog),
  // Dismissing the failure cancels the request (resolves it with null), as closing the dialog does.
  { failed: ({ retry }) => <DeferredLoadFailedToast retry={retry} onCancel={() => finishCustomSnooze(null)} /> },
);
/** Fetch the dialog ahead of a request (pointing at "Custom…"). Never rejects: a failed fetch shows when requested. */
export const prefetchCustomSnoozeDialog = (): Promise<void> => CustomSnoozeDialog.preload().catch(() => undefined);

export function requestCustomSnooze(): Promise<SnoozeChoice | null> {
  useRequest.getState().request?.resolve(null);
  // Fetch the dialog now; a failed fetch shows in the host (DeferredLoadFailedToast) with a retry.
  CustomSnoozeDialog.preload().catch(() => undefined);
  seq += 1;
  const next = seq;
  return new Promise((resolve) => useRequest.setState({ request: { resolve, seq: next } }));
}

export function finishCustomSnooze(choice: SnoozeChoice | null) {
  const request = useRequest.getState().request;
  useRequest.setState({ request: null });
  request?.resolve(choice);
}

export function CustomSnoozeDialogHost() {
  const request = useRequest((state) => state.request);
  // ratchet-allow react-effect-hooks -- unmounting the host cancels a pending request (resolves it with null), as in v1.
  useEffect(() => () => finishCustomSnooze(null), []);
  // Keyed by request: a new request after a failed load fetches the chunk again.
  return request ? <CustomSnoozeDialog key={request.seq} /> : null;
}
