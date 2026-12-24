// The fixed English errors of device requests in the interface language. The modules that make them load with the entry,
// which may not name a lazy catalog key (scripts/check-entry-bundle.mjs), so the message is matched where it is shown. The
// list (deviceErrorReader.ts) loads with another language. Any other text (the host's) stays as it is.
import type * as Cause from "effect/Cause";
import { englishReaders } from "../i18n/englishReaders.ts";
import { webT, type useWebT } from "../i18n/index.ts";
import { formatEnvironmentQueryError } from "../state/query";

export function deviceErrorText(message: string, t: ReturnType<typeof useWebT> = webT): string {
  const key = englishReaders()?.deviceErrorKey(message);
  return key === undefined ? message : t(key);
}

/** A failed device command as text for a toast or an error line. */
export function formatDeviceError(cause: Cause.Cause<unknown>): string {
  return deviceErrorText(formatEnvironmentQueryError(cause));
}
