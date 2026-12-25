// A Markdown table on the whole window (MarkdownTable's Expand button), for tables wider or longer than the chat column. Its
// own chunk, loaded with the first open.
import { useRef, type ReactNode, type RefObject } from "react";
import { useCopyToClipboard } from "../hooks/useCopyToClipboard";
import { useWebT } from "../i18n/index.ts";
import { serializeTableElementToCsv, serializeTableElementToMarkdown } from "../markdown-clipboard";
import { CheckIcon, CopyIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Dialog, DialogPopup, DialogTitle } from "../components/ui/dialog";
import { reportMarkdownActionFailure } from "../components/chat/markdownActionFailure";

export interface MarkdownTableLightboxProps {
  readonly open: boolean;
  readonly onClose: () => void;
  /** The table, drawn a second time from the same content. */
  readonly children: ReactNode;
}

const SERIALIZERS = { csv: serializeTableElementToCsv, markdown: serializeTableElementToMarkdown };

function CopyTableButton({ format, body }: { readonly format: "csv" | "markdown"; readonly body: RefObject<HTMLDivElement | null> }) {
  const t = useWebT();
  const { copyToClipboard, isCopied } = useCopyToClipboard<"csv" | "markdown">({
    timeout: 1200,
    onError: (cause) => reportMarkdownActionFailure({ operation: "copy-table", format }, cause),
  });
  const Icon = isCopied ? CheckIcon : CopyIcon;
  return (
    <Button
      type="button"
      variant="ghost-muted"
      size="xs"
      data-table-copy={format}
      onClick={() => {
        const table = body.current?.querySelector("table");
        if (table) copyToClipboard(SERIALIZERS[format](table), format);
      }}
    >
      <Icon className="size-3" aria-hidden="true" />
      {isCopied ? t("chat.tableCopied") : t(`chat.copyTableAs.${format}`)}
    </Button>
  );
}

export function MarkdownTableLightbox({ open, onClose, children }: MarkdownTableLightboxProps) {
  const t = useWebT();
  const body = useRef<HTMLDivElement | null>(null);
  return (
    <Dialog open={open} onOpenChange={(next) => { if (!next) onClose(); }}>
      <DialogPopup data-table-lightbox="" className="flex max-h-full w-[min(100%,96rem)] max-w-none flex-col">
        <div className="flex items-center gap-1 py-4 ps-5 pe-12">
          <DialogTitle className="me-auto">{t("chat.tableDialog")}</DialogTitle>
          <CopyTableButton format="markdown" body={body} />
          <CopyTableButton format="csv" body={body} />
        </div>
        {/* The scroll box takes the focus, so the arrow keys move a table wider or longer than the window. */}
        <div ref={body} tabIndex={0} role="region" aria-label={t("chat.tableDialog")} className="chat-markdown min-h-0 flex-1 overflow-auto border-t border-border/70 px-5 py-4 text-sm outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring">
          {children}
        </div>
      </DialogPopup>
    </Dialog>
  );
}
