// Lazy English catalog group for the work log's labels (../workLabels.ts), which loads with the thread's timeline.
import { registerWebStrings } from "../index.ts";
import workLabels from "../translations/en/workLabels.json";

registerWebStrings(workLabels);

/** Whether the catalogs hold a phrase for a key built from a shared tool definition. */
export const hasWorkLabel = (key: string): key is keyof typeof workLabels => Object.hasOwn(workLabels, key);
