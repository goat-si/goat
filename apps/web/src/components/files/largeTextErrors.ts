import "../../i18n/groups/fileView.ts";
import type { useWebT, WebTranslationKey } from "../../i18n/index.ts";

// The worker has no catalog, so it reports English and the viewer looks its sentences up here.
const LARGE_TEXT_ERROR_KEYS = {
  "The file could not be loaded. Close it and try again.": "fileView.text.loadFailed",
  "Text previews support files up to 256 MB.": "fileView.text.tooLarge",
  "This file contains binary data.": "fileView.text.binary",
  "A line or record exceeds the 1 MB preview limit.": "fileView.text.lineTooLong",
  "Text previews support up to 5 million rows.": "fileView.text.tooManyRows",
  "The file download was incomplete. Close it and try again.": "fileView.text.incomplete",
  "Wait for the file to finish loading before copying.": "files.preview.copyWait",
  "Could not read this file.": "fileView.text.readFailed",
} as const satisfies Readonly<Record<string, WebTranslationKey>>;

export type LargeTextErrorMessage = keyof typeof LARGE_TEXT_ERROR_KEYS;

function isLargeTextErrorMessage(message: string): message is LargeTextErrorMessage {
  return Object.hasOwn(LARGE_TEXT_ERROR_KEYS, message);
}

/** The worker's sentence in the interface language; any other message (a browser's fetch error) stays as it is. */
export function localizeLargeTextError(message: string, t: ReturnType<typeof useWebT>): string {
  return isLargeTextErrorMessage(message) ? t(LARGE_TEXT_ERROR_KEYS[message]) : message;
}
