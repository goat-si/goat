// The quote above a sent message. A click goes to the quoted message; when that is not on screen, the stored words open.
import type { QuotedMessageView } from "@goat2/contracts";
import { useRef, useState } from "react";
import { Popover, PopoverPopup, PopoverTitle } from "../components/ui/popover.tsx";
import { useWebT } from "../i18n/index.ts";
import { QuoteBlock } from "./QuoteBlock.tsx";
import { quoteAuthor } from "./quoteAuthor.ts";
import { storedQuoteText } from "./quotedMessage.ts";

export function SentQuote({ quote, onReveal }: {
  readonly quote: QuotedMessageView;
  /** Scrolls to the message; false when it is not on screen. */
  readonly onReveal: (messageId: string) => boolean;
}) {
  const t = useWebT();
  const anchor = useRef<HTMLDivElement>(null);
  const [stored, setStored] = useState(false);
  const author = quoteAuthor(quote, t);
  const onOpen = () => {
    if (quote.messageId === undefined || quote.sourceMachineId !== undefined || !onReveal(quote.messageId)) setStored(true);
  };
  return (
    <div ref={anchor} data-sent-quote="" className="mb-2 select-none">
      <QuoteBlock author={author} excerpt={quote.excerpt} open={{ label: t("threadView.quoteShow"), onOpen }} />
      <Popover open={stored} onOpenChange={setStored}>
        <PopoverPopup anchor={anchor} align="start" width="md" data-quote-stored="">
          <PopoverTitle>{author}</PopoverTitle>
          <p className="mt-1 text-sm whitespace-pre-wrap wrap-anywhere text-muted-foreground">{storedQuoteText(quote)}</p>
        </PopoverPopup>
      </Popover>
    </div>
  );
}
