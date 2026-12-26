import { keptPlace } from "../../ui-state/keptText.ts";

/** Where a half-filled New routine form waits: one per bot it was opened for and per starter template. */
export const routineFormPlace = (botThreadId: string | null, templateId: string | null) =>
  keptPlace("new-routine", botThreadId, templateId);
