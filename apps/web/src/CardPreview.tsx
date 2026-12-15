import { useId, useState } from "react";
import { useWebT } from "./i18n/index.ts";
import { observeResize } from "./lib/observeResize.ts";
import "./cardPreview.css";

/** Plain summary text only. Keep links, actions and approval details outside the clamp. */
export function CardPreview({ text }: { readonly text: string }) {
  return <MeasuredPreview key={text} text={text} />;
}

function MeasuredPreview({ text }: { readonly text: string }) {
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
        {text}
      </span>
      {clipped || expanded ? (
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
