// The quoted message above a reply, the same in the composer, a sent message and a queued one: who wrote it and up to three
// lines of its plain words. Flat on purpose (DESIGN.md PHIL-01): it sits inside a composer or a bubble, so it has no
// fill, border or stripe. Plain values and callbacks only, so any surface can draw a quote with it.
import { QuoteIcon, XIcon } from "~/components/solar";
import { Button } from "~/components/ui/button";
import { cn } from "~/lib/utils";

export interface QuoteBlockProps {
  readonly author: string;
  readonly excerpt: string;
  /** Lines of the excerpt shown before it is cut. */
  readonly lines?: 1 | 3 | undefined;
  /** Shows the original; without it the block is plain text. */
  readonly open?: { readonly label: string; readonly onOpen: () => void } | undefined;
  readonly remove?: { readonly label: string; readonly onRemove: () => void } | undefined;
  readonly className?: string | undefined;
}

// Quieter than the text around it, whatever that is: a bubble's ink or the composer's.
const QUIET = "text-[color-mix(in_srgb,currentColor_72%,transparent)]";

export function QuoteBlock({ author, excerpt, lines = 3, open, remove, className }: QuoteBlockProps) {
  const body = (
    <>
      <QuoteIcon aria-hidden="true" className="mt-0.5 size-3.5 shrink-0" />
      <span className="min-w-0 flex-1">
        <span className="block truncate font-medium">{author}</span>
        <span className={cn("whitespace-pre-line wrap-anywhere", lines === 1 ? "line-clamp-1" : "line-clamp-3")}>{excerpt}</span>
      </span>
    </>
  );
  const layout = "flex min-w-0 flex-1 items-start gap-2 text-start";
  return (
    <div data-quote-block="" className={cn("flex min-w-0 items-start gap-1 text-xs", QUIET, className)}>
      {open ? (
        <button
          type="button"
          aria-label={open.label + ": " + author + ". " + excerpt}
          onClick={open.onOpen}
          className={cn(layout, "cursor-pointer rounded-xs bg-transparent p-0 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring")}
        >
          {body}
        </button>
      ) : (
        <div className={layout}>{body}</div>
      )}
      {remove ? (
        <Button
          type="button"
          size="icon-xs"
          variant="ghost-muted"
          aria-label={remove.label}
          onMouseDown={(event) => event.preventDefault()}
          onClick={remove.onRemove}
        >
          <XIcon />
        </Button>
      ) : null}
    </div>
  );
}
