// W3-Chat S2g (Grok Bot hands-on RM-08): a bot answer read as a document inside the chat column. It covers the
// timeline (which stays mounted, so the reading place is kept) and leaves the composer below, so the person keeps
// asking about the document; Ask about this quotes it in the reply chip.
import { useEffect, useRef } from "react";
import { V1BotMarkdown } from "@v1/surfaces";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { documentOutline, documentWordCount, replyExcerpt, shareableHtml, type BotAnswer } from "./botChatText.ts";
import { canWriteRichClipboard, useCopyFeedback, writeClipboardRich, writeClipboardText, type CopyState } from "./useCopyFeedback.ts";
import {
  BotActionChip,
  BotMetaChip,
  CheckGlyph,
  CloseGlyph,
  CopyGlyph,
  DocumentGlyph,
  FormattedDocGlyph,
  ReplyGlyph,
  SectionsGlyph,
  TableGlyph,
  WordsGlyph,
} from "./BotSvgChips.tsx";
import { fillCopy, useBotHomeCopy, type BotHomeCopy } from "./copy.ts";
import type { BotChatPolish } from "./BotChatPolish.tsx";

function copyText(copy: BotHomeCopy, state: CopyState, idle: string): string {
  return state === "copied" ? copy.copied : state === "failed" ? copy.copyFailed : idle;
}

export function BotDocumentViewer({ answer, polish }: { readonly answer: BotAnswer; readonly polish: BotChatPolish }) {
  const copy = useBotHomeCopy();
  const outline = documentOutline(answer.text);
  const words = documentWordCount(answer.text);
  const title = outline?.title ?? replyExcerpt(answer.text, 60);
  const headingRef = useRef<HTMLHeadingElement | null>(null);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const markdownCopy = useCopyFeedback();
  const formattedCopy = useCopyFeedback();
  const rich = canWriteRichClipboard();

  // ratchet-allow react-effect-hooks -- moves keyboard focus into the document when it opens (WCAG 2.4.3 focus order)
  useEffect(() => {
    headingRef.current?.focus();
  }, []);

  const copyFormatted = () => formattedCopy.run(() => {
    const body = bodyRef.current;
    if (!body) return Promise.reject(new Error("The document is not on screen"));
    return writeClipboardRich(shareableHtml(body), answer.text);
  });

  return (
    <div
      data-bot-document-viewer=""
      role="region"
      aria-label={title}
      onKeyDown={(e) => {
        if (e.key !== "Escape" || isImeComposingEvent(e)) return;
        e.preventDefault();
        e.stopPropagation();
        polish.closeDocument();
      }}
      style={{
        backgroundColor: "var(--goat2-canvas, #FFFFFF)",
        display: "flex",
        flexDirection: "column",
        inset: 0,
        minHeight: 0,
        position: "absolute",
        zIndex: 3,
      }}
    >
      <div style={{ borderBottom: "1px solid var(--goat2-border, #ECECEC)", flexShrink: 0 }}>
        <div className="bot-doc-viewer-head">
          <div className="bot-doc-viewer-title-wrap">
            <span style={{ color: "var(--goat2-muted, #5D5D5D)", display: "inline-flex", flexShrink: 0 }}>
              <DocumentGlyph size={16} />
            </span>
            <h2
              ref={headingRef}
              tabIndex={-1}
              style={{ color: "var(--goat2-ink, #0D0D0D)", flex: 1, fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 15, fontWeight: 600, lineHeight: "22px", margin: 0, minWidth: 120, outline: "none", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
            >
              {title}
            </h2>
          </div>
          <BotActionChip variant="outline" data-bot-document-ask="" icon={<ReplyGlyph />} onClick={() => polish.startReply(answer)}>
            <span>{copy.docAsk}</span>
          </BotActionChip>
          <BotActionChip
            variant="outline"
            data-bot-document-copy=""
            icon={markdownCopy.state === "copied" ? <CheckGlyph /> : <CopyGlyph />}
            onClick={() => markdownCopy.run(() => writeClipboardText(answer.text))}
          >
            <span aria-live="polite">{copyText(copy, markdownCopy.state, copy.copy)}</span>
          </BotActionChip>
          {rich ? (
            <BotActionChip
              variant="outline"
              data-bot-document-copy-formatted=""
              icon={formattedCopy.state === "copied" ? <CheckGlyph /> : <FormattedDocGlyph />}
              onClick={copyFormatted}
            >
              <span aria-live="polite">{copyText(copy, formattedCopy.state, copy.docCopyFormatted)}</span>
            </BotActionChip>
          ) : null}
          <BotActionChip variant="icon" aria-label={copy.docClose} onClick={polish.closeDocument}>
            <CloseGlyph />
          </BotActionChip>
        </div>
        {outline ? (
          <div className="bot-doc-viewer-meta">
            <BotMetaChip kind="sections" icon={<SectionsGlyph />}>
              {fillCopy(outline.sections === 1 ? copy.docSectionsOne : copy.docSectionsMany, { count: outline.sections })}
            </BotMetaChip>
            {outline.tables > 0 ? (
              <BotMetaChip kind="tables" icon={<TableGlyph size={14} />}>
                {fillCopy(outline.tables === 1 ? copy.docTablesOne : copy.docTablesMany, { count: outline.tables })}
              </BotMetaChip>
            ) : null}
            {words > 0 ? (
              <BotMetaChip kind="words" icon={<WordsGlyph />}>
                {fillCopy(words === 1 ? copy.docWordsOne : copy.docWordsMany, { count: words })}
              </BotMetaChip>
            ) : null}
          </div>
        ) : null}
      </div>
      <div style={{ flex: 1, minHeight: 0, overflowY: "auto" }}>
        <div ref={bodyRef} data-bot-document-body="" style={{ boxSizing: "border-box", margin: "0 auto", maxWidth: 748, padding: "20px 24px 40px" }}>
          <V1BotMarkdown text={answer.text} />
        </div>
      </div>
    </div>
  );
}
