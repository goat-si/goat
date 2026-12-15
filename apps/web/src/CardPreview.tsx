import { goatBotPreviewText, PREVIEW_PREFIX } from "@goat2/client/goat-bot-preview-text";
import { useId, useState } from "react";
import { useWebT } from "./i18n/index.ts";
import { observeResize } from "./lib/observeResize.ts";
import "./cardPreview.css";

/** Plain summary text only. Keep links, actions and approval details outside the clamp. */
export function CardPreview({ text }: { readonly text: string }) {
  return <MeasuredPreview key={text} text={text} />;
}

/** Only Markdown summaries opt in. Preserve plain multiline bodies and the complete expanded text. */
export function SummaryPreview({ text }: { readonly text: string }) {
  const marked = /[`*_~[|]|^[ \t]*(?:>|#{1,6}\s|[-+]\s|\d+[.)]\s)/m.test(text.slice(0, PREVIEW_PREFIX));
  const collapsed = marked ? goatBotPreviewText(text) || text : text;
  return <MeasuredPreview key={text} text={text} collapsed={collapsed} />;
}

function MeasuredPreview({ text, collapsed = text }: { readonly text: string; readonly collapsed?: string }) {
  const t = useWebT();
  const id = useId();
  const [clipped, setClipped] = useState(false);
  const [expanded, setExpanded] = useState(false);

  return (
    <span className="card-preview">
      <span
        id={id}
        data-card-preview=""
        data-expanded={expanded}
        tabIndex={expanded ? 0 : undefined}
        ref={(node) => {
          if (!node || expanded) return;
          node.scrollTop = 0;
          // Measure the actual line boxes, including newlines, CJK and long unbroken tokens.
          const measure = () => setClipped(node.scrollHeight > node.clientHeight);
          measure();
          return observeResize(node, measure);
        }}
      >
        {expanded ? text : collapsed}
      </span>
      {clipped || expanded || (collapsed !== text && text.length > PREVIEW_PREFIX) ? (
        <button
          type="button"
          aria-expanded={expanded}
          aria-controls={id}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? t("botHome.showLess") : t("botHome.showMore")}
        </button>
      ) : null}
    </span>
  );
}
