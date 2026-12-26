import type { QuotedMessageView } from "@goat2/contracts";
import "../i18n/groups/threadView.ts";
import type { useWebT } from "../i18n/index.ts";

/** Who a quote names: the stored name, else the person or GOAT. A message saved before quotes had authors names no one. */
export function quoteAuthor(quote: QuotedMessageView, t: ReturnType<typeof useWebT>): string {
  if (quote.authorLabel) return quote.authorLabel;
  if (quote.authorKind === undefined) return t("threadView.quotedMessage");
  return quote.authorKind === "person" ? t("threadView.you") : "GOAT";
}
