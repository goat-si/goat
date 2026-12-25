// The quote on a composer's draft, above the text. Escape in the composer takes it off before it can stop the turn.
import type { QuotedMessage } from "@goat2/contracts-rs";
import { useStableCallback } from "../hooks/useStableCallback.ts";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { consumeEscape, escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { QuoteBlock } from "./QuoteBlock.tsx";
import { quoteAuthor } from "./quoteAuthor.ts";

export function ComposerQuote({ quote, onRemove }: { readonly quote: QuotedMessage | null; readonly onRemove: () => void }) {
  const t = useWebT();
  const listenForEscape = useStableCallback((node: HTMLDivElement | null) => {
    if (!node) return;
    const doc = node.ownerDocument;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || isImeComposingEvent(event)) return;
      const composer = node.closest("[data-goat2-composer]");
      if (!(event.target instanceof Node) || !composer?.contains(event.target) || escapeOwnedAbove(event.target, doc)) return;
      consumeEscape(event);
      onRemove();
    };
    doc.addEventListener("keydown", onKeyDown);
    return () => doc.removeEventListener("keydown", onKeyDown);
  });
  if (!quote) return null;
  return (
    <div ref={listenForEscape} data-composer-quote="" className="px-3 pt-2.5 pb-0.5">
      <QuoteBlock author={quoteAuthor(quote, t)} excerpt={quote.excerpt} remove={{ label: t("threadView.quoteRemove"), onRemove }} />
    </div>
  );
}
