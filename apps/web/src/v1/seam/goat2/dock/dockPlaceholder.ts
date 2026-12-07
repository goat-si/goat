import type { WebTranslationKey } from "../../../../i18n/index.ts";

// v1's dock placeholders, in the UI language: GOAT 1's own translations, copied into GOAT 2's catalogs (decodeMsg alone
// gave the English source, so a Korean decision dock said "Choose an option above").
const DOCK_PLACEHOLDER_KEYS = {
  "Send feedback to decline this request": "dock.placeholder.sendFeedback",
  "Send a message to decline and redirect the agent": "dock.placeholder.declineRedirect",
  "Choose an option above": "dock.placeholder.chooseOption",
  "Type your answer": "dock.placeholder.typeAnswer",
  "Type your own answer, or leave this blank to use the selected option": "dock.placeholder.ownAnswer",
} as const satisfies Readonly<Record<string, WebTranslationKey>>;
export function dockPlaceholder(t: (key: WebTranslationKey) => string, english: string): string {
  const key = (DOCK_PLACEHOLDER_KEYS as Readonly<Record<string, WebTranslationKey>>)[english];
  return key ? t(key) : english;
}
